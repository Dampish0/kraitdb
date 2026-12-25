//! FROM namespaces and joins, by lookup of equal values or else as nested loops. Physical slots for qualified names
//! survive USING. A separate list describes unqualified references and star order.

use super::*;
use sql::{JoinCondition, JoinKind, TableRef};

/// The name of a column that a stored definition doesn't know. Only the
/// whole row of its table has it.
pub(crate) const UNSEEN: &str = "\0new";

#[derive(Clone)]
pub(crate) struct Slot {
    /// Some computed columns have a PostgreSQL wire type distinct
    /// from their text representation in the executor.
    pub wire: Option<u32>,
    pub name: String,
    pub table: String,
    pub ty: Type,
    pub typmod: i32,
    pub origin: Option<(u32, i16)>,
}

/// What a FROM item's name denotes where it is used as a value.
#[derive(Clone, Copy)]
pub(crate) enum RowKind {
    /// A table or view row, of the relation's row type.
    Table(u32),
    /// A subquery, CTE, join alias or function row: `record`.
    Record,
    /// A function with one scalar column: that column.
    Scalar,
}

/// A FROM item as a whole-row value.
#[derive(Clone, Copy)]
pub(crate) struct Whole {
    pub kind: RowKind,
    /// The hidden slot that is true where the item is not the padded side of
    /// an outer join; `None` where it is never padded.
    pub present: Option<usize>,
}

#[derive(Clone, Default)]
pub(crate) struct Scope {
    /// Each named FROM item as a value.
    rows: BTreeMap<String, Whole>,
    pub plan_depth: usize,
    pub columns: Vec<Slot>,
    pub visible: Vec<usize>,
    pub(super) names: BTreeMap<String, Vec<usize>>,
    /// FROM entries out of reach here, by reference or real name: the
    /// entry's reference name, and whether LATERAL would make it visible.
    hidden: BTreeMap<String, (String, bool)>,
    pub outer: Option<Box<Scope>>,
    pub ctes: BTreeMap<String, (usize, Vec<Slot>)>,
    /// Each base table's slot range and primary key slots, by position, so
    /// same-named tables of two schemas keep their own keys.
    primary: Vec<(usize, usize, Vec<usize>)>,
    /// Unaliased relations by reference name: schema and relation OID, which
    /// `schema.table.column` matches as PostgreSQL's refnameNamespaceItem does.
    relations: BTreeMap<String, (u32, u32)>,
    /// Further unaliased relations with a taken reference name but another
    /// OID (`FROM public.t, s.t`), reachable only through their schema.
    twins: Vec<(String, u32, Vec<usize>)>,
    /// Reference names that more than one unaliased relation uses.
    ambiguous: BTreeSet<String>,
    /// Real name to alias of aliased FROM items, for PostgreSQL's hint.
    aliased: BTreeMap<String, String>,
    /// The row locks of the query whose FROM clause is being bound.
    pub locks: Vec<sql::RowLock>,
    /// The clause that may read outer columns, but not those whose distance
    /// from the end of `columns` is in this range. Queries inside keep it.
    barred: Option<(&'static str, usize, usize)>,
}

impl Scope {
    /// Place outer slots after this query's own slots. Lookup walks out only
    /// after failing locally, so an inner alias shadows the whole outer table.
    pub fn enclose(&mut self, outer: Option<&Scope>, hidden: Option<&Scope>) {
        if let Some(h) = hidden {
            for (key, entry) in &h.hidden { self.hidden.insert(key.clone(), entry.clone()); }
            for (real, alias) in &h.aliased { self.hidden.insert(real.clone(), (alias.clone(), true)); }
            for name in h.names.keys() { self.hidden.insert(name.clone(), (name.clone(), true)); }
        }
        if let Some(s) = outer {
            self.columns.extend(s.columns.iter().cloned());
            self.outer = Some(Box::new(s.clone()));
            self.barred = s.barred;
        }
    }

    /// How many of the columns are this query's own.
    fn own(&self) -> usize { self.columns.len().saturating_sub(self.outer.as_ref().map_or(0, |o| o.columns.len())) }

    /// The scope of a clause that is evaluated once for all rows, as LIMIT is.
    pub fn barring(&self, clause: &'static str) -> Scope {
        let n = self.columns.len();
        Scope { barred: Some((clause, n.saturating_sub(self.own()), n)), ..self.clone() }
    }

    /// 42P10 if the column is one that the clause may not read.
    pub fn allowed(&self, slot: usize, at: usize) -> Result<(), SqlError> {
        let distance = self.columns.len().saturating_sub(slot);
        match self.barred {
            Some((clause, above, last)) if distance > above && distance <= last => Err(SqlError::at(codes::INVALID_COLUMN_REFERENCE,
                format!("argument of {} must not contain variables", clause), at)),
            _ => Ok(()),
        }
    }

    /// The scope of a set operation's LIMIT, which sees no result column.
    pub fn outside(&self) -> Scope { self.without(0..self.own()) }

    pub fn table(t: &Table, r: &TableRef) -> Result<Scope, SqlError> {
        let mut scope = Scope::default();
        let name = r.alias.as_ref().unwrap_or(&t.name).clone();
        let mut columns = Vec::new();
        for (i, c) in t.columns.iter().enumerate() {
            let seen = if r.known.is_empty() { c.name.clone() } else { r.known.get(i).map_or_else(|| UNSEEN.to_string(), |n| n.clone()) };
            let wire = crate::builtin_domains::column_wire(c.domain,c.ty);
            columns.push(Slot { wire,
                name: seen, table: name.clone(), ty: c.ty, typmod: c.typmod(),
                origin: Some((t.oid, column_number(i))),
            });
        }
        let system: Vec<Slot> = if system_columns::carried(t,r.system_columns) {
            system_columns::slots(t.oid,&name)
        } else { Vec::new() };
        scope.primary.push((0, t.columns.len().saturating_add(system.len()), t.primary_key.clone()));
        if r.alias.is_none() { scope.relations.insert(name.clone(), (t.schema, t.oid)); }
        scope.add(name.clone(), r, columns)?;
        if !r.known.is_empty() {
            let columns = &scope.columns;
            scope.visible.retain(|&i| columns.get(i).map_or(false, |c| c.name != UNSEEN));
        }
        // After `add`, so that neither `*` nor the FROM entry lists them.
        scope.columns.extend(system);
        scope.set_kind(&name, RowKind::Table(system::relations::row_type(t.oid)));
        Ok(scope)
    }

    fn set_kind(&mut self, name: &str, kind: RowKind) {
        if let Some(whole) = self.rows.get_mut(name) { whole.kind = kind; }
    }

    pub(super) fn add(&mut self, name: String, r: &TableRef, mut columns: Vec<Slot>) -> Result<(), SqlError> {
        if r.columns.len() > columns.len() {
            return Err(SqlError::new(codes::INVALID_COLUMN_REFERENCE, format!(
                "table \"{}\" has {} columns available but {} columns specified", name, columns.len(), r.columns.len())));
        }
        for (c, a) in columns.iter_mut().zip(r.columns.iter()) { c.name = a.name.clone(); }
        if name != r.name.name {
            self.hidden.insert(r.name.name.clone(), (name.clone(), false));
            if !name.is_empty() { self.aliased.insert(r.name.name.clone(), name.clone()); }
        }
        self.visible = (0..columns.len()).collect();
        if !name.is_empty() {
            self.rows.insert(name.clone(), Whole { kind: RowKind::Record, present: None });
            self.names.insert(name, self.visible.clone());
        }
        self.columns = columns;
        Ok(())
    }

    /// The same row layout with the slots in `gone` out of reach by name,
    /// as MERGE's `WHEN NOT MATCHED` clauses hide one side of its join.
    pub(super) fn without(&self, gone: std::ops::Range<usize>) -> Scope {
        let mut scope = self.clone();
        scope.visible.retain(|i| !gone.contains(i));
        let names: Vec<String> = self.names.iter()
            .filter(|(_, slots)| slots.iter().all(|i| gone.contains(i))).map(|(n, _)| n.clone()).collect();
        for name in names {
            scope.names.remove(&name);
            scope.relations.remove(&name);
            scope.rows.remove(&name);
            scope.hidden.insert(name.clone(), (name, false));
        }
        scope
    }

    /// Append the namespace of an independent input and adjust its slot numbers.
    pub(super) fn append(&mut self, rhs: Scope) -> Result<(), SqlError> {
        let offset = self.columns.len();
        let shift = |i: usize| i.saturating_add(offset);
        for (name, slots) in rhs.names {
            if self.names.contains_key(&name) {
                // Two unaliased relations may share a name if they differ (PostgreSQL's
                // checkNameSpaceConflicts); the name alone is then ambiguous.
                match (self.relations.get(&name), rhs.relations.get(&name)) {
                    (Some(a), Some(b)) if a.1 != b.1 => {
                        self.twins.push((name.clone(), b.0, slots.into_iter().map(shift).collect()));
                        self.ambiguous.insert(name);
                        continue;
                    }
                    _ => return Err(SqlError::new("42712", format!("table name \"{}\" specified more than once", name))),
                }
            }
            if let Some(r) = rhs.relations.get(&name) { self.relations.insert(name.clone(), *r); }
            if let Some(w) = rhs.rows.get(&name) {
                self.rows.insert(name.clone(), Whole { kind: w.kind, present: w.present.map(shift) });
            }
            self.names.insert(name, slots.into_iter().map(shift).collect());
        }
        for (name, schema, slots) in rhs.twins {
            self.twins.push((name, schema, slots.into_iter().map(shift).collect()));
        }
        self.ambiguous.extend(rhs.ambiguous);
        self.aliased.extend(rhs.aliased);
        for (start, end, slots) in rhs.primary {
            self.primary.push((shift(start), shift(end), slots.into_iter().map(shift).collect()));
        }
        self.columns.extend(rhs.columns);
        self.hidden.extend(rhs.hidden);
        self.visible.extend(rhs.visible.into_iter().map(shift));
        Ok(())
    }

    /// Whether `slot` belongs to a table whose whole primary key is grouped.
    pub fn dependent(&self, slot: usize, group: &[Bound]) -> bool {
        self.primary.iter().find(|(start, end, _)| *start <= slot && slot < *end).map_or(false, |(_, _, pk)| !pk.is_empty() &&
            pk.iter().all(|i| group.iter().any(|b| b.kind.column_slot() == Some(*i))))
    }

    pub fn star(&self, table: &str, at: usize) -> Result<Vec<usize>, SqlError> {
        self.entry(None, table, at)?.ok_or_else(|| self.missing(table, at))
    }

    /// The slots of the FROM entry a qualifier names, searching outward like
    /// PostgreSQL's refnameNamespaceItem. `schema` is `Some` for `schema.table`,
    /// holding `None` if that schema does not exist; it then matches only an
    /// unaliased relation of that schema.
    pub fn entry(&self, schema: Option<Option<u32>>, table: &str, at: usize) -> Result<Option<Vec<usize>>, SqlError> {
        if let Some(local) = self.local_entry(schema, table, at)? { return Ok(Some(local)); }
        match &self.outer {
            Some(outer) => {
                let offset = self.columns.len().saturating_sub(outer.columns.len());
                Ok(outer.entry(schema, table, at)?.map(|v| v.into_iter().map(|i| offset.saturating_add(i)).collect()))
            }
            None => Ok(None),
        }
    }

