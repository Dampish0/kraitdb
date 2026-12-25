//! The rows of `pg_depend` and `pg_rewrite`. Nothing is stored for them:
//! the definitions hold the OIDs of what they use, and the rows are worked
//! out from those. pg_dump puts objects in an order that restores with them.
//!
//! What PostgreSQL pins (its own objects) has no rows here either.
use super::*;
use index::Index;
use system::{id, num, text, Rows};

const TYPE: u32 = 1247;
const FUNCTION: u32 = 1255;
const RELATION: u32 = 1259;
const DEFAULT: u32 = 2604;
const CAST: u32 = 2605;
const CONSTRAINT: u32 = 2606;
const LANGUAGE: u32 = 2612;
const OPERATOR: u32 = 2617;
const RULE: u32 = 2618;
const NAMESPACE: u32 = 2615;
const TRIGGER: u32 = 2620;
const POLICY: u32 = 3256;
const STATISTICS: u32 = 3381;
const COLLATION: u32 = 3456;
const PLPGSQL: u32 = 13671;

/// The catalog, the OID in it and the column's number, or 0.
type Object = (u32, u32, usize);

/// How an object goes with the one that it depends on.
const NORMAL: &str = "n";
/// Dropped along with it.
const AUTO: &str = "a";
/// A part of it.
const INTERNAL: &str = "i";
/// A partition's part of its parent's object, and of its own table.
const PARENT: &str = "P";
const HOLDER: &str = "S";

