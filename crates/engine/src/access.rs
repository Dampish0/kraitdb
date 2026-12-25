//! Shared access path selection for SELECT, UPDATE, DELETE and EXPLAIN.
//! Bounds only discard impossible matches. Recheck the complete SQL predicate.
use super::*;
use bind::CmpOp;
use btree::{Bound as Edge, Direction};
use index::Index;
use store::Tid;

#[derive(Default)]
pub(super) struct Path<'a> {
    pub index: Option<&'a Index>,
    pub ordered: bool,
    pub backward: bool,
    pub used: Vec<usize>,
    /// The LIKE terms a btree serves by a key range, which stay in the filter.
    pub like: Vec<crate::like_range::Range>,
    spans: Vec<(Endpoint, Endpoint)>,
    /// A bitmap probe of a hash, GIN or GiST index.
    pub probe: Option<methods::Probe>,
    /// For a partitioned table, whose own storage is empty: the partitions
    /// that can hold a match, and how to read each.
    pub parts: Vec<(&'a Table, Path<'a>)>,
    /// How the rows it reads become rows of the table that was named.
    pub lens: inherit::Lens,
}

/// For every table that holds rows of `table`, an index led by column `slot`.
pub(super) fn led<'a>(engine: &'a Engine, table: &'a Table, slot: usize, only: bool) -> Option<Vec<(&'a Table, &'a Index)>> {
    if !only && table.part.heirs { return None; }
    let tables = if only { vec![table] } else { engine.leaves(table) };
    tables.into_iter().map(|t| t.indexes.iter().find(|x| !x.extra.invalid && x.extra.predicate.is_none() && x.extra.access.is_none() &&
        x.keys.first() == Some(&slot)).map(|x| (t,x))).collect()
}

struct Endpoint {
    key: Row,
    inclusive: bool,
}

impl Endpoint {
    fn new(prefix: &[Value], end: Option<(Value, bool)>) -> Endpoint {
        let mut key = prefix.to_vec();
        let mut inclusive = true;
        if let Some((v, inc)) = end {
            key.push(v);
            inclusive = inc;
        }
        Endpoint { key, inclusive }
    }

    fn edge(&self) -> Edge<'_> {
        if self.key.is_empty() { Edge::Unbounded }
        else if self.inclusive { Edge::Included(&self.key) }
        else { Edge::Excluded(&self.key) }
    }
}

/// Flatten conjunctions only. An OR arm alone never implies a safe restriction.
pub fn terms(filter: Option<&Bound>) -> Vec<&Bound> {
    let mut result = Vec::new();
    let mut stack: Vec<_> = filter.into_iter().collect();
    while let Some(b) = stack.pop() {
        if let Kind::And(a, c) = &b.kind {
            stack.push(c);
            stack.push(a);
        } else {
            result.push(b);
        }
    }
    result
}

pub fn column(b: &Bound) -> Option<usize> {
    match &b.kind {
        Kind::Cast { operand, truncate: None } if operand.ty == Type::Varchar && b.ty == Type::Text => {
            operand.kind.column_slot()
        }
        kind => kind.column_slot(),
    }
}

/// Only exact conversions are safe for endpoints, especially strict inequalities.
pub fn compatible(value: Value, ty: Type) -> Option<Value> {
    match (value, ty) {
        (Value::Int2(v), Type::Int4) => Some(Value::Int4(v as i32)),
        (Value::Int2(v), Type::Int8) => Some(Value::Int8(v as i64)),
        (Value::Int4(v), Type::Int2) => i16::try_from(v).ok().map(Value::Int2),
        (Value::Int8(v), Type::Int2) => i16::try_from(v).ok().map(Value::Int2),
        (Value::Int4(v), Type::Int8) => Some(Value::Int8(v as i64)),
        (Value::Int8(v), Type::Int4) => i32::try_from(v).ok().map(Value::Int4),
        (v, _) => Some(v),
    }
}