    /// [`Scope::entry`] with the entry's value as a whole row.
    pub fn whole(&self, schema: Option<Option<u32>>, table: &str, at: usize) -> Result<Option<(Vec<usize>, Whole)>, SqlError> {
        if let Some(slots) = self.local_entry(schema, table, at)? {
            // A second relation of a taken name has only its slots to go by.
            let whole = match self.rows.get(table) {
                Some(w) if self.names.get(table) == Some(&slots) => *w,
                _ => Whole { kind: slots.first().and_then(|&i| self.columns.get(i)).and_then(|c| c.origin)
                    .map_or(RowKind::Record, |(oid, _)| RowKind::Table(system::relations::row_type(oid))), present: None },
            };
            return Ok(Some((slots, whole)));
        }
        let Some(outer) = &self.outer else { return Ok(None); };
        let offset = self.columns.len().saturating_sub(outer.columns.len());
        let shift = |i: usize| offset.saturating_add(i);
        Ok(outer.whole(schema, table, at)?.map(|(slots, w)|
            (slots.into_iter().map(shift).collect(), Whole { kind: w.kind, present: w.present.map(shift) })))
    }

    fn local_entry(&self, schema: Option<Option<u32>>, table: &str, at: usize) -> Result<Option<Vec<usize>>, SqlError> {
        Ok(match schema {
            None if self.ambiguous.contains(table) => return Err(SqlError::at("42P09",
                format!("table reference \"{}\" is ambiguous", table), at)),
            None => self.names.get(table).cloned(),
            Some(None) => None,
            Some(Some(id)) => {
                let mut found = None;
                if self.relations.get(table).map_or(false, |r| r.0 == id) { found = self.names.get(table).cloned(); }
                for (name, space, slots) in &self.twins {
                    if name == table && *space == id { found = Some(slots.clone()); }
                }
                found
            }
        })
    }

    /// A hidden slot that says whether an outer join padded the FROM items
    /// `names`, for those whose whole row would otherwise be a row of NULLs.
    fn mark(&mut self, names: &[String]) -> bool {
        let slot = self.columns.len();
        let mut used = false;
        for name in names {
            if let Some(w) = self.rows.get_mut(name) {
                if w.present.is_none() && !matches!(w.kind, RowKind::Scalar) {
                    w.present = Some(slot);
                    used = true;
                }
            }
        }
        if used {
            self.columns.push(Slot { wire: None, name: "\0present".to_string(), table: String::new(),
                ty: Type::Bool, typmod: -1, origin: None });
        }
        used
    }

    /// PostgreSQL's errorMissingRTE for a reference to `table` that matched
    /// no entry: find the entry it names at any level, then hint at its
    /// alias if that is visible here, else say it is out of reach and, if
    /// LATERAL would reach it, say so.
    pub fn missing(&self, table: &str, at: usize) -> SqlError {
        let mut found = None;
        let mut level = Some(self);
        while let Some(scope) = level {
            if scope.names.contains_key(table) || scope.twins.iter().any(|t| t.0 == table) {
                found = Some((table.to_string(), false));
            } else if let Some(alias) = scope.aliased.get(table) {
                found = Some((alias.clone(), false));
            } else if let Some(entry) = scope.hidden.get(table) {
                found = Some(entry.clone());
            }
            if found.is_some() { break; }
            level = scope.outer.as_deref();
        }
        let (refname, lateral) = match found { Some(f) => f, None => return bind::missing_from(table, at) };
        let mut e = SqlError::at(codes::UNDEFINED_TABLE,
            format!("invalid reference to FROM-clause entry for table \"{}\"", table), at);
        if refname != table && self.entry(None, &refname, at).ok().flatten().is_some() {
            e.hint = Some(format!("Perhaps you meant to reference the table alias \"{}\".", refname));
            return e;
        }
        e.detail = Some(format!("There is an entry for table \"{}\", but it cannot be referenced from this part of the query.", refname));
        if lateral { e.hint = Some("To reference that table, you must mark this subquery with LATERAL.".to_string()); }
        e
    }

    pub fn find(&self, table: Option<&str>, name: &str, at: usize) -> Result<Option<usize>, SqlError> {
        self.find_in(None, table, name, at)
    }

    /// A column by optional qualifier; `schema` as for `entry`.
    pub fn find_in(&self, schema: Option<Option<u32>>, table: Option<&str>, name: &str, at: usize) -> Result<Option<usize>, SqlError> {
        let slots = match table {
            Some(t) => self.entry(schema, t, at)?.ok_or_else(|| self.missing(t, at))?,
            None => self.visible.clone(),
        };
        let mut found = None;
        for i in slots {
            if self.columns.get(i).map_or(false, |c| c.name == name) {
                if found.is_some() {
                    return Err(SqlError::at(codes::AMBIGUOUS_COLUMN, format!("column reference \"{}\" is ambiguous", name), at));
                }
                found = Some(i);
            }
        }
        if found.is_none() && table.is_none() {
            if let Some(outer) = &self.outer {
                let offset = self.columns.len().saturating_sub(outer.columns.len());
                return Ok(outer.find(None, name, at)?.map(|i| offset.saturating_add(i)));
            }
        }
        Ok(found)
    }