struct Edges<'a> {
    db: &'a Engine,
    found: BTreeSet<(Object, Object, &'static str)>,
    /// What PostgreSQL records a second time.
    again: Vec<(Object, Object, &'static str)>,
}

impl Edges<'_> {
    fn add(&mut self, from: Object, to: Object, kind: &'static str) {
        let user = to.1 >= 16384 || to.0 == NAMESPACE && to.1 == 2200 || to.0 == LANGUAGE && to.1 == PLPGSQL;
        if user { self.found.insert((from, to, kind)); }
    }

    fn calls(&mut self, from: Object, ids: &[u32]) {
        let db = self.db;
        for &f in ids.iter().filter(|&f| db.objects.functions.contains_key(f)) { self.add(from, (FUNCTION, f, 0), NORMAL); }
    }

    /// A rule goes with its own relation and needs the others that it names.
    fn rules(&mut self) {
        let db = self.db;
        for (&oid, rule) in &db.objects.rules.list {
            let from = (RULE, oid, 0);
            self.add(from, (RELATION, rule.rel, 0), AUTO);
            for (other, _) in &rule.refs {
                if *other != rule.rel { self.add(from, (RELATION, *other, 0), NORMAL); }
            }
        }
    }

    /// The functions and sequences that a stored expression names.
    fn expression(&mut self, from: Object, e: &sql::Expr) -> Result<(), SqlError> {
        self.calls(from, &literals::calls(e));
        for relation in sequence::named(e)? { self.add(from, (RELATION, relation, 0), NORMAL); }
        for ty in stored_types::cast_types(e) { self.add(from, (TYPE, ty, 0), NORMAL); }
        Ok(())
    }

    fn columns(&mut self, from: Object, t: &Table, slots: impl IntoIterator<Item = usize>, kind: &'static str) {
        for i in slots {
            if i < t.columns.len() { self.add(from, (RELATION, t.oid, i.saturating_add(1)), kind); }
        }
    }

    /// The columns of `t` that a clause names, going by its words.
    fn written(&mut self, from: Object, t: &Table, source: &str, kind: &'static str) {
        let words = views::words(source);
        self.columns(from, t, t.columns.iter().enumerate()
            .filter(|(_, c)| words.as_ref().map_or(true, |w| w.contains(&c.name))).map(|(i, _)| i), kind);
    }

    fn relation(&mut self, t: &Table) -> Result<(), SqlError> {
        let db = self.db;
        let whole = (RELATION, t.oid, 0);
        self.add(whole, (NAMESPACE, t.schema, 0), NORMAL);
        self.add((TYPE, t.oid, 0), whole, INTERNAL);
        self.add((TYPE, system::row_array(t.oid), 0), (TYPE, t.oid, 0), INTERNAL);
        if let Some((parent, _)) = &t.part.parent { self.add(whole, (RELATION, *parent, 0), AUTO); }
        for parent in &t.part.inherits { self.add(whole, (RELATION, *parent, 0), NORMAL); }
        if let Some(key) = &t.part.key {
            for p in &key.parts {
                let used = p.expr.as_ref().map(|(_, b)| constraints::references(b)).unwrap_or_default();
                for i in used.into_iter().chain([p.slot]).filter(|&i| i < t.columns.len()) {
                    self.add((RELATION, t.oid, i.saturating_add(1)), whole, INTERNAL);
                }
                if let Some((e, _)) = &p.expr { self.expression(whole, e)?; }
            }
        }
        for (i, c) in t.columns.iter().enumerate() {
            let column = (RELATION, t.oid, i.saturating_add(1));
            self.add(column, (TYPE, system::declared_type(db, c), 0), NORMAL);
            self.add(column, (COLLATION, c.collation, 0), NORMAL);
            if t.view.is_some() || c.identity.is_some() { continue; }
            let default = (DEFAULT, system::default_oid(t.oid, i), 0);
            if let Some(e) = &c.generated {
                self.add(default, column, INTERNAL);
                self.expression(default, e)?;
                if let Some((_, b)) = t.generated.iter().find(|(n, _)| *n == i) {
                    self.columns(default, t, constraints::references(b), NORMAL);
                }
            } else if let Some(e) = &c.default {
                self.add(default, column, AUTO);
                self.expression(default, e)?;
                let named = (TYPE, system::declared_type(db, c), 0);
                if db.objects.types.contains_key(&named.1) && c.domain == 0 { self.add(default, named, NORMAL); }
            }
        }
        for x in &t.indexes { self.index(t, x)?; }
        for r in &t.rules { self.rule(t, r)?; }
        if let Some(v) = &t.view { self.view(t, v); }
        Ok(())
    }

    fn index(&mut self, t: &Table, x: &Index) -> Result<(), SqlError> {
        let mut columns: BTreeSet<usize> = x.keys.iter().chain(&x.extra.include).copied().collect();
        for (_, b) in x.extra.expressions.values().chain(&x.extra.predicate) { columns.extend(constraints::references(b)); }
        let index = (RELATION, x.oid, 0);
        let parent = self.db.up(x.oid);
        // Without a plain column to go with, it goes with the table.
        if x.keys.iter().all(|&i| i >= t.columns.len()) && x.extra.include.is_empty() { self.add(index, (RELATION, t.oid, 0), AUTO); }
        if x.owner == index::Owner::None {
            self.columns(index, t, columns, AUTO);
        } else {
            // A constraint has the OID of its index.
            let rule = (CONSTRAINT, x.oid, 0);
            self.add(index, rule, INTERNAL);
            self.columns(rule, t, columns, AUTO);
            if let Some(p) = parent {
                self.add(rule, (CONSTRAINT, p, 0), PARENT);
                self.add(rule, (RELATION, t.oid, 0), HOLDER);
            }
        }
        if let Some(p) = parent {
            self.add(index, (RELATION, p, 0), PARENT);
            self.add(index, (RELATION, t.oid, 0), HOLDER);
        }
        for (e, _) in x.extra.expressions.values().chain(&x.extra.predicate) { self.expression(index, e)?; }
        for (n, &i) in x.keys.iter().enumerate() {
            let own = t.columns.get(i).map_or(0, |c| c.collation);
            self.add(index, (COLLATION, x.extra.collations.get(&n).copied().unwrap_or(own), 0), NORMAL);
        }
        Ok(())
    }

    fn rule(&mut self, t: &Table, r: &constraints::Rule) -> Result<(), SqlError> {
        let rule = (CONSTRAINT, r.oid, 0);
        match &r.test {
            constraints::Test::Check(e) => {
                let used = constraints::references(&self.db.bound_check(t, e)?);
                if used.is_empty() { self.add(rule, (RELATION, t.oid, 0), AUTO); }
                self.columns(rule, t, used.iter().copied(), AUTO);
                self.columns(rule, t, used, NORMAL);
                self.expression(rule, e)?;
            }
            constraints::Test::Foreign(f) => {
                self.columns(rule, t, f.columns.iter().filter_map(|n| t.column_index(n)), AUTO);
                let Some(p) = self.db.tables.get(&f.parent) else { return Ok(()); };
                let keys: BTreeSet<usize> = f.keys.iter().filter_map(|n| p.column_index(n)).collect();
                self.columns(rule, p, keys.iter().copied(), NORMAL);
                let key = |x: &&Index| x.spec.unique && x.eligible() && x.keys.len() == keys.len() && x.keys.iter().all(|i| keys.contains(i));
                if let Some(x) = p.indexes.iter().find(key) { self.add(rule, (RELATION, x.oid, 0), NORMAL); }
            }
        }
        Ok(())
    }

    /// A view's query belongs to its `_RETURN` rule.
    fn view(&mut self, t: &Table, v: &views::Definition) {
        let rule = (RULE, t.oid, 0);
        self.add(rule, (RELATION, t.oid, 0), INTERNAL);
        self.calls(rule, &v.calls);
        let Some(facts) = self.db.view_reads(t.oid, v) else {
            self.relations(rule, &v.dependencies, &v.known, &v.source);
            return;
        };
        for &ty in facts.has() { self.add(rule, (TYPE, ty, 0), NORMAL); }
        let mut whole: BTreeSet<u32> = v.dependencies.iter().copied().collect();
        for &(relation, n) in facts.reads() {
            let Some(n) = usize::try_from(n).ok().filter(|&n| n > 0) else { continue; };
            self.add(rule, (RELATION, relation, n), NORMAL);
            whole.remove(&relation);
        }
        for relation in whole { self.add(rule, (RELATION, relation, 0), NORMAL); }
    }

    /// The relations that a stored query reads. `known` has the names that
    /// the query calls their columns, where those have changed. The columns
    /// are those whose name the text mentions.
    fn relations(&mut self, from: Object, dependencies: &[u32], known: &views::Known, source: &str) {
        let db = self.db;
        let words = views::words(source);
        for (n, &oid) in dependencies.iter().enumerate() {
            if oid < 16384 { continue; }
            let Some(t) = db.tables.of(oid) else {
                self.add(from, (RELATION, oid, 0), NORMAL);
                continue;
            };
            let old = known.get(n).filter(|names| !names.is_empty());
            let used: Vec<usize> = t.columns.iter().enumerate().filter(|(i, c)| {
                let name = old.map_or(Some(&c.name), |names| names.get(*i));
                name.map_or(false, |name| words.as_ref().map_or(true, |w| w.contains(name)))
            }).map(|(i, _)| i).collect();
            if used.is_empty() { self.add(from, (RELATION, oid, 0), NORMAL); }
            self.columns(from, t, used, NORMAL);
        }
    }

    fn sequences(&mut self) {
        let db = self.db;
        for s in db.objects.sequences.values() {
            let sequence = (RELATION, s.id, 0);
            self.add(sequence, (NAMESPACE, s.schema, 0), NORMAL);
            let Some((t, i, c)) = s.owner.as_ref().and_then(|(table, column)| {
                let t = db.tables.get(table)?;
                let i = t.column_index(column)?;
                Some((t, i, t.columns.get(i)?))
            }) else { continue; };
            self.add(sequence, (RELATION, t.oid, i.saturating_add(1)), if c.identity.is_some() { INTERNAL } else { AUTO });
        }
    }

    fn types(&mut self) -> Result<(), SqlError> {
        let db = self.db;
        for (&oid, t) in &db.objects.types {
            let ty = (TYPE, oid, 0);
            self.add(ty, (NAMESPACE, t.schema, 0), NORMAL);
            self.add((TYPE, types::array_oid(oid), 0), ty, INTERNAL);
            match &t.kind {
                named::Data::Enum(_) => {}
                named::Data::Multirange(range) => self.add(ty, (TYPE, *range, 0), INTERNAL),
                named::Data::Range(r) => {
                    self.add(ty, (TYPE, if r.domain != 0 { r.domain } else { r.subtype.oid() }, 0), NORMAL);
                    let [.., canonical, difference] = db.range_row(oid, r);
                    self.calls(ty, &[canonical, difference]);
                }
                named::Data::Composite(fields) => {
                    self.add((RELATION, oid, 0), ty, INTERNAL);
                    for (i, (_, field)) in fields.iter().enumerate() {
                        let domain = t.domains.get(i).copied().unwrap_or(0);
                        let used = if domain != 0 { domain } else { field.oid() };
                        self.add((RELATION, oid, i.saturating_add(1)), (TYPE, used, 0), NORMAL);
                    }
                }
                named::Data::Domain(d) => {
                    self.add(ty, (TYPE, if d.parent != 0 { d.parent } else { d.ty.oid() }, 0), NORMAL);
                    if let Some(e) = &d.default { self.expression(ty, e)?; }
                    for (i, e) in d.checks.values().enumerate() {
                        let rule = (CONSTRAINT, system::domain_check_oid(oid, i).unwrap_or(0), 0);
                        self.add(rule, ty, AUTO);
                        self.expression(rule, e)?;
                    }
                }
            }
        }
        for (&oid, c) in &db.objects.collations { self.add((COLLATION, oid, 0), (NAMESPACE, c.schema, 0), NORMAL); }
        for (&table, &(_, of)) in &db.objects.typed { self.add((RELATION, table, 0), (TYPE, of, 0), NORMAL); }
        for (&oid, c) in &db.objects.configurations {
            self.add((search_configs::CLASS, oid, 0), (NAMESPACE, c.schema, 0), NORMAL);
        }
        Ok(())
    }

    fn routines(&mut self) {
        let db = self.db;
        for (&oid, f) in &db.objects.functions {
            let routine = (FUNCTION, oid, 0);
            self.add(routine, (NAMESPACE, f.schema, 0), NORMAL);
            if f.language == "plpgsql" { self.add(routine, (LANGUAGE, PLPGSQL, 0), NORMAL); }
            let types: Vec<u32> = f.args.iter().map(|a| signature::declared_oid(a.ty, &a.declared))
                .chain(f.outputs.iter().zip(&f.results).map(|((_, ty), d)| signature::declared_oid(*ty, d))).collect();
            for ty in types { self.add(routine, (TYPE, ty, 0), NORMAL); }
            for ids in f.args.iter().map(|a| &a.bindings).chain(f.body_bindings.iter().filter(|_| f.sql_body)) { self.calls(routine, ids); }
            if let Some(a) = db.objects.aggregates.get(&oid) {
                self.calls(routine, &a.support);
                if let Ok(state) = a.state() { self.add(routine, (TYPE, signature::declared_oid(state.ty, &state.declared), 0), NORMAL); }
            }
        }
        for (&oid, o) in &db.objects.operators {
            let operator = (OPERATOR, oid, 0);
            self.add(operator, (NAMESPACE, o.schema, 0), NORMAL);
            self.calls(operator, &[o.function]);
            for a in o.def.left.iter().chain(&o.def.right) { self.add(operator, (TYPE, signature::declared_oid(a.ty, &a.declared), 0), NORMAL); }
        }
        for (&oid, c) in &db.objects.casts {
            let cast = (CAST, oid, 0);
            self.calls(cast, &[c.function]);
            for a in [&c.def.source, &c.def.target] { self.add(cast, (TYPE, signature::declared_oid(a.ty, &a.declared), 0), NORMAL); }
        }
    }

    /// Triggers, policies and statistics objects: they belong to a table.
    fn attached(&mut self) -> Result<(), SqlError> {
        let db = self.db;
        let table = |oid: u32| db.tables.of(oid);
        for (&oid, (tr, _)) in &db.objects.triggers {
            let trigger = (TRIGGER, oid, 0);
            self.add(trigger, (RELATION, tr.table_oid, 0), AUTO);
            if tr.constraint {
                let constraint = (CONSTRAINT, constraint_triggers::constraint_oid(oid), 0);
                self.add(constraint, (RELATION, tr.table_oid, 0), AUTO);
                self.add(constraint, trigger, INTERNAL);
            }
            if tr.from_oid != 0 { self.add(trigger, (RELATION, tr.from_oid, 0), AUTO); }
            self.calls(trigger, &[tr.function_oid]);
            self.calls(trigger, &tr.bindings);
            let Some(t) = table(tr.table_oid) else { continue; };
            self.columns(trigger, t, tr.columns.iter().filter_map(|c| t.column_index(c)), NORMAL);
            if !tr.condition.is_empty() {
                self.written(trigger, t, &tr.condition, NORMAL);
                // `UPDATE OF` and `WHEN` each record the columns they name.
                let words = views::words(&tr.condition);
                for c in tr.columns.iter().filter(|c| words.as_ref().map_or(true, |w| w.contains(*c))) {
                    if let Some(i) = t.column_index(c) { self.again.push((trigger, (RELATION, t.oid, i.saturating_add(1)), NORMAL)); }
                }
            }
        }
        for t in db.objects.events.values() { self.calls((event_triggers::CLASS, t.oid, 0), &[t.function]); }
        for (&oid, p) in &db.sec().policies {
            let policy = (POLICY, oid, 0);
            self.add(policy, (RELATION, p.table, 0), AUTO);
            for c in p.clauses().into_iter().filter(|c| !c.is_empty()) {
                self.calls(policy, &c.calls);
                if !c.queries() { self.expression(policy, &policies::stored_expression(&c.src)?)?; }
                self.relations(policy, &c.dependencies, &c.known, &c.src);
                // Without a sub-query, every name is one of its own table's.
                if !c.dependencies.is_empty() { continue; }
                if let Some(t) = table(p.table) { self.written(policy, t, &c.src, NORMAL); }
            }
        }
        for s in db.objects.extended.values() {
            let statistics = (STATISTICS, s.oid, 0);
            self.add(statistics, (NAMESPACE, s.schema, 0), NORMAL);
            let Some(t) = table(s.table) else { continue; };
            for item in &s.items {
                match item {
                    statistics_objects::Item::Column(c) => self.columns(statistics, t, t.column_index(c), AUTO),
                    statistics_objects::Item::Expression(e) => self.written(statistics, t, e, AUTO),
                }
            }
        }
        Ok(())
    }
}

