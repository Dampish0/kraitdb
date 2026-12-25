//! The one write to a system catalog: a superuser's
//! `UPDATE pg_constraint SET convalidated = ...` on foreign keys and checks.
//! Rails clears the flag and runs `VALIDATE CONSTRAINT` to check its fixtures.
use super::*;
use bind::{Binder, Bound};
use join::Scope;

/// Whether `s` has that form, so that it runs as a change of definitions.
pub fn sets_convalidated(s: &sql::Update) -> bool {
    s.table.name.name == "pg_constraint" && s.table.name.schema.as_deref().map_or(true,|n| n == "pg_catalog")
        && s.from.is_empty() && s.returning.is_empty()
        && matches!(s.assignments.as_slice(),[a] if a.column.name == "convalidated")
}

fn refused() -> SqlError { roles::denied("permission denied for table pg_constraint".to_string()) }

impl Engine {
    /// The value and the WHERE clause, typing their parameters.
    pub(super) fn bind_convalidated(&self,table: &Table,s: &sql::Update) -> Result<(Bound,Option<Bound>),SqlError> {
        let scope = Scope::table(table,&s.table)?;
        let assignment = s.assignments.first().ok_or_else(refused)?;
        let mut binder = Binder::query(self,Some(&scope),"UPDATE");
        let value = binder.bind(&assignment.value)?;
        let value = binder.require_bool(value,"UPDATE")?;
        let filter = match &s.filter {
            Some(e) => {
                let mut binder = Binder::query(self,Some(&scope),"WHERE");
                let b = binder.bind(e)?;
                Some(binder.require_bool(b,"WHERE")?)
            }
            None => None,
        };
        Ok((value,filter))
    }

    /// Runs the statement if it is the permitted one; `None` leaves it to the
    /// ordinary UPDATE, which refuses a catalog.
    pub(super) fn update_convalidated(&mut self,s: &sql::Update) -> Result<Option<QueryResult>,SqlError> {
        if !sets_convalidated(s) || !self.superuser() { return Ok(None); }
        let (valid,oids) = {
            let table = self.lookup(&s.table.name)?;
            if table.oid != 2606 { return Ok(None); }
            let (value,filter) = self.bind_convalidated(table,s)?;
            if !matches!(value.kind,bind::Kind::Const(_) | bind::Kind::Param(_)) { return Err(refused()); }
            let Value::Bool(valid) = eval(&Execution::new(self),&value,&[],&[])? else { return Err(refused()); };
            let column = table.column_index("oid").ok_or_else(refused)?;
            let mut oids = BTreeSet::new();
            for row in self.system_rows(table)? {
                self.check_cancel()?;
                if let Some(f) = &filter {
                    if eval(&Execution::new(self),f,&row,&[])? != Value::Bool(true) { continue; }
                }
                let Some(Value::Int8(oid)) = row.get(column) else { return Err(refused()); };
                oids.insert(u32::try_from(*oid).map_err(|_| refused())?);
            }
            (valid,oids)
        };
        let mut changed = Vec::new();
        let mut found = 0usize;
        for t in self.tables.values() {
            let here = t.rules.iter().filter(|r| oids.contains(&r.oid)).count();
            if here == 0 { continue; }
            found = found.saturating_add(here);
            changed.push(t.clone());
        }
        // A key, or a domain's or trigger's constraint, was among the rows.
        if found != oids.len() { return Err(refused()); }
        for mut t in changed {
            // As NOT VALID's own ALTER TABLE: SHARE ROW EXCLUSIVE.
            self.tx()?.relation(t.oid,locks::DEFINE,locks::WAIT,&t.name)?;
            if self.tx()?.defining() && !self.made(&t) {
                self.tx()?.deny();
                return Err(SqlError::new("25006","cannot execute the statement on private definitions".to_string()));
            }
            for r in t.rules.iter_mut().filter(|r| oids.contains(&r.oid)) { r.valid = valid; }
            self.keep_table(t)?;
        }
        self.invalidate();
        Ok(Some(QueryResult::command(format!("UPDATE {}",found))))
    }
}