    fn using(&self, slots: &[usize], name: &str, side: &str) -> Result<usize, SqlError> {
        let mut found = None;
        for &i in slots {
            if self.columns.get(i).map_or(false, |c| c.name == name) {
                if found.is_some() {
                    return Err(SqlError::new(codes::AMBIGUOUS_COLUMN,
                        format!("common column name \"{}\" appears more than once in {} table", name, side)));
                }
                found = Some(i);
            }
        }
        found.ok_or_else(|| SqlError::new(codes::UNDEFINED_COLUMN,
            format!("column \"{}\" specified in USING clause does not exist in {} table", name, side)))
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Source {
    Changed(String),
    /// A transition table of the running trigger.
    Transition(String),
    Prior(u32,u32,u8,bool),
    /// A table that the statement is writing, as it was before.
    Before(u32,u32,u8,changes::Image,bool),
    Sequence(u32),
    Function(srf::Zip),
    Lateral(Box<query::Plan>),
    Cte(usize),
    // Pin both the input and the principal selected at its rewrite layer,
    // what its rows carry of the system columns, and whether ONLY keeps
    // the rows of its partitions out.
    Table(u32,u32,u8,bool),
    /// A table with `TABLESAMPLE`, and what the plan calls it.
    Sample(Box<sample::Sample>,String),
    Derived(Box<query::Plan>),
    /// A joined table in parentheses.
    Nested(Box<Input>),
}

impl Source {
    fn bind(engine: &Engine, r: &TableRef, hidden: &Scope) -> Result<(Scope, Source), SqlError> {
        if let Some(item) = &r.nested {
            let env = Scope { plan_depth: hidden.plan_depth, ctes: hidden.ctes.clone(), locks: hidden.locks.clone(), ..Scope::default() };
            // With a LATERAL item inside, it sees what is left of it, and runs for each such row.
            let lateral = hidden.own() > 0 && has_lateral(item);
            // What it can't refer to is there to tell the error.
            let around = if lateral || !hidden.hidden.is_empty() { Some(hidden) } else { hidden.outer.as_deref() };
            let (scope,mut inputs) = bind_from(engine,&env,std::slice::from_ref(&**item),around)?;
            let mut input = inputs.pop().ok_or_else(no_transaction)?;
            input.lateral = lateral;
            return Ok((scope,Source::Nested(Box::new(input))));
        }
        if let Some((expr,ord)) = &r.function {
            let name = r.alias.as_ref().unwrap_or(&r.name.name).clone();
            let mut f = srf::Zip { parts: Vec::new(), ord: *ord };
            let mut columns = Vec::new();
            let outer = crate::record_call::outer_definitions(r,*ord)?;
            for (i,e) in std::iter::once(expr).chain(r.rows_from.iter()).enumerate() {
                let alias = if r.rows_from.is_empty() { name.clone() } else { column_name(e) };
                let definitions = match r.item_columns.get(i) {
                    Some(own) if outer.is_empty() => own.clone(),
                    _ => outer.clone(),
                };
                let (func,mut cols) = srf::bind(engine,hidden,e,&alias,&definitions)?;
                f.parts.push((func,cols.len()));
                for c in &mut cols { c.table = name.clone(); }
                columns.extend(cols);
            }
            if *ord { columns.push(Slot { wire: None, name:"ordinality".to_string(),table:name.clone(),ty:Type::Int8,typmod:-1,origin:None }); }
            let kind = srf::row_kind(&f.parts);
            let mut scope = Scope::default();
            scope.add(name.clone(),r,columns)?;
            engine.note_function(expr.position,&scope.columns);
            scope.set_kind(&name, kind);
            return Ok((scope,Source::Function(f)));
        }
        if let Some(s) = &r.derived {
            let locks = handed(&hidden.locks,r);
            let around = if r.lateral { Some(hidden) } else { hidden.outer.as_deref() };
            let bound = |s: &sql::Select| {
                if !r.lateral { return engine.plan(s,around,Some(hidden)); }
                let (mut plan, lifts) = engine.lifting(|| engine.plan(s,around,Some(hidden)))?;
                for lift in lifts {
                    plan.outer_slots.push(match lift {
                        bind::Lift::Next(_,at) => return Err(SqlError::at("42803",
                            "aggregate functions are not allowed in FROM clause of their own query level".to_string(),at)),
                        bind::Lift::Beyond(next) => bind::OuterSlot::Passed(engine.lift(*next)?),
                    });
                }
                Ok(plan)
            };
            let plan = if locks.is_empty() || cursors::is_values(s) { bound(s)? } else {
                let mut locked = (**s).clone();
                locked.locks.extend(locks);
                let mut plan = bound(&locked)?;
                if s.locks.is_empty() { plan.pull(); }
                plan
            };
            let name = r.alias.clone().unwrap_or_default();
            // Another role read these columns, so the one here needs no right to.
            let foreign = r.derived.as_ref().map_or(false, |q| q.principal.is_some());
            let columns = plan.targets.iter().map(|t| Slot { wire: t.seen(),
                name: t.name.clone(), table: name.clone(), ty: t.bound.ty, typmod: t.bound.typmod,
                origin: t.origin.filter(|_| !foreign),
            }).collect();
            let mut scope = Scope::default();
            scope.add(name, r, columns)?;
            return Ok((scope, if r.lateral { Source::Lateral(Box::new(plan)) } else { Source::Derived(Box::new(plan)) }));
        }
        let not_sampled = || Err(SqlError::at("0A000",
            "TABLESAMPLE clause can only be applied to tables and materialized views".to_string(), r.name.position));
        if r.sample.is_some() && r.name.schema.is_none() && (hidden.ctes.contains_key(&r.name.name)
            || engine.changes.try_borrow().map_err(|_|no_transaction())?.results.contains_key(&r.name.name)) {
            return not_sampled();
        }
        if r.name.schema.is_none() {
            if let Some((id, slots)) = hidden.ctes.get(&r.name.name) {
                let name = r.alias.as_ref().unwrap_or(&r.name.name).clone();
                let mut scope = Scope::default();
                let mut columns = slots.clone();
                for c in &mut columns { c.table = name.clone(); }
                scope.add(name, r, columns)?;
                engine.reached_cte(*id)?;
                return Ok((scope, Source::Cte(*id)));
            }
        }
        if r.name.schema.is_none() {
            let frame = engine.changes.try_borrow().map_err(|_|no_transaction())?;
            if let Some((cols,_)) = frame.results.get(&r.name.name) {
                frame.used.try_borrow_mut().map_err(|_|no_transaction())?.insert(r.name.name.clone());
                let name = r.alias.as_ref().unwrap_or(&r.name.name).clone();
                let mut scope = Scope::default();
                let mut columns = cols.clone().ok_or_else(||SqlError::at("0A000",
                    format!("WITH query \"{}\" does not have a RETURNING clause",r.name.name),r.name.position))?;
                for c in &mut columns { c.table = name.clone(); }
                scope.add(name,r,columns)?;
                return Ok((scope,Source::Changed(r.name.name.clone())));
            }
        }
        if let Some(scope) = engine.transition_scope(r)? { return Ok((scope,Source::Transition(r.name.name.clone()))); }
        let space = engine.resolve_schema(&r.name);
        let key = namespace::key(space,&r.name.name);
        if let Some(seq) = engine.objects.sequences.get(&key) {
            if r.sample.is_some() { return not_sampled(); }
            if !engine.defining_view.get() && !engine.allowed(engine.relation_role(),seq.id,"sequence","select","",false) {
                return Err(roles::denied(format!("permission denied for sequence {}",seq.name)));
            }
            let name = r.alias.as_ref().unwrap_or(&r.name.name).clone();
            let columns = [("last_value",Type::Int8),("log_cnt",Type::Int8),("is_called",Type::Bool)]
                .into_iter().map(|(col,ty)| Slot { wire: None, name:col.to_string(),table:name.clone(),ty,typmod:-1,origin:None }).collect();
            let mut scope = Scope::default();
            if r.alias.is_none() { scope.relations.insert(name.clone(),(space,seq.id)); }
            scope.add(name,r,columns)?;
            return Ok((scope,Source::Sequence(seq.id)));
        }
        let t = engine.lookup(&r.name)?;
        let scope = Scope::table(t,r)?;
        let system = if system_columns::carried(t,r.system_columns) { r.system_columns } else { 0 };
        if let Some(clause) = &r.sample {
            if t.view.as_ref().map_or(false, |v| !v.materialized) { return not_sampled(); }
            let who = if engine.defining_view.get() { engine.uid() } else {
                engine.table_right(t,"select",&[])?;
                if t.view.as_ref().map_or(false, |v| !v.populated) {
                    return Err(SqlError::new("55000",format!("materialized view \"{}\" has not been populated",t.name)));
                }
                engine.relation_role()
            };
            let sample = engine.bind_sample(hidden,r,t,clause,who,system)?;
            let name = r.alias.clone().unwrap_or_else(|| t.name.clone());
            return Ok((scope,Source::Sample(Box::new(sample),name)));
        }
        if engine.defining_view.get() {
            return Ok((scope,Source::Table(t.oid,engine.uid(),system,r.only)));
        }
        engine.table_right(t,"select",&[])?;
        if let Some(v) = &t.view {
            if !v.materialized {
                let locks = handed(&hidden.locks,r);
                if !locks.is_empty() { engine.table_right(t,"update",&[])?; }
                return Ok((scope,Source::Derived(Box::new(engine.expand_locked(t.oid,v,locks)?))));
            }
            if !v.populated { return Err(SqlError::new("55000",format!("materialized view \"{}\" has not been populated",t.name))); }
        }
        // A partitioned table has no rows of its own.
        let empty = r.only && t.part.key.is_some();
        let only = r.only && t.part.heirs;
        if !empty && engine.changes.try_borrow().map_err(|_|no_transaction())?.reads((t.oid,only))? {
            return Ok((scope,Source::Prior(t.oid,engine.relation_role(),system,only)));
        }
        if let Some(image) = if empty { None } else { engine.image((t.oid,only),system)? } {
            return Ok((scope,Source::Before(t.oid,engine.relation_role(),system,image,only)));
        }
        Ok((scope,Source::Table(t.oid,engine.relation_role(),system,r.only)))
    }

    fn lateral(&self) -> bool {
        matches!(self, Source::Lateral(_) | Source::Function(_)) || matches!(self, Source::Nested(input) if input.lateral)
    }

    /// Whether it has the same rows for every outer row of the statement.
    fn steady(&self, e: &Execution) -> bool {
        match self {
            Source::Table(..) => true,
            Source::Derived(plan) => plan.alone() && !plan.pulled,
            Source::Nested(input) => !input.lateral && input.steady(e),
            Source::Cte(id) => e.steady_cte(*id),
            _ => false,
        }
    }

    /// How many parts a row of it has.
    fn leaves(&self) -> usize {
        match self {
            Source::Nested(input) => input.leaves(),
            Source::Derived(plan) | Source::Lateral(plan) if plan.pulled => plan.leaves(),
            _ => 1,
        }
    }

    /// Its rows with their parts. See [`Input::tracked`].
    fn tracked(&self,e:&Execution,outer:&[Value],at:usize,filter:Option<&Bound>,load:Load,keep:Keep) -> Result<Tracked,SqlError> {
        Ok(match self {
            Source::Nested(input) => input.tracked(e,outer,at,None,load,keep)?,
            Source::Derived(plan) if plan.pulled => plan.tracked(e,if plan.alone() { &[] } else { outer },at,load,keep)?,
            Source::Lateral(plan) if plan.pulled => plan.tracked(e,outer,at,load,keep)?,
            Source::Table(id,..) if *id >= FIRST_USER =>
                load(at,filter)?.into_iter().map(|(spot,row)| (vec![Some((Some(spot),row.clone()))],row)).collect(),
            // A sample keeps the rows that it chooses by where they are.
            Source::Sample(sample,_) if sample.table >= FIRST_USER => {
                let drawn = e.engine.draw_sample(e,sample,outer)?;
                load(at,None)?.into_iter().filter(|((part,tid),_)| drawn.keeps(*part,tid.0,u64::from(tid.1)))
                    .map(|(spot,row)| (vec![Some((Some(spot),row.clone()))],row)).collect()
            }
            _ => self.rows(e,outer)?.into_iter().map(|row| (vec![Some((None,row.clone()))],row)).collect(),
        })
    }

    /// The row that these parts make, if they still do.
    fn again(&self,e:&Execution,outer:&[Value],parts:&[Part]) -> Result<Option<Row>,SqlError> {
        if parts.iter().all(Option::is_none) { return Ok(None); }
        match self {
            Source::Nested(input) => input.rejoin(e,outer,parts),
            Source::Derived(plan) if plan.pulled => plan.again(e,if plan.alone() { &[] } else { outer },parts),
            Source::Lateral(plan) if plan.pulled => plan.again(e,outer,parts),
            _ => Ok(parts.first().and_then(|p| p.as_ref()).map(|p| p.1.clone())),
        }
    }

    fn rows(&self, engine: &Execution, outer: &[Value]) -> Result<Vec<Row>, SqlError> {
        match self {
            Source::Changed(name) => {
                let frame = engine.engine.changes.try_borrow().map_err(|_|no_transaction())?;
                Ok(frame.results.get(name).ok_or_else(no_transaction)?.1.clone())
            }
            Source::Transition(name) => engine.engine.transitions.rows(name),
            Source::Prior(id,who,system,only) => {
                let db = engine.engine;
                let table = db.input_table(*id)?;
                let filter = db.row_filter_as(table,"select",false,*who)?;
                let prior = db.changes.try_borrow().map_err(|_|no_transaction())?.prior.get(&(*id,*only)).ok_or_else(no_transaction)?.clone();
                let mut rows = Vec::new();
                for row in prior {
                    db.check_cancel()?;
                    if let Some(f) = &filter { if !f.passes(db,&row)? { continue; } }
                    let mut row = row;
                    if *system != 0 { system_columns::absent(&mut row); }
                    rows.push(row);
                }
                Ok(rows)
            }
            Source::Sequence(oid) => {
                let db = engine.engine;
                let seq = db.objects.sequences.values().find(|s| s.id==*oid).ok_or_else(no_transaction)?;
                let c = seq.live(&db.tx()?)?;
                Ok(vec![vec![Value::Int8(c.value),Value::Int8(c.log),Value::Bool(c.called)]])
            }
            Source::Function(f) => {
                let rows = f.rows(engine,outer)?;
                engine.hold(memory::rows_bytes(&rows))?;
                Ok(rows)
            }
            Source::Lateral(plan) if plan.outer_slots.is_empty() => plan.execute(engine,outer),
            Source::Lateral(plan) => plan.execute(&plan.beneath(engine,&[])?,outer),
            Source::Cte(id) => engine.cte(*id),
            Source::Before(id,who,system,image,only) => {
                let Some(before) = image.rows()? else { return Source::Table(*id,*who,*system,*only).rows(engine,outer); };
                let db = engine.engine;
                let table = db.input_table(*id)?;
                let filter = db.row_filter_as(table,"select",false,*who)?;
                let mut rows = Vec::new();
                for row in before.iter() {
                    db.check_cancel()?;
                    if let Some(f) = &filter { if !f.passes(db,row)? { continue; } }
                    let mut row = row.clone();
                    // Another reference may have asked for the system columns.
                    if *system == 0 { row.truncate(table.columns.len()); }
                    engine.charge(&row)?;
                    rows.push(row);
                }
                Ok(rows)
            }
            Source::Table(id,who,system,only) => {
                let mut rows = Vec::new();
                let db = engine.engine;
                let table = db.input_table(*id)?;
                if table.oid < 16384 {
                    let mut rows = db.system_rows(table)?;
                    if *system != 0 { system_columns::computed(table,&mut rows); }
                    return Ok(rows);
                }
                let filter=db.row_filter_as(table,"select",false,*who)?;
                for part in db.members(table,*only) {
                    let stored = part.scan(&db.tx()?, db.cancel.as_deref())?;
                    for (tid, mut row) in stored {
                        db.check_cancel()?;
                        if let Some(f)=&filter { if !f.passes(db,&row)? { continue; } }
                        system_columns::extend(&db.tx()?,part.table,*system,tid,&mut row)?;
                        engine.charge(&row)?;
                        rows.push(row);
                    }
                }
                Ok(rows)
            }
            Source::Sample(sample,_) => engine.engine.sample_rows(engine,sample,outer),
            // Without LATERAL it still sees the queries around this one.
            Source::Derived(plan) => plan.execute(engine, if plan.alone() { &[] } else { outer }),
            Source::Nested(input) => scan(engine,std::slice::from_ref(&**input),outer,None,0),
        }
    }
}

impl Source {
    /// The rows for which every one of `terms` is true, which are `quiet` and
    /// read them as if they followed `skip` other columns. An index can find
    /// the rows of a table.
    fn narrowed(&self,engine:&Execution,outer:&[Value],terms:&[&Bound],width:usize,skip:usize) -> Result<Vec<Row>,SqlError> {
        if terms.is_empty() { return self.rows(engine,outer); }
        let mut places = vec![0; skip];
        places.extend(0..width);
        let own: Vec<Bound> = terms.iter().filter_map(|t| {
            let mut t = (*t).clone();
            relocate(&mut t,&places).then_some(t)
        }).collect();
        if own.len() < terms.len() { return passing(engine,self.rows(engine,outer)?,skip,terms); }
        let tests: Vec<&Bound> = own.iter().collect();
        let Source::Table(id,who,system,only) = self else { return passing(engine,self.rows(engine,outer)?,0,&tests); };
        let db = engine.engine;
        let table = db.input_table(*id)?;
        if table.oid < FIRST_USER { return passing(engine,self.rows(engine,outer)?,0,&tests); }
        let all = own.iter().cloned().reduce(|a,b| Bound::new(Kind::And(Box::new(a),Box::new(b)),Type::Bool,0));
        let policy = db.row_filter_as(table,"select",false,*who)?;
        let mut rows = Vec::new();
        access::Path::over(engine,table,all.as_ref(),&[],*only)?.scan(db,table,!db.objects.functions.is_empty(),|part,tid,mut row| {
            db.check_cancel()?;
            if let Some(f) = &policy { if !f.passes(db,&row)? { return Ok(true); } }
            system_columns::extend(&db.tx()?,part,*system,tid,&mut row)?;
            for t in &tests { if !is_true(&eval(engine,t,&row,&[])?) { return Ok(true); } }
            engine.charge(&row)?;
            rows.push(row);
            Ok(true)
        })?;
        Ok(rows)
    }
}

/// Those of `terms` that read only columns before `end`, taken out.
fn within<'a>(terms: &mut Vec<(&'a Bound,usize,usize)>, end: usize) -> Vec<&'a Bound> {
    let found = terms.iter().filter(|t| t.2 < end).map(|t| t.0).collect();
    terms.retain(|t| t.2 >= end);
    found
}