/// The engine replans per execution (including Execute of a portal).
/// Fold only row-independent operands. Leave failures for ordinary SQL
/// evaluation so short circuiting and empty relations keep working.
fn constant(b: &Bound) -> bool {
    match &b.kind {
        Kind::Const(_) | Kind::NumericLiteral(_) => true,
        Kind::Func(bind::Func::Replication(_),_) => false,
        Kind::Call(name,_) if crate::signals::volatile(name) || crate::lo_functions::is_function(name) || crate::extensions::volatile(name)
            || crate::search::volatile(name) => false,
        Kind::Call(name,_) if matches!(name.as_str(),"pg_sleep"|"clock_timestamp"|"random"|"random_normal"|"setseed"|"#extgen_random_uuid"|"set_config"|"nextval"|"setval"|"currval"|"lastval"|"txid_current"|"pg_current_xact_id"|"txid_current_if_assigned"|"pg_current_xact_id_if_assigned"|"pg_stat_reset"|"pg_stat_reset_single_table_counters"|"pg_stat_reset_shared"|"pg_stat_force_next_flush"|"pg_stat_statements_reset") => false,
        Kind::Call(..) | Kind::Func(..) | Kind::Arith(..) | Kind::Cast { .. } |
        Kind::Neg(_) | Kind::Pow(..) | Kind::Concat(..) => b.children().iter().all(|c| constant(c)),
        _ => false,
    }
}

fn stable(b: &Bound) -> bool {
    if matches!(&b.kind, Kind::Call(name,_) if matches!(name.as_str(),
        "now"|"current_date"|"current_time"|"localtime"|"localtimestamp"|"statement_timestamp"|
        "transaction_timestamp"|"current_timestamp"|"pg_trigger_depth")) { return true; }
    b.children().iter().any(|c| stable(c))
}

fn settle(engine: &Engine,arg: &mut Bound) {
    if matches!(arg.kind,Kind::Const(_) | Kind::Column(_) | Kind::WireColumn(..) | Kind::Param(_)) || !constant(arg) { return; }
    if let Ok(v) = eval(&Execution::new(engine),arg,&[],&[]) {
        arg.kind = if stable(arg) { Kind::Stable(Box::new(arg.clone()),v) } else { Kind::Const(v) };
    }
}

pub fn fold(engine: &Engine,b: &mut Bound) {
    match &mut b.kind {
        Kind::And(x,y) => { fold(engine,x); fold(engine,y); }
        // The array of `= ANY`.
        Kind::InList { tests,.. } if crate::in_list::array(tests).is_some() => {
            if let Some(Kind::Call(_,args)) = tests.first_mut().map(|t| &mut t.kind) {
                if let Some(array) = args.get_mut(1) { settle(engine,array); }
            }
        }
        Kind::Call(name,args) if methods::folds(name) => {
            for arg in args.iter_mut() {
                settle(engine,arg);
            }
        }
        Kind::Cmp(_,x,y) => {
            for arg in [x,y] {
                settle(engine,arg);
            }
        }
        _ => {}
    }
}

pub(super) fn literal(engine: &Execution, b: &Bound, ty: Type) -> Option<Value> {
    let mut base = b;
    while let Kind::Neg(inner) | Kind::Cast { operand: inner, .. } = &base.kind { base = inner; }
    if !matches!(base.kind, Kind::Stable(..) | Kind::Const(_) | Kind::NumericLiteral(_) | Kind::Param(_)) { return None; }
    // The plan for an unknown value is the one for any value; it never runs.
    if let Kind::Param(n) = base.kind { if engine.engine.valueless(n) { return Some(Value::Null); } }
    let v = eval(engine, b, &[], &[]).ok()?;
    compatible(v, ty)
}

pub(super) fn comparison(engine: &Execution, b: &Bound, index:&Index, i: usize, ty: Type) -> Option<(CmpOp, Value)> {
    use CmpOp::*;
    if let Kind::Cmp(op, a, c) = &b.kind {
        if index.matches(i,a) { return Some((*op, literal(engine, c, ty)?)); }
        if index.matches(i,c) {
            let reverse = match op { Lt => Gt, Gt => Lt, LtEq => GtEq, GtEq => LtEq, other => *other };
            return Some((reverse, literal(engine, a, ty)?));
        }
    }
    None
}

fn direction(index: &Index, sort: &[SortKey], skip: usize) -> Option<bool> {
    if sort.is_empty() || sort.len() > index.keys.len().saturating_sub(skip) { return None; }
    for reverse in [false, true] {
        let keys = index.spec.columns.iter().enumerate().skip(skip);
        if sort.iter().zip(keys).all(|(s, (i, c))| index.matches(i,&s.bound)
            && (s.descending != c.desc) == reverse && (s.nulls_first != c.nulls_first) == reverse) {
            return Some(reverse);
        }
    }
    None
}

