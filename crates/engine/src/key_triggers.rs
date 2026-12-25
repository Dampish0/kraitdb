//! Turning foreign keys on and off with `ALTER TABLE … TRIGGER ALL`.
//! PostgreSQL enforces a foreign key with internal triggers on both of its
//! tables; here each table keeps which of those on it are off. `constraints.rs`
//! does the checks, `trigger.rs` asks whether a statement needs them.
use super::*;
use catalog::Table;
use constraints::Test;

/// The foreign keys of a table whose triggers on it are off: the constraint's
/// OID, and whether the table is the referenced one.
pub(super) type Silent = BTreeSet<(u32,bool)>;

impl Engine {
    /// Every foreign key with a trigger on `table`, and whether that is the
    /// referenced side. Those come first, as the names of the triggers sort.
    fn key_sides(&self, table: &Table) -> Vec<(u32,bool)> {
        self.referring(table).into_iter().map(|r| (r.oid,true))
            .chain(table.rules.iter().filter(|r| matches!(r.test,Test::Foreign(_))).map(|r| (r.oid,false))).collect()
    }

    /// Whether foreign keys have to be checked after writing `table`. A
    /// session that replays replicated changes checks none.
    pub(super) fn checked_keys(&self, table: &Table, op: &str) -> Result<bool,SqlError> {
        if self.replica()? { return Ok(false); }
        if table.settings.silent.is_empty() {
            return Ok(table.rules.iter().any(|r| matches!(r.test,Test::Foreign(_)))
                || op != "INSERT" && std::iter::once(table).chain(self.above(table)).any(|t| !self.incoming(&t.key()).is_empty()));
        }
        // A partition can differ from the table above it.
        Ok(self.tree(table).into_iter().any(|t| self.key_sides(t).into_iter()
            .any(|side| (!side.1 || op != "INSERT") && !t.settings.silent.contains(&side))))
    }

    /// `ENABLE` or `DISABLE TRIGGER ALL` for the foreign keys of a table, and
    /// of the partitions below it.
    pub(super) fn switch_keys(&mut self, relation: u32, on: bool) -> Result<(),SqlError> {
        let table = self.trigger_table(relation)?;
        let tables: Vec<Table> = self.tree(table).into_iter().cloned().collect();
        let mut changed = Vec::new();
        for mut t in tables {
            let sides = self.key_sides(&t);
            if let Some((key,referenced)) = sides.first() {
                if !self.superuser() {
                    return Err(SqlError::new("42501",format!("permission denied: \"RI_ConstraintTrigger_{}_{}\" is a system trigger",
                        if *referenced { "a" } else { "c" },key)));
                }
            }
            self.guard_events(&t,"ALTER TABLE")?;
            let silent: Silent = if on { Silent::new() } else { sides.into_iter().collect() };
            if silent == t.settings.silent { continue; }
            t.settings.silent = silent;
            changed.push(t);
        }
        for t in changed { self.keep_table(t)?; }
        Ok(())
    }
}