impl Input {
    /// The rows for which `terms` are true, whose columns follow `skip`
    /// others. Each term is applied as soon as no later join could still turn
    /// its columns to NULL.
    fn narrowed(&self,engine:&Execution,outer:&[Value],mut terms:Vec<(&Bound,usize,usize)>,skip:usize) -> Result<Vec<Row>,SqlError> {
        let kept = |n: usize| self.steps.iter().skip(n).all(|s| matches!(s.kind,JoinKind::Inner | JoinKind::Left));
        let width = self.steps.first().map_or(self.width,|s| s.left_width);
        let first = if kept(0) { within(&mut terms,skip.saturating_add(width)) } else { Vec::new() };
        let mut rows = self.first.narrowed(engine,outer,&first,width,skip)?;
        for (n,step) in self.steps.iter().enumerate() {
            if kept(n) { rows = passing(engine,rows,skip,&within(&mut terms,skip.saturating_add(step.left_width)))?; }
            rows = step.join(engine,outer,&rows)?;
        }
        let rest: Vec<&Bound> = terms.iter().map(|t| t.0).collect();
        passing(engine,rows,skip,&rest)
    }
}

/// Index lookups of the right side's rows, by a value of the left's.
struct Probe<'a> {
    table: &'a Table,
    parts: Vec<(&'a Table,&'a index::Index)>,
    /// The right side's column, and its type.
    column: usize,
    ty: Type,
    /// The left side's.
    slot: usize,
    system: u8,
}