impl Engine {
    pub(super) fn depend_rows(&self, rows: &mut Rows) -> Result<(), SqlError> {
        let mut edges = Edges { db: self, found: BTreeSet::new(), again: Vec::new() };
        for t in self.tables.values() {
            self.check_cancel()?;
            edges.relation(t)?;
        }
        edges.sequences();
        edges.types()?;
        edges.routines();
        edges.attached()?;
        edges.rules();
        for ((class, object, sub), (to, other, column), kind) in edges.found.into_iter().chain(edges.again) {
            rows.push(&[("classid", id(class)), ("objid", id(object)), ("objsubid", num(sub)), ("refclassid", id(to)),
                ("refobjid", id(other)), ("refobjsubid", num(column)), ("deptype", text(kind))]);
        }
        Ok(())
    }

    /// Each view's `_RETURN` rule, which has the view's OID. The query is not
    /// shown as a node tree: pg_get_viewdef() has its text.
    pub(super) fn rewrite_rows(&self, rows: &mut Rows) {
        for t in self.tables.values().filter(|t| t.view.is_some()) {
            rows.push(&[("oid", id(t.oid)), ("rulename", text("_RETURN")), ("ev_class", id(t.oid)), ("ev_type", text("1")),
                ("ev_enabled", text("O")), ("is_instead", Value::Bool(true)), ("ev_qual", text("<>")), ("ev_action", text("<>"))]);
        }
        for (&oid, rule) in &self.objects.rules.list {
            let letter = |b: u8| char::from(b).to_string();
            rows.push(&[("oid", id(oid)), ("rulename", text(&rule.name)), ("ev_class", id(rule.rel)), ("ev_type", text(&letter(rule.event))),
                ("ev_enabled", text(&letter(rule.enabled))), ("is_instead", Value::Bool(rule.instead)),
                ("ev_qual", text("<>")), ("ev_action", text("<>"))]);
        }
    }

    /// `pg_get_ruledef()` of a view's rule.
    pub(super) fn rule_text(&self, oid: u32, pretty: bool) -> Option<String> {
        if self.objects.rules.list.contains_key(&oid) { return self.ruledef(oid, pretty); }
        let t = self.tables.values().find(|t| t.oid == oid && t.view.is_some())?;
        let name = if pretty { self.reg_name(2205, oid) } else {
            format!("{}.{}", system::quote(self.space_name(t.schema)), system::quote(&t.name)) };
        Some(format!("CREATE RULE \"_RETURN\" AS\n    ON SELECT TO {} DO INSTEAD {}", name, self.view_sql(t, pretty)))
    }
}