impl<'a> Path<'a> {
    /// How to read `table`, with its partitions unless `only`. The rows of
    /// several partitions come in no order.
    pub fn over(engine: &Execution<'a>, table: &'a Table, filter: Option<&Bound>, sort: &[SortKey], only: bool) -> Result<Path<'a>, SqlError> {
        if !only && table.part.heirs {
            let members = engine.engine.members(table,false);
            if members.len() > 1 {
                let mut parts = Vec::new();
                for m in members {
                    let filter = filter.map(|f| inherit::mapped(&m.lens,f));
                    parts.push((m.table,Path { lens:m.lens,..Path::choose(engine,m.table,filter.as_ref(),&[]) }));
                }
                return Ok(Path { parts, ..Path::default() });
            }
        }
        if only || table.part.key.is_none() { return Ok(Path::choose(engine,table,filter,sort)); }
        let mut parts = Vec::new();
        for t in engine.engine.matching(engine,table,filter)? { parts.push((t,Path::choose(engine,t,filter,&[]))); }
        Ok(Path { parts, ..Path::default() })
    }

    pub fn choose(engine: &Execution, table: &'a Table, filter: Option<&Bound>, sort: &[SortKey]) -> Path<'a> {
        let mut best = Path::default();
        // Whether the best btree path has an equality or IN prefix.
        let mut best_eq = false;
        let tests = terms(filter);
        for index in &table.indexes {
            if index.extra.invalid || index.extra.access.is_some() || !index.implied(&tests) { continue; }
            let mut path = Path { index: Some(index), ..Path::default() };
            let mut prefix = Vec::new();
            for (i,c) in index.spec.columns.iter().enumerate() {
                let mut eq = None;
                let mut low = None;
                let mut high = None;
                let mut list = None;
                let mut likes = Vec::new();
                for (n, b) in tests.iter().enumerate() {
                    use CmpOp::*;
                    match &b.kind {
                        Kind::IsNull { operand, negated: false } if index.matches(i,operand) => {
                            eq = Some((n, Value::Null));
                        }
                        Kind::InList { tests, negated: false, .. } => {
                            let mut values = BTreeMap::new();
                            for test in crate::in_list::tests(engine, tests).iter().flat_map(|t| t.iter()) {
                                if let Some((Eq, value)) = comparison(engine, test, index,i, c.ty) {
                                    if let Ok(k) = btree::encode(&[*c], &[value.clone()]) {
                                        values.insert(k, value);
                                        continue;
                                    }
                                }
                                values.clear();
                                break;
                            }
                            if !values.is_empty() { list = Some((n, values)); }
                        }
                        Kind::Like { .. } => if let Some(range) = crate::like_range::range(engine,index,i,c.ty,n,b) {
                            match &range.upper {
                                None if range.exact => eq = Some((n, range.value(c.ty,&range.lower))),
                                upper => {
                                    let start = Some((n, (range.value(c.ty,&range.lower), true)));
                                    let end = upper.as_ref().map(|u| (n, (range.value(c.ty,u), false)));
                                    if c.desc { high = start; low = end; } else { low = start; high = end; }
                                }
                            }
                            likes.push(range);
                        },
                        _ => {
                            if let Some((op, v)) = comparison(engine, b, index,i, c.ty) {
                                match op {
                                    Eq => eq = Some((n, v)),
                                    NotEq => {}
                                    _ => {
                                        let end = Some((n, (v, matches!(op, LtEq | GtEq))));
                                        if matches!(op, Gt | GtEq) != c.desc { low = end; } else { high = end; }
                                    }
                                }
                            }
                        }
                    }
                }
                path.like.append(&mut likes);
                if let Some((n, v)) = eq {
                    path.used.push(n);
                    prefix.push(v);
                    continue;
                }
                if let Some((n, values)) = list {
                    path.used.push(n);
                    for (_, v) in values {
                        path.spans.push((Endpoint::new(&prefix, Some((v.clone(), true))),
                            Endpoint::new(&prefix, Some((v, true)))));
                    }
                } else {
                    if let Some((n, _)) = &low { path.used.push(*n); }
                    // One LIKE gives both ends.
                    if let Some((n, _)) = &high { if !path.used.contains(n) { path.used.push(*n); } }
                    path.spans.push((Endpoint::new(&prefix, low.map(|x| x.1)),
                        Endpoint::new(&prefix, high.map(|x| x.1))));
                }
                break;
            }
            if path.spans.is_empty() {
                path.spans.push((Endpoint::new(&prefix, None), Endpoint::new(&prefix, None)));
            }
            let eq = !prefix.is_empty() || path.spans.len() > 1;
            if let Some(back) = direction(index, sort, 0).or_else(|| direction(index, sort, prefix.len())) {
                path.ordered = true;
                path.backward = back;
                if back { path.spans.reverse(); }
            }
            if (path.ordered, path.used.len()) > (best.ordered, best.used.len()) {
                best = path;
                best_eq = eq;
            }
        }
        // Like PostgreSQL, an access method index serving a term beats a
        // btree path that only bounds a range and provides no order.
        if !best_eq && !best.ordered {
            // BRIN, as PostgreSQL plans it, gives way to any btree path.
            if let Some((index,probe,used)) = methods::probe(engine,table,&tests).filter(|p| best.index.is_none() || !methods::brin(p.0)) {
                return Path { index: Some(index), used, probe: Some(probe), ..Path::default() };
            }
        }
        best
    }

    /// `visit` also gets the table that the row is stored in. `calls` says
    /// that it may write through the transaction.
    pub fn scan<F>(&self, engine: &Engine, table: &Table, calls: bool, mut visit: F) -> Result<(), SqlError>
    where F: FnMut(&Table, Tid, Row) -> Result<bool, SqlError> {
        let own = [(table,self)];
        let parts: Vec<(&Table,&Path)> = if self.parts.is_empty() { own.to_vec() } else { self.parts.iter().map(|(t,p)| (*t,p)).collect() };
        // An invoked function can write through this transaction. Release
        // all scan borrows and freeze the input before calling it.
        if calls {
            let mut rows = Vec::new();
            for (t,path) in parts {
                path.read(engine, t, |tid, row| {
                    engine.check_cancel()?;
                    rows.push((t, tid, inherit::through(&path.lens,row)));
                    Ok(true)
                })?;
            }
            for (t, tid, row) in rows { if !visit(t, tid, row)? { break; } }
            return Ok(());
        }
        for (t,path) in parts {
            let mut more = true;
            path.read(engine, t, |tid, row| {
                more = visit(t, tid, inherit::through(&path.lens,row))?;
                Ok(more)
            })?;
            if !more { break; }
        }
        Ok(())
    }

    /// Counts one scan and the rows it returned for `pg_stat_*_tables`.
    fn read<F>(&self, engine: &Engine, table: &Table, mut visit: F) -> Result<(), SqlError>
    where F: FnMut(Tid, Row) -> Result<bool, SqlError> {
        let index = self.index.map(|i| i.oid);
        engine.counters.scan(table.oid, index, crate::settings::micros().unwrap_or(0));
        let mut seen: i64 = 0;
        let result = self.read_rows(engine, table, |tid, row| {
            seen = seen.saturating_add(1);
            visit(tid, row)
        });
        // PostgreSQL reads an unordered range through a bitmap, which counts
        // fetched heap tuples on the table but not on the index. A hash, GIN
        // or GiST probe is always a bitmap scan: the index reads one entry
        // per distinct heap tuple it hands back, and fetches none itself.
        let bitmap = self.probe.is_some() || self.index.is_some() && !self.ordered
            && self.spans.iter().any(|(lo, hi)| !(lo.inclusive && hi.inclusive && lo.key == hi.key));
        engine.counters.tuples(table.oid, index, seen, if bitmap { 0 } else { seen });
        result
    }

    fn read_rows<F>(&self, engine: &Engine, table: &Table, mut visit: F) -> Result<(), SqlError>
    where F: FnMut(Tid, Row) -> Result<bool, SqlError> {
        let configurations: Vec<usize> = table.columns.iter().enumerate()
            .filter(|(_, c)| c.ty.element().unwrap_or(c.ty) == types::Type::Regconfig).map(|(n, _)| n).collect();
        let mut visit = |tid: Tid, mut row: Row| {
            engine.name_configurations(&configurations, &mut row);
            visit(tid, row)
        };
        let tx = engine.tx()?;
        let index = match self.index {
            None => return tx.visit(table.oid, &mut visit),
            Some(index) => index,
        };
        if let Some(probe) = &self.probe {
            tx.read_relation(table.oid)?;
            for tid in probe.tids(engine,&tx,index.oid)? {
                if !visit(tid, fetch(&tx, table, tid)?)? { break; }
            }
            return Ok(());
        }
        let direction = if self.backward { Direction::Backward } else { Direction::Forward };
        for (lo, hi) in &self.spans {
            engine.check_cancel()?;
            let mut more = true;
            tx.range(index.oid, lo.edge(), hi.edge(), direction, |_, tid| {
                more = visit(tid, fetch(&tx, table, tid)?)?;
                Ok(more)
            })?;
            if !more { break; }
        }
        Ok(())
    }
}

pub fn fetch(tx: &Txn, table: &Table, tid: Tid) -> Result<Row, SqlError> {
    tx.get(table.oid, tid)?.ok_or_else(|| SqlError::new("XX001", "dangling index entry".to_string()))
}