impl Probe<'_> {
    fn find(&self, db: &Engine, tx: &store::Txn, left: &[Value], mut found: impl FnMut(partitions::Spot,Row) -> Result<(),SqlError>)
        -> Result<(),SqlError> {
        let Some(v) = left.get(self.slot).filter(|v| !v.is_null()).and_then(|v| access::compatible(v.clone(),self.ty)) else { return Ok(()); };
        let values = [v];
        let key = btree::Bound::Included(&values);
        for (table,index) in &self.parts {
            tx.range(index.oid,key,key,btree::Direction::Forward,|_,tid| {
                db.check_cancel()?;
                let mut row = access::fetch(tx,table,tid)?;
                system_columns::extend(tx,table,self.system,tid,&mut row)?;
                found((table.oid,tid),row)?;
                Ok(true)
            })?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Step {
    kind: JoinKind,
    right: Source,
    left_width: usize,
    right_width: usize,
    on: Option<Bound>,
    pairs: Vec<(Bound, Bound, bool)>,
    /// The sides that have a presence slot, in the order [`Scope::mark`] added them.
    marks: Vec<Side>,
}

/// An input of a join.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Side { Left, Right }

fn sides(b: &Bound,width: usize) -> u8 {
    if let Kind::Column(i) | Kind::WireColumn(i,_) = b.kind { return if i < width { 1 } else { 2 }; }
    b.children().iter().fold(0,|mask,c| mask | sides(c,width))
}

impl Step {
    fn bind(engine: &Engine, scope: &mut Scope, outer: Option<&Scope>, rhs: Scope, right: Source, join: &sql::Join) -> Result<Step, SqlError> {
        let mut step = Step {
            kind: join.kind, right, left_width: scope.columns.len(),
            right_width: rhs.columns.len(), on: None, pairs: Vec::new(), marks: Vec::new(),
        };
        let left = scope.visible.clone();
        let right: Vec<usize> = rhs.visible.iter().map(|i| i.saturating_add(step.left_width)).collect();
        let before: Vec<String> = scope.names.keys().cloned().collect();
        let added: Vec<String> = rhs.names.keys().cloned().collect();
        scope.append(rhs)?;
        step.merge(engine, scope, outer, &left, &right, join)?;
        // The presence slots follow the merged USING columns.
        for (side, padded, names) in [
            (Side::Left, matches!(join.kind, JoinKind::Right | JoinKind::Full), &before),
            (Side::Right, matches!(join.kind, JoinKind::Left | JoinKind::Full), &added),
        ] {
            if padded && scope.mark(names) { step.marks.push(side); }
        }
        Ok(step)
    }

    /// Bind the join condition and, for USING, the columns it merges.
    fn merge(&mut self, engine: &Engine, scope: &mut Scope, outer: Option<&Scope>, left: &[usize], right: &[usize],
        join: &sql::Join) -> Result<(), SqlError> {
        let step = self;
        let names: Vec<String> = match &join.condition {
            JoinCondition::Cross => return Ok(()),
            JoinCondition::On(e) => {
                let mut on_scope = scope.clone();
                on_scope.enclose(outer, None);
                let mut binder = Binder::query(engine, Some(&on_scope), "JOIN conditions");
                let b = binder.bind(e)?;
                step.on = Some(binder.require_bool(b, "JOIN/ON")?);
                if join.kind == JoinKind::Full && !access::terms(step.on.as_ref()).iter().any(|b| match &b.kind {
                    Kind::Const(Value::Bool(_)) => true,
                    Kind::Cmp(bind::CmpOp::Eq,a,b) => {
                        let x = sides(a,step.left_width);
                        let y = sides(b,step.left_width);
                        (x == 1 && y == 2) || (x == 2 && y == 1)
                    }
                    _ => false,
                }) {
                    return Err(SqlError::new("0A000","FULL JOIN is only supported with merge-joinable or hash-joinable join conditions".to_string()));
                }
                return Ok(());
            }
            JoinCondition::Using(ids) => ids.iter().map(|id| id.name.clone()).collect(),
            JoinCondition::Natural => {
                let mut names = Vec::new();
                for &i in left {
                    if let Some(c) = scope.columns.get(i) {
                        if right.iter().any(|&k| scope.columns.get(k).map_or(false, |r| r.name == c.name)) {
                            names.push(c.name.clone());
                        }
                    }
                }
                names
            }
        };
        let mut used = BTreeSet::new();
        let mut visible = Vec::new();
        for name in names {
            let a = scope.using(left, &name, "left")?;
            let b = scope.using(right, &name, "right")?;
            if !used.insert(a) {
                return Err(SqlError::new(codes::DUPLICATE_COLUMN,
                    format!("column name \"{}\" appears more than once in USING clause", name)));
            }
            used.insert(b);
            // These are this query's own columns, but the scope has no outer ones yet.
            let reach = engine.reach_now()?;
            let mut binder = Binder::query(engine,Some(scope), "JOIN/USING");
            let x = binder.column_at(a, join.table.name.position)?;
            let y = binder.column_at(b, join.table.name.position)?;
            engine.unreach(reach)?;
            let ty = bind::common_type(&[x.clone(), y.clone()], "JOIN/USING")?;
            let slot = match join.kind {
                JoinKind::Full => None,
                JoinKind::Right if y.ty == ty => Some(b),
                JoinKind::Inner | JoinKind::Left if x.ty == ty => Some(a),
                _ => None,
            };
            step.pairs.push((binder.coerce_implicit(x, ty)?, binder.coerce_implicit(y, ty)?, slot.is_none()));
            match slot {
                Some(i) => visible.push(i),
                None => {
                    visible.push(scope.columns.len());
                    scope.columns.push(Slot { wire: None, name, table: String::new(), ty, typmod: -1, origin: None });
                }
            }
        }
        visible.extend(scope.visible.iter().copied().filter(|i| !used.contains(i)));
        scope.visible = visible;
        Ok(())
    }

    /// A direct equality can drive the right relation. Keep the full
    /// join predicate for residuals, NULLs and USING projections.
    fn probe<'a>(&self, engine: &'a Engine) -> Result<Option<Probe<'a>>, SqlError> {
        if self.on.as_ref().map_or(false, Bound::can_call) && !engine.objects.functions.is_empty() { return Ok(None); }
        if !matches!(self.kind, JoinKind::Left | JoinKind::Inner) { return Ok(None); }
        let (table,who,system,only) = match &self.right {
            Source::Table(id,who,system,only) => (engine.input_table(*id)?,*who,*system,*only),
            _ => return Ok(None),
        };
        if engine.protected_as(table,who) { return Ok(None); }
        let mut pairs: Vec<_> = self.pairs.iter().map(|(a, b, _)| (a, b)).collect();
        for term in access::terms(self.on.as_ref()) {
            if let Kind::Cmp(bind::CmpOp::Eq, a, b) = &term.kind { pairs.push((a, b)); }
        }
        for (a, b) in pairs {
            if let (Some(x), Some(y)) = (access::column(a), access::column(b)) {
                let left = x.min(y);
                if left >= self.left_width { continue; }
                if let Some(i) = x.max(y).checked_sub(self.left_width) {
                    if let (Some(parts),Some(c)) = (access::led(engine,table,i,only),table.columns.get(i)) {
                        return Ok(Some(Probe { table, parts, column: i, ty: c.ty, slot: left, system }));
                    }
                }
            }
        }
        Ok(None)
    }

    fn join(&self, engine: &Execution, outer: &[Value], left: &[Row]) -> Result<Vec<Row>, SqlError> {
        // A lateral function sees each left row before the join filter runs.
        if self.right.lateral() {
            let mut joined = Vec::new();
            for row in left {
                let mut context = row.clone();
                context.extend_from_slice(outer);
                // The rows of one row on the left are dropped after its join.
                let mark = engine.engine.memory.mark();
                let right = self.right.rows(engine, &context)?;
                engine.engine.memory.release(mark);
                joined.extend(self.execute(engine, outer, &[row.clone()], &right)?);
            }
            return Ok(joined);
        }
        let probe = match self.probe(engine.engine)? {
            Some(p) => p,
            None => return self.execute(engine, outer, left, &self.right.rows(engine,outer)?),
        };
        let tx = engine.engine.tx()?;
        let mut output = Vec::new();
        for row in left {
            engine.engine.check_cancel()?;
            let start = output.len();
            probe.find(engine.engine, &tx, row, |_, right| {
                let mut joined = row.clone();
                joined.extend(right);
                if let Some(r) = self.combine(engine, outer, joined, None)? { engine.charge(&r)?; output.push(r); }
                Ok(())
            })?;
            if self.kind == JoinKind::Left && output.len() == start {
                let mut padded = row.clone();
                padded.extend(std::iter::repeat(Value::Null).take(self.right_width));
                if let Some(r) = self.combine(engine, outer, padded, Some(Side::Right))? { engine.charge(&r)?; output.push(r); }
            }
        }
        Ok(output)
    }

    /// A padded row has already failed the match test and only needs the merged
    /// and presence columns. `padded` is the side that is all NULLs.
    fn combine(&self, engine: &Execution, outer: &[Value], mut row: Row, padded: Option<Side>) -> Result<Option<Row>, SqlError> {
        if padded.is_none() {
            if let Some(on) = &self.on {
                let width = row.len();
                row.extend_from_slice(outer);
                if !is_true(&eval(engine, on, &row, &[])?) { return Ok(None); }
                row.truncate(width);
            }
        }
        for (a, b, merge) in &self.pairs {
            let x = eval(engine, a, &row, &[])?;
            let y = eval(engine, b, &row, &[])?;
            if padded.is_none() && types::compare(&x, &y)? != Some(Ordering::Equal) { return Ok(None); }
            if *merge { row.push(if x.is_null() { y } else { x }); }
        }
        for side in &self.marks { row.push(Value::Bool(padded != Some(*side))); }
        Ok(Some(row))
    }

    /// Join at most one row of each side.
    fn once(&self,e:&Execution,outer:&[Value],left:Option<Row>,right:Option<Row>) -> Result<Option<Row>,SqlError> {
        if let (Some(a),Some(b)) = (&left,&right) {
            let mut row = a.clone();
            row.extend_from_slice(b);
            if let Some(row) = self.combine(e,outer,row,None)? { return Ok(Some(row)); }
        }
        match (left,right) {
            (Some(a),_) if matches!(self.kind,JoinKind::Left | JoinKind::Full) => self.padded(e,outer,&a,Side::Right),
            (_,Some(b)) if matches!(self.kind,JoinKind::Right | JoinKind::Full) => self.padded(e,outer,&b,Side::Left),
            _ => Ok(None),
        }
    }

    /// A row that matches nothing, with NULLs for `side`.
    fn padded(&self,e:&Execution,outer:&[Value],row:&[Value],side:Side) -> Result<Option<Row>,SqlError> {
        let mut out = Vec::new();
        if side == Side::Left { out.resize(self.left_width,Value::Null); }
        out.extend_from_slice(row);
        if side == Side::Right { out.extend(std::iter::repeat(Value::Null).take(self.right_width)); }
        self.combine(e,outer,out,Some(side))
    }

    /// Join `left`, whose rows have `before` parts, to the right side.
    fn tracked(&self,e:&Execution,outer:&[Value],left:Tracked,before:usize,at:usize,load:Load,keep:Keep) -> Result<Tracked,SqlError> {
        let db = e.engine;
        let mut out = Vec::new();
        if self.right.lateral() {
            for one in left {
                let mut context = one.1.clone();
                context.extend_from_slice(outer);
                let mark = e.engine.memory.mark();
                let right = self.right.tracked(e,&context,at,None,load,keep)?;
                e.engine.memory.release(mark);
                self.paired(e,outer,vec![one],right,before,&mut out)?;
            }
            return Ok(out);
        }
        let stored = matches!(&self.right,Source::Table(id,..) if *id >= FIRST_USER);
        let probe = if stored { self.probe(db)? } else { None };
        let Some(probe) = probe else {
            let right = self.right.tracked(e,outer,at,None,load,keep)?;
            self.paired(e,outer,left,right,before,&mut out)?;
            return Ok(out);
        };
        let tx = db.tx()?;
        for (parts,row) in &left {
            db.check_cancel()?;
            let start = out.len();
            probe.find(db,&tx,row,|spot,right| {
                if !keep(at,&right)? { return Ok(()); }
                let mut joined = row.clone();
                joined.extend_from_slice(&right);
                if let Some(r) = self.combine(e,outer,joined,None)? {
                    e.charge(&r)?;
                    let mut p = parts.clone();
                    p.push(Some((Some(spot),right)));
                    out.push((p,r));
                }
                Ok(())
            })?;
            if out.len() == start && self.kind == JoinKind::Left {
                if let Some(r) = self.padded(e,outer,row,Side::Right)? {
                    let mut p = parts.clone();
                    p.push(None);
                    out.push((p,r));
                }
            }
        }
        Ok(out)
    }

    fn paired(&self,e:&Execution,outer:&[Value],left:Tracked,right:Tracked,before:usize,out:&mut Tracked) -> Result<(),SqlError> {
        let (rights,rows): (Vec<Vec<Part>>,Vec<Row>) = right.into_iter().unzip();
        let lookup = Lookup::new(e,self.on.as_ref(),&self.pairs,self.left_width,self.right_width,&rows)?;
        let mut matched = vec![false; rows.len()];
        for (parts,row) in &left {
            e.engine.check_cancel()?;
            let mut found = false;
            for &n in lookup.of(e,row)? {
                let (Some(b),Some(more),Some(hit)) = (rows.get(n),rights.get(n),matched.get_mut(n)) else { continue; };
                e.engine.check_cancel()?;
                let mut joined = row.clone();
                joined.extend_from_slice(b);
                if let Some(r) = self.combine(e,outer,joined,None)? {
                    found = true;
                    *hit = true;
                    e.charge(&r)?;
                    let mut p = parts.clone();
                    p.extend(more.iter().cloned());
                    out.push((p,r));
                }
            }
            if !found && matches!(self.kind,JoinKind::Left | JoinKind::Full) {
                if let Some(r) = self.padded(e,outer,row,Side::Right)? {
                    let mut p = parts.clone();
                    p.extend(std::iter::repeat(None).take(self.right.leaves()));
                    out.push((p,r));
                }
            }
        }
        if matches!(self.kind,JoinKind::Right | JoinKind::Full) {
            for ((b,more),hit) in rows.iter().zip(rights).zip(matched) {
                if hit { continue; }
                if let Some(r) = self.padded(e,outer,b,Side::Left)? {
                    let mut p: Vec<Part> = Vec::new();
                    p.extend(std::iter::repeat(None).take(before));
                    p.extend(more);
                    out.push((p,r));
                }
            }
        }
        e.engine.memory.sub(lookup.bytes);
        Ok(())
    }

    fn execute(&self, engine: &Execution, outer: &[Value], left: &[Row], right: &[Row]) -> Result<Vec<Row>, SqlError> {
        let mut output = Vec::new();
        let mut matched = vec![false; right.len()];
        let lookup = Lookup::new(engine,self.on.as_ref(),&self.pairs,self.left_width,self.right_width,right)?;
        for a in left {
            engine.engine.check_cancel()?;
            let mut found = false;
            for &n in lookup.of(engine,a)? {
                let (Some(b),Some(hit)) = (right.get(n),matched.get_mut(n)) else { continue; };
                engine.engine.check_cancel()?;
                let mut row = a.clone();
                row.extend_from_slice(b);
                if let Some(row) = self.combine(engine, outer, row, None)? {
                    found = true;
                    *hit = true;
                    engine.charge(&row)?;
                    output.push(row);
                }
            }
            if !found && matches!(self.kind, JoinKind::Left | JoinKind::Full) {
                let mut row = a.clone();
                row.extend(std::iter::repeat(Value::Null).take(self.right_width));
                if let Some(row) = self.combine(engine, outer, row, Some(Side::Right))? { engine.charge(&row)?; output.push(row); }
            }
        }
        if matches!(self.kind, JoinKind::Right | JoinKind::Full) {
            for (b, hit) in right.iter().zip(matched) {
                if !hit {
                    let mut row = vec![Value::Null; self.left_width];
                    row.extend_from_slice(b);
                    if let Some(row) = self.combine(engine, outer, row, Some(Side::Left))? { engine.charge(&row)?; output.push(row); }
                }
            }
        }
        engine.engine.memory.sub(lookup.bytes);
        Ok(output)
    }
}

/// One source's share of a joined row: where the row is stored, unless it
/// can't be locked, and its values. None where an outer join padded it.
pub(super) type Part = Option<(Option<partitions::Spot>,Row)>;

/// Joined rows and the parts that they are made of.
pub(super) type Tracked = Vec<(Vec<Part>,Row)>;

/// The rows of a table that the policies let through, by the place of its row
/// mark. The condition can drive the scan.
pub(super) type Load<'a> = &'a dyn Fn(usize,Option<&Bound>) -> Result<Vec<(partitions::Spot,Row)>,SqlError>;

/// Whether the policies let a row of that table through.
pub(super) type Keep<'a> = &'a dyn Fn(usize,&Row) -> Result<bool,SqlError>;

/// Tables below are the system catalogs, which have no stored rows.
const FIRST_USER: u32 = 16384;

/// The name of a locking clause.
pub(super) fn strength(c: &sql::RowLock) -> &'static str {
    match c.strength { 0 => "FOR KEY SHARE", 1 => "FOR SHARE", 2 => "FOR NO KEY UPDATE", _ => "FOR UPDATE" }
}

/// Whether a locking clause is about this FROM entry.
fn applies(c: &sql::RowLock, r: &TableRef) -> bool {
    c.targets.is_empty() || c.targets.iter().any(|id| &id.name == r.alias.as_ref().unwrap_or(&r.name.name))
}

/// The locks that a query puts on everything in a subquery or view.
fn handed(locks: &[sql::RowLock], r: &TableRef) -> Vec<sql::RowLock> {
    locks.iter().filter(|c| applies(c,r)).map(|c| sql::RowLock { targets: Vec::new(), ..c.clone() }).collect()
}

/// Collect columns that aren't NULL in any row for which `b` is true.
pub(super) fn settled(b: &Bound, out: &mut BTreeSet<usize>) {
    match &b.kind {
        Kind::And(x,y) => { settled(x,out); settled(y,out); }
        Kind::Or(x,y) => {
            let (mut left,mut right) = (BTreeSet::new(),BTreeSet::new());
            settled(x,&mut left);
            settled(y,&mut right);
            out.extend(left.intersection(&right).copied());
        }
        Kind::IsNull { operand, negated: true } | Kind::IsBool { operand, value: Some(_), negated: false } => carried(operand,out),
        Kind::Not(x) => carried(x,out),
        Kind::InList { tests, .. } => if let Some(test) = tests.first() {
            // Each compares the same operand, on the left.
            if let Kind::Cmp(_,x,_) = &test.kind { carried(x,out); }
            else if let (Some((x,_)),Kind::InList { negated: false, .. }) = (crate::in_list::array(tests),&b.kind) { carried(x,out); }
        },
        Kind::Quantified { left, all: false, .. } => carried(left,out),
        _ => carried(b,out),
    }
}

/// Collect columns that make `b` NULL when they are.
fn carried(b: &Bound, out: &mut BTreeSet<usize>) {
    match &b.kind {
        Kind::Column(i) | Kind::WireColumn(i,_) => { out.insert(*i); }
        Kind::Cast { operand, .. } | Kind::Neg(operand) => carried(operand,out),
        Kind::Cmp(_,x,y) | Kind::Arith(_,x,y) | Kind::Like { operand: x, pattern: y, .. } => { carried(x,out); carried(y,out); }
        _ => {}
    }
}

#[derive(Debug,Clone,PartialEq)]
pub(super) struct RowMark {
    pub only: bool,
    pub system: u8,
    pub oid:u32,
    pub who:u32,
    pub mode:u8,
    pub how:u8,
}

/// Each comma-separated item has an independent ON namespace.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Input {
    first: Source,
    steps: Vec<Step>,
    /// How many columns its rows have.
    pub(super) width: usize,
    /// Whether it is a parenthesized join that reads the rows left of it.
    lateral: bool,
}

impl Input {
    /// Whether this is one table and nothing joined to it.
    pub(super) fn stored(&self) -> bool { self.steps.is_empty() && matches!(self.first,Source::Table(..)) }

    /// Whether this is one source that can be read backwards, with no join.
    pub(super) fn backward(&self) -> bool {
        self.steps.is_empty() && match &self.first {
            Source::Derived(plan) | Source::Lateral(plan) => plan.backward(),
            _ => true,
        }
    }

    pub fn access(&self,db:&Engine) -> Result<(),SqlError> {
        for src in std::iter::once(&self.first).chain(self.steps.iter().map(|s|&s.right)) {
            if let Source::Nested(input) = src { input.access(db)?; }
            let read = match src {
                Source::Table(id,_,_,only) => Some((id,*only)),
                Source::Sample(s,_) => Some((&s.table,s.only)),
                _ => None,
            };
            if let Some((id,only)) = read {
                if *id >= 16384 {
                    let table = db.input_table(*id)?;
                    for t in db.below(table,only) { db.tx()?.relation(t.oid,locks::ACCESS,locks::WAIT,&t.name)?; }
                }
            }
        }
        Ok(())
    }

    /// The joined row that `parts` make, after some of them were replaced by
    /// the rows' newer versions. None when they don't join any more.
    pub fn rejoin(&self,e:&Execution,outer:&[Value],parts:&[Part]) -> Result<Option<Row>,SqlError> {
        let n = self.first.leaves();
        let mut row = self.first.again(e,outer,parts.get(..n).ok_or_else(no_transaction)?)?;
        let mut rest = parts.get(n..).ok_or_else(no_transaction)?;
        for step in &self.steps {
            let n = step.right.leaves();
            let now = rest.get(..n).ok_or_else(no_transaction)?;
            rest = rest.get(n..).ok_or_else(no_transaction)?;
            let right = if step.right.lateral() {
                let mut context = row.clone().unwrap_or_else(|| vec![Value::Null; step.left_width]);
                context.extend_from_slice(outer);
                step.right.again(e,&context,now)?
            } else { step.right.again(e,outer,now)? };
            row = step.once(e,outer,row,right)?;
        }
        Ok(row)
    }

    /// The joined rows as ordinary execution finds them, each with the parts
    /// it is made of. `first` is the place of the first of them among the
    /// query's row marks.
    pub fn tracked(&self,e:&Execution,outer:&[Value],first:usize,filter:Option<&Bound>,load:Load,keep:Keep) -> Result<Tracked,SqlError> {
        // Without a row that WHERE drops, an outer join could make another.
        let filter = filter.filter(|_| !self.steps.iter().any(|s| matches!(s.kind,JoinKind::Right | JoinKind::Full)));
        let mut done = self.first.tracked(e,outer,first,filter,load,keep)?;
        let mut before = self.first.leaves();
        for step in &self.steps {
            done = step.tracked(e,outer,done,before,first.saturating_add(before),load,keep)?;
            before = before.saturating_add(step.right.leaves());
        }
        Ok(done)
    }

    /// How many parts a row of it has.
    pub fn leaves(&self) -> usize {
        self.steps.iter().fold(self.first.leaves(),|n,s| n.saturating_add(s.right.leaves()))
    }

    /// Turn outer joins into simpler ones where a padded row can't get through,
    /// because `held` has columns that aren't NULL in any row that does.
    pub fn reduce(&mut self,mut held:BTreeSet<usize>) {
        for step in self.steps.iter_mut().rev() {
            let (left,end) = (step.left_width,step.left_width.saturating_add(step.right_width));
            let (on_left,on_right) = (held.iter().any(|&i| i < left),held.iter().any(|&i| i >= left && i < end));
            step.kind = match step.kind {
                JoinKind::Left if on_right => JoinKind::Inner,
                JoinKind::Right if on_left => JoinKind::Inner,
                JoinKind::Full if on_left && on_right => JoinKind::Inner,
                JoinKind::Full if on_left => JoinKind::Left,
                JoinKind::Full if on_right => JoinKind::Right,
                kind => kind,
            };
            let mut matched = BTreeSet::new();
            if let Some(on) = &step.on { settled(on,&mut matched); }
            for (a,b,_) in &step.pairs { carried(a,&mut matched); carried(b,&mut matched); }
            let mut right: BTreeSet<usize> = held.iter().copied().collect();
            if matches!(step.kind,JoinKind::Inner | JoinKind::Left) { right.extend(matched.iter().copied()); }
            if matches!(step.kind,JoinKind::Inner | JoinKind::Right) { held.extend(matched); }
            held.retain(|&i| i < left);
            if let Source::Nested(input) = &mut step.right {
                input.reduce(right.into_iter().filter(|&i| i < end).filter_map(|i| i.checked_sub(left)).collect());
            }
        }
        if let Source::Nested(input) = &mut self.first { input.reduce(held); }
    }

    /// What the locking clauses do to each part of a row, in the order of
    /// `leaves`. `padded` is whether an outer join around it can leave it out.
    pub fn marks(&self,db:&Engine,item:&sql::FromItem,clauses:&[sql::RowLock],padded:bool,out:&mut Vec<RowMark>)
        -> Result<(),SqlError> {
        let sources = std::iter::once(&self.first).chain(self.steps.iter().map(|s|&s.right));
        let refs = std::iter::once(&item.first).chain(item.joins.iter().map(|j|&j.table));
        for (n,(src,r)) in sources.zip(refs).enumerate() {
            let own = n.checked_sub(1).and_then(|i| self.steps.get(i)).map_or(false,|s| matches!(s.kind,JoinKind::Left | JoinKind::Full));
            let padded = padded || own || self.steps.iter().skip(n).any(|s| matches!(s.kind,JoinKind::Right | JoinKind::Full));
            let alias = r.alias.as_ref().unwrap_or(&r.name.name);
            let named = clauses.iter().find_map(|c| c.targets.iter().find(|id| &id.name == alias).map(|id| (c,id)));
            let refuse = |what:&str| named.map_or(Ok(()),|(c,id)|
                Err(SqlError::at("0A000",format!("{} cannot be applied to {}",strength(c),what),id.position)));
            if let (Source::Nested(input),Some(item)) = (src,&r.nested) {
                if r.alias.is_some() { refuse("a join")?; }
                input.marks(db,item,clauses,padded,out)?;
                continue;
            }
            // The parser writes `(a JOIN b) j` as a subquery, with its star where the join begins.
            let join = r.derived.as_ref().map_or(false,|s| matches!(s.items.as_slice(),
                [SelectItem::Wildcard { position }] if *position == r.name.position));
            if join { refuse("a join")?; }
            let wanted: Vec<&sql::RowLock> = clauses.iter().filter(|c| applies(c,r)).collect();
            let lockable = match src {
                Source::Function(_) => { refuse("a function")?; false }
                Source::Cte(_) | Source::Changed(_) => { refuse("a WITH query")?; false }
                Source::Transition(_) => { refuse("a named tuplestore")?; false }
                Source::Nested(_) => false,
                _ => !wanted.is_empty(),
            };
            if let (true,true,Some(c)) = (lockable,padded,wanted.iter().max_by_key(|c| c.strength)) {
                return Err(SqlError::new("0A000",format!("{} cannot be applied to the nullable side of an outer join",strength(c))));
            }
            let mut mark = RowMark { oid:0,who:0,mode:0,how:locks::WAIT,system:0,only:false };
            match src {
                Source::Derived(plan) | Source::Lateral(plan) if plan.pulled => { out.extend(plan.marks.iter().cloned()); continue; }
                Source::Sequence(oid) if lockable => {
                    return Err(SqlError::new("42809",format!("cannot lock rows in sequence \"{}\"",db.reg_name(2205,*oid))));
                }
                Source::Prior(..) | Source::Before(..) if lockable => {
                    return Err(SqlError::new("0A000","row locking of a table that the same statement writes is not supported".to_string()));
                }
                Source::Table(..) | Source::Sample(..) => {
                    let (oid,who,system,only) = match src {
                        Source::Table(oid,who,system,only) => (oid,who,system,only),
                        Source::Sample(s,_) => (&s.table,&s.who,&s.system,&s.only),
                        _ => return Err(no_transaction()),
                    };
                    let t = db.input_table(*oid)?;
                    if lockable {
                        db.table_right_as(*who,t,"update",&[])?;
                        if t.view.is_some() {
                            return Err(SqlError::new("42809",format!("cannot lock rows in materialized view \"{}\"",t.name)));
                        }
                    }
                    if *oid >= FIRST_USER {
                        mark = RowMark { oid:*oid,who:*who,mode:0,how:locks::WAIT,system:*system,only:*only };
                        for c in &wanted {
                            mark.mode = mark.mode.max(match c.strength {
                                0 => locks::KEY_SHARE, 1 => locks::SHARE, 2 => locks::NO_KEY, _ => locks::UPDATE,
                            });
                            if c.nowait { mark.how = locks::NOWAIT; }
                            else if c.skip && mark.how == locks::WAIT { mark.how = locks::SKIP; }
                        }
                    }
                }
                _ => {}
            }
            out.push(mark);
        }
        Ok(())
    }

    pub fn plain(&self) -> bool {
        self.steps.is_empty() && matches!(self.first,Source::Table(..) | Source::Cte(_))
    }

    pub fn simple_cte(&self) -> Option<usize> {
        if self.steps.is_empty() {
            if let Source::Cte(id) = self.first { return Some(id); }
        }
        None
    }


    /// DML projections bind against an existing target. They never scan
    /// this input, so no additional SELECT or view expansion is needed.
    pub fn target(table:&Table,who:u32,system:u8) -> Self {
        let system = if system_columns::carried(table,system) { system } else { 0 };
        Self { first:Source::Table(table.oid,who,system,false), steps:Vec::new(),width:0,lateral:false }
    }

    /// What the first source's rows carry of the system columns.
    pub fn system_columns(&self) -> u8 {
        match &self.first { Source::Table(_,_,system,_) => *system, _ => 0 }
    }

    pub fn principal(&self) -> Option<u32> {
        match &self.first { Source::Table(_,who,..) => Some(*who), _ => None }
    }

    pub fn projection(&mut self) -> Option<&mut query::Plan> {
        if self.steps.is_empty() {
            if let Source::Derived(p) = &mut self.first { return Some(p); }
        }
        None
    }
    /// The one table this reads, and whether without its partitions.
    pub fn base<'a>(&self, engine: &'a Engine) -> Result<Option<(&'a Table,bool)>, SqlError> {
        if self.steps.is_empty() {
            if let Source::Table(id,_,_,only) = &self.first { return Ok(Some((engine.input_table(*id)?,*only))); }
        }
        Ok(None)
    }

    pub fn explain(&self, engine: &Engine, lines: &mut Vec<String>, mut depth: usize) -> Result<(), SqlError> {
        if self.steps.is_empty() && depth == 0 {
            if let Source::Derived(p) = &self.first { return p.explain(engine,lines); }
        }
        let show = |lines: &mut Vec<String>, depth: usize, source: &Source| -> Result<(),SqlError> {
            let label = match source {
                Source::Table(id,..) | Source::Before(id,..) => {
                    let only = matches!(source,Source::Table(_,_,_,true));
                    let table = engine.input_table(*id)?;
                    let path = access::Path::over(&Execution::new(engine),table,None,&[],only)?;
                    explain::scan(engine,lines,depth,table,&path,None,only);
                    return Ok(());
                }
                Source::Sample(sample,alias) => return engine.explain_sample(lines,depth,sample,alias),
                Source::Function(_) => "Function Scan",
                Source::Sequence(_) => "Sequence Scan",
                Source::Cte(_) | Source::Changed(_) | Source::Prior(..) => "CTE Scan",
                Source::Transition(_) => "Named Tuplestore Scan",
                Source::Lateral(_) | Source::Derived(_) => "Subquery Scan",
                Source::Nested(input) => return input.explain(engine,lines,depth),
            };
            explain::node(lines,depth,label);
            Ok(())
        };
        for step in self.steps.iter().rev() {
            let kind = match step.kind {
                JoinKind::Left => "Nested Loop Left Join", JoinKind::Right => "Nested Loop Right Join",
                JoinKind::Full => "Nested Loop Full Join", JoinKind::Inner => "Nested Loop",
            };
            explain::node(lines, depth, kind);
            depth = depth.saturating_add(6);
        }
        show(lines, depth, &self.first)?;
        for step in &self.steps {
            if let Some(p) = step.probe(engine)? {
                let many = p.parts.len() > 1;
                if many { explain::node(lines, depth, "Append"); }
                let depth = if many { depth.saturating_add(6) } else { depth };
                for (n,(table,idx)) in p.parts.iter().enumerate() {
                    explain::node(lines, depth, &format!("Index Scan using {} on {}", idx.spec.name, explain::part(p.table,table,n,many)));
                    if let Source::Table(id,..) = &self.first {
                        let first=engine.input_table(*id)?;
                        if let (Some(a), Some(b)) = (first.columns.get(p.slot),table.columns.get(p.column)) {
                            lines.push(format!("{}  Index Cond: ({} = {}.{})", " ".repeat(depth), b.name, first.name, a.name));
                        }
                    }
                }
            } else {
                show(lines, depth, &step.right)?;
            }
            depth = depth.saturating_sub(6);
        }
        Ok(())
    }

    /// The filter under a `Sample Scan`, which has no index path to show it.
    pub fn explain_filter(&self, engine: &Engine, lines: &mut Vec<String>, depth: usize, filter: Option<&Bound>)
        -> Result<(), SqlError> {
        let (Source::Sample(sample,_),true,Some(filter)) = (&self.first,self.steps.is_empty(),filter) else { return Ok(()); };
        let table = engine.input_table(sample.table)?;
        lines.push(format!("{}  Filter: {}"," ".repeat(depth),explain::expression(engine,table,filter,sql::MAX_HEIGHT)));
        Ok(())
    }

    /// Whether it has the same rows for every outer row of the statement.
    pub fn steady(&self, e: &Execution) -> bool {
        self.first.steady(e) && self.steps.iter().all(|s| {
            let width = s.left_width.saturating_add(s.right_width);
            s.right.steady(e) && s.on.as_ref().map_or(true,|on| correlated::local(on,width))
                && s.pairs.iter().all(|(a,b,_)| correlated::local(a,width) && correlated::local(b,width))
        })
    }

    pub fn predicates(&self) -> Vec<(&Bound, usize)> {
        let mut result = Vec::new();
        for step in &self.steps {
            if let Some(on) = &step.on {
                result.push((on, step.left_width.saturating_add(step.right_width)));
            }
        }
        result
    }
}

/// Whether a parenthesized join may read the rows left of it: it holds a
/// LATERAL subquery, or a function whose arguments can name something outside
/// it. The parser bounds how deep it nests.
fn has_lateral(item: &sql::FromItem) -> bool {
    let mut own = BTreeSet::new();
    range_names(item,&mut own);
    reads_outside(item,&own)
}

/// The names by which the tables inside `item` are known.
fn range_names<'a>(item: &'a sql::FromItem, out: &mut BTreeSet<&'a str>) {
    for r in std::iter::once(&item.first).chain(item.joins.iter().map(|j| &j.table)) {
        match &r.nested {
            Some(nested) => range_names(nested,out),
            None => { out.insert(r.alias.as_deref().unwrap_or(&r.name.name)); }
        }
    }
}

fn reads_outside(item: &sql::FromItem, own: &BTreeSet<&str>) -> bool {
    std::iter::once(&item.first).chain(item.joins.iter().map(|j| &j.table)).any(|r|
        r.lateral && r.derived.is_some() || r.nested.as_deref().is_some_and(|n| reads_outside(n,own))
            || r.function.iter().map(|f| &f.0).chain(r.rows_from.iter()).any(|call| names_outside(call,own)))
}

/// Whether `call` has a column reference that no name in `own` qualifies, or a
/// subquery, which may hold one.
fn names_outside(call: &sql::Expr, own: &BTreeSet<&str>) -> bool {
    let mut call = call.clone();
    let mut pending = vec![&mut call];
    let mut queries = Vec::new();
    while let Some(e) = pending.pop() {
        if let ExprKind::Column { table, .. } = &e.kind {
            if !table.as_deref().is_some_and(|t| own.contains(t)) { return true; }
        }
        views::children(e,&mut pending,&mut queries);
        if !queries.is_empty() { return true; }
    }
    false
}

/// The right side of a RIGHT or FULL join, which LATERAL can't let read the
/// left side. `context` holds that left side, `left`, to tell the error.
fn bind_preserved(engine: &Engine, r: &TableRef, left: &Scope, outer: Option<&Scope>, context: &Scope)
    -> Result<(Scope, Source), SqlError> {
    let mut alone = Scope { plan_depth: left.plan_depth, ctes: left.ctes.clone(), ..Scope::default() };
    alone.enclose(outer,None);
    alone.locks = context.locks.clone();
    Source::bind(engine,r,&alone).map_err(|e| {
        if e.code != "42P01" || Source::bind(engine,r,context).is_err() { return e; }
        // The table is there, on the left, so it isn't missing.
        let message = e.message.replace("missing FROM-clause", "invalid reference to FROM-clause");
        let mut refused = SqlError { code: codes::INVALID_COLUMN_REFERENCE, message, ..e };
        refused.detail = Some("The combining JOIN type must be INNER or LEFT for a LATERAL reference.".to_string());
        refused.hint = None;
        refused
    })
}

pub(super) fn bind_from(engine: &Engine, env: &Scope, from: &[sql::FromItem], outer: Option<&Scope>) -> Result<(Scope, Vec<Input>), SqlError> {
    let mut scope = Scope::default();
    scope.plan_depth = env.plan_depth;
    scope.ctes = env.ctes.clone();
    let mut inputs = Vec::new();
    for item in from {
        // A LATERAL item of a join sees the FROM items before the join too. Bound
        // as one parenthesized join, it runs for each of their rows.
        let wrapped;
        let item = if !scope.columns.is_empty() && !item.joins.is_empty() && has_lateral(item) {
            let first = TableRef { sample: None, column_types: Vec::new(), item_columns: Vec::new(), lateral: false, rows_from: Vec::new(),
                function: None, derived: None, nested: Some(Box::new(item.clone())), name: item.first.name.clone(), alias: None,
                columns: Vec::new(), system_columns: item.first.system_columns, known: Vec::new(), only: false };
            wrapped = sql::FromItem { first, joins: Vec::new() };
            &wrapped
        } else { item };
        let mut context = scope.clone();
        context.enclose(outer,None);
        context.locks = env.locks.clone();
        let (mut local, first) = Source::bind(engine, &item.first, &context)?;
        local.plan_depth = env.plan_depth;
        local.ctes = env.ctes.clone();
        for (real, alias) in &scope.aliased { local.hidden.insert(real.clone(), (alias.clone(), false)); }
        for name in scope.names.keys() { local.hidden.insert(name.clone(), (name.clone(), false)); }
        let mut steps = Vec::new();
        for join in &item.joins {
            let mut context = local.clone();
            context.enclose(outer,None);
            context.locks = env.locks.clone();
            let (rhs, right) = if matches!(join.kind,JoinKind::Right | JoinKind::Full) {
                bind_preserved(engine,&join.table,&local,outer,&context)?
            } else { Source::bind(engine, &join.table, &context)? };
            steps.push(Step::bind(engine, &mut local, outer, rhs, right, join)?);
        }
        let width = local.columns.len();
        scope.append(local)?;
        inputs.push(Input { first, steps, width, lateral: false });
    }
    Ok((scope, inputs))
}

/// Finds the rows of the right side that can match a row of the left one,
/// by the values that a condition says must be equal.
pub(super) struct Lookup<'a> {
    /// What must be equal, of the left and of the right side.
    keys: Vec<(&'a Bound,&'a Bound)>,
    places: BTreeMap<Vec<u8>,Vec<usize>>,
    /// Every row, when no such values are known.
    every: Vec<usize>,
    /// What it has counted as held.
    pub bytes: usize,
}

impl<'a> Lookup<'a> {
    /// `on` and `pairs` read `left` columns followed by those of `rows`.
    pub fn new(engine: &Execution, on: Option<&'a Bound>, pairs: &'a [(Bound,Bound,bool)], left: usize, width: usize, rows: &[Row]) -> Result<Lookup<'a>,SqlError> {
        let mut lookup = Lookup { keys:Vec::new(),places:BTreeMap::new(),every:Vec::new(),bytes:0 };
        // Looking a few rows up costs more than comparing them.
        if rows.len() > 4 && !on.map_or(false,Bound::can_call) { lookup.keys = Self::equal(on,pairs,left,left.saturating_add(width)); }
        if lookup.keys.is_empty() {
            lookup.bytes = rows.len().saturating_mul(std::mem::size_of::<usize>());
            engine.hold(lookup.bytes)?;
            lookup.every = (0..rows.len()).collect();
            return Ok(lookup);
        }
        for (n,b) in rows.iter().enumerate() {
            engine.engine.check_cancel()?;
            let mut row = vec![Value::Null; left];
            row.extend_from_slice(b);
            if let Some(key) = Self::key(engine,lookup.keys.iter().map(|k| k.1),&row)? {
                let bytes = key.len().saturating_add(crate::query::KEY + std::mem::size_of::<usize>());
                engine.hold(bytes)?;
                lookup.bytes = lookup.bytes.saturating_add(bytes);
                lookup.places.entry(key).or_default().push(n);
            }
        }
        Ok(lookup)
    }

    fn equal(on: Option<&'a Bound>, pairs: &'a [(Bound,Bound,bool)], left: usize, end: usize) -> Vec<(&'a Bound,&'a Bound)> {
        let mut all: Vec<(&'a Bound,&'a Bound)> = pairs.iter().map(|(a,b,_)| (a,b)).collect();
        for term in access::terms(on) {
            if let Kind::Cmp(bind::CmpOp::Eq,a,b) = &term.kind { all.push((&**a,&**b)); }
        }
        all.into_iter().filter(|(a,b)| a.ty == b.ty && quiet(a) && quiet(b)).filter_map(|(a,b)| {
            let (x,y) = (span(a)?,span(b)?);
            if x.1 < left && y.0 >= left && y.1 < end { return Some((a,b)); }
            if y.1 < left && x.0 >= left && x.1 < end { return Some((b,a)); }
            None
        }).collect()
    }

    /// `None` when a part is NULL, which equals nothing.
    fn key<'b>(engine: &Execution, parts: impl Iterator<Item=&'b Bound>, row: &[Value]) -> Result<Option<Vec<u8>>,SqlError> {
        let mut key = Vec::new();
        for b in parts {
            let v = eval(engine,b,row,&[])?;
            if v.is_null() { return Ok(None); }
            catalog::encode_key_part(&v,&mut key);
        }
        Ok(Some(key))
    }

    /// The places of the rows that `row` of the left side has to be compared with.
    pub fn of(&self, engine: &Execution, row: &[Value]) -> Result<&[usize],SqlError> {
        if self.keys.is_empty() { return Ok(self.every.as_slice()); }
        let key = Self::key(engine,self.keys.iter().map(|k| k.0),row)?;
        Ok(key.and_then(|k| self.places.get(&k)).map_or(&[][..],Vec::as_slice))
    }
}

/// Whether `b` can be evaluated early, on rows the statement would otherwise
/// have dropped: it always gives the same value, and it cannot fail.
fn quiet(b: &Bound) -> bool {
    let fits = match &b.kind {
        Kind::Const(_) | Kind::Param(_) | Kind::Column(_) | Kind::WireColumn(..) | Kind::Cmp(..) | Kind::Distinct { .. }
        | Kind::And(..) | Kind::Or(..) | Kind::Not(_) | Kind::IsNull { .. } | Kind::IsBool { .. } | Kind::InList { .. } => true,
        Kind::Stable(..) => return true,
        Kind::Call(name,_) if name == crate::in_list::ANY => true,
        Kind::Cast { operand, .. } => matches!((operand.ty,b.ty),
            (Type::Int2,Type::Int4 | Type::Int8) | (Type::Int4,Type::Int8) | (Type::Varchar | Type::Bpchar,Type::Text)),
        _ => false,
    };
    fits && b.children().into_iter().all(quiet)
}

/// The first and the last column that `b` reads itself.
fn span(b: &Bound) -> Option<(usize,usize)> {
    if let Kind::Column(i) | Kind::WireColumn(i,_) = b.kind { return Some((i,i)); }
    b.children().into_iter().filter_map(span).reduce(|x,y| (x.0.min(y.0),x.1.max(y.1)))
}

/// The rows for which every term is true, each read as if it followed
/// `skip` other columns.
fn passing(engine: &Execution, rows: Vec<Row>, skip: usize, terms: &[&Bound]) -> Result<Vec<Row>,SqlError> {
    if terms.is_empty() { return Ok(rows); }
    let mut kept = Vec::new();
    for row in rows {
        engine.engine.check_cancel()?;
        let shifted = if skip == 0 { None } else {
            let mut r = vec![Value::Null; skip];
            r.extend_from_slice(&row);
            Some(r)
        };
        let mut pass = true;
        for t in terms {
            if !is_true(&eval(engine,t,shifted.as_ref().unwrap_or(&row),&[])?) { pass = false; break; }
        }
        if pass { kept.push(row); }
    }
    Ok(kept)
}

/// The rows of `inputs` side by side, after `ahead` columns that the caller
/// has not filled in yet. Parts of `filter` leave rows out as soon as their
/// columns are there; the caller still has to apply all of it.
pub(super) fn scan(engine: &Execution, inputs: &[Input], outer: &[Value], filter: Option<&Bound>, ahead: usize) -> Result<Vec<Row>, SqlError> {
    let total = inputs.iter().fold(ahead,|n,i| n.saturating_add(i.width));
    let terms: Vec<&Bound> = access::terms(filter).into_iter()
        .filter(|t| quiet(t) && span(t).map_or(false,|(a,b)| a >= ahead && b < total)).collect();
    let written: Vec<&Input> = inputs.iter().collect();
    let Some(order) = linked(inputs,&terms,ahead) else { return joined(engine,&written,outer,&terms,ahead); };
    // Where each column is meanwhile.
    let mut places: Vec<usize> = (0..total).collect();
    let mut taken = Vec::new();
    let mut next = ahead;
    for &n in &order {
        let Some(input) = inputs.get(n) else { continue; };
        let start = inputs.iter().take(n).fold(ahead,|n,i| n.saturating_add(i.width));
        for place in places.iter_mut().skip(start).take(input.width) {
            *place = next;
            next = next.saturating_add(1);
        }
        taken.push(input);
    }
    let elsewhere: Vec<Bound> = terms.iter().filter_map(|t| {
        let mut t = (*t).clone();
        relocate(&mut t,&places).then_some(t)
    }).collect();
    let mut rows = joined(engine,&taken,outer,&elsewhere.iter().collect::<Vec<_>>(),ahead)?;
    for row in &mut rows {
        engine.engine.check_cancel()?;
        let mut back = Vec::with_capacity(total);
        for &place in &places {
            back.push(row.get_mut(place).map_or(Value::Null,|v| std::mem::replace(v,Value::Null)));
        }
        *row = back;
    }
    Ok(rows)
}

/// The order to join `inputs` in when the written one would pair all rows of
/// two inputs although another input has an equality with what is there:
/// `FROM a, b, c WHERE a.x = c.x AND c.y = b.y`. `None` for the written one.
fn linked(inputs: &[Input], terms: &[&Bound], ahead: usize) -> Option<Vec<usize>> {
    // What is lateral reads the inputs before it, at their places.
    if inputs.len() < 3 || inputs.iter().any(|i| i.first.lateral() || i.steps.iter().any(|s| s.right.lateral())) { return None; }
    let input_of = |b: &Bound| -> Option<usize> {
        let (low,high) = span(b)?;
        let mut end = ahead;
        for (n,input) in inputs.iter().enumerate() {
            let start = end;
            end = end.saturating_add(input.width);
            if low < end { return (low >= start && high < end).then_some(n); }
        }
        None
    };
    let mut links = Vec::new();
    for t in terms {
        if let Kind::Cmp(bind::CmpOp::Eq,a,b) = &t.kind {
            if let (true,Some(x),Some(y)) = (a.ty == b.ty,input_of(a),input_of(b)) { links.push((x,y)); }
        }
    }
    let mut order = vec![0];
    while order.len() < inputs.len() {
        let mut next = None;
        for n in 0..inputs.len() {
            if order.contains(&n) { continue; }
            if links.iter().any(|&(x,y)| x == n && order.contains(&y) || y == n && order.contains(&x)) { next = Some(n); break; }
            if next.is_none() { next = Some(n); }
        }
        order.push(next?);
    }
    if order.iter().enumerate().all(|(i,&n)| i == n) { None } else { Some(order) }
}

/// Make a `quiet` expression read its columns at their new places. False
/// if it can't.
fn relocate(b: &mut Bound, places: &[usize]) -> bool {
    match &mut b.kind {
        Kind::Const(_) | Kind::Param(_) | Kind::Stable(..) => true,
        Kind::Column(i) | Kind::WireColumn(i,_) => match places.get(*i) {
            Some(&place) => { *i = place; true }
            None => false,
        },
        Kind::Cmp(_,x,y) | Kind::And(x,y) | Kind::Or(x,y) | Kind::Distinct { left: x, right: y, .. } =>
            relocate(x,places) && relocate(y,places),
        Kind::Not(x) | Kind::IsNull { operand: x, .. } | Kind::IsBool { operand: x, .. } | Kind::Cast { operand: x, .. } => relocate(x,places),
        Kind::Call(name,tests) if name == crate::in_list::ANY => {
            for t in tests { if !relocate(t,places) { return false; } }
            true
        }
        Kind::InList { tests, .. } => {
            for t in tests { if !relocate(t,places) { return false; } }
            true
        }
        _ => false,
    }
}

/// `scan` in the order given, with the `terms` that are `quiet` and read
/// only columns of `inputs`.
fn joined(engine: &Execution, inputs: &[&Input], outer: &[Value], terms: &[&Bound], ahead: usize) -> Result<Vec<Row>, SqlError> {
    let mut terms: Vec<(&Bound,usize,usize)> = terms.iter().filter_map(|t| span(t).map(|(a,b)| (*t,a,b))).collect();
    let mut rows = vec![vec![Value::Null; ahead]];
    let mut left = ahead;
    for (i, input) in inputs.iter().enumerate() {
        let width = left.saturating_add(input.width);
        let ready: Vec<_> = terms.iter().filter(|t| t.2 < width).copied().collect();
        terms.retain(|t| t.2 >= width);
        // Functions on the right of a comma can reference earlier inputs.
        if input.first.lateral() && (i > 0 || !outer.is_empty()) {
            let mut product = Vec::new();
            for a in &rows {
                let mut context = a.get(ahead..).unwrap_or_default().to_vec();
                context.extend_from_slice(outer);
                let mark = engine.engine.memory.mark();
                let mut part = input.first.rows(engine,&context)?;
                for step in &input.steps {
                    part = step.join(engine, outer, &part)?;
                }
                engine.engine.memory.release(mark);
                for b in part {
                    let mut row = a.clone();
                    row.extend(b);
                    engine.charge(&row)?;
                    product.push(row);
                }
            }
            let all: Vec<_> = ready.iter().map(|t| t.0).collect();
            rows = passing(engine,product,0,&all)?;
            left = width;
            continue;
        }
        let conjunction = |own: bool| ready.iter().filter(|t| own || t.1 < left).map(|t| t.0.clone())
            .reduce(|a,b| Bound::new(Kind::And(Box::new(a),Box::new(b)),Type::Bool,0));
        let mut step = Step { kind:JoinKind::Inner,right:Source::Cte(0),left_width:left,right_width:input.width,
            on:None,pairs:Vec::new(),marks:Vec::new() };
        if i > 0 && input.steps.is_empty() {
            if let Source::Table(id,who,system,only) = &input.first {
                step.right = Source::Table(*id,*who,*system,*only);
                step.on = conjunction(true);
                if step.probe(engine.engine)?.is_some() {
                    rows = step.join(engine,outer,&rows)?;
                    left = width;
                    continue;
                }
            }
        }
        let own: Vec<_> = ready.iter().filter(|t| t.1 >= left).copied().collect();
        let part = input.narrowed(engine,outer,own,left)?;
        if left == 0 {
            rows = part;
        } else {
            step.on = conjunction(false);
            rows = step.execute(engine,outer,&rows,&part)?;
        }
        left = width;
    }
    Ok(rows)
}
