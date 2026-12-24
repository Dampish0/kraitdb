//! Index access methods other than btree. Hash, GIN and GiST indexes are
//! ordinary WAL-logged B+trees whose physical keys come from crate `am`.
//! This module plans bitmap probes from WHERE terms; crate `syscat` resolves
//! operator classes and maps a logical key to its physical entries.
//! Probes only discard impossible rows; the heap always rechecks.
use super::*;
use am::Method;
use index::Index;
use store::Tid;
pub(super) use syscat::methods::{Installed, catalog, extension_class, class, default_class, gin_class, enum_class, handler_name, handler_oid, operator_oid,
    reloptions, resolve, stored, Access};

/// A bitmap probe: the intersection of groups, each the union (or, if
/// `all`, the intersection) of inclusive physical spans. An empty bound
/// is unbounded; a shorter bound covers every key with that prefix.
#[derive(Clone, Debug, Default)]
pub(super) struct Probe {
    pub groups: Vec<(bool,Vec<(Row,Row)>)>,
}

fn edge(key: &[Value]) -> btree::Bound<'_> {
    if key.is_empty() { btree::Bound::Unbounded } else { btree::Bound::Included(key) }
}

impl Probe {
    /// Row locators in TID order.
    pub fn tids(&self, engine: &Engine, tx: &Txn, index: u32) -> Result<Vec<Tid>,SqlError> {
        let mut result: Option<BTreeSet<Tid>> = None;
        for (all,spans) in &self.groups {
            let mut group: Option<BTreeSet<Tid>> = None;
            for (lo,hi) in spans {
                engine.check_cancel()?;
                let mut found = BTreeSet::new();
                tx.range(index,edge(lo),edge(hi),btree::Direction::Forward,|_,tid| { found.insert(tid); Ok(true) })?;
                group = Some(match group {
                    None => found,
                    Some(g) if *all => g.intersection(&found).copied().collect(),
                    Some(mut g) => { g.extend(found); g }
                });
            }
            let group = group.unwrap_or_default();
            result = Some(match result { None => group, Some(r) => r.intersection(&group).copied().collect() });
        }
        Ok(result.unwrap_or_default().into_iter().collect())
    }
}

/// Operators that probes can serve, as bound by the binder.
pub(super) fn folds(name: &str) -> bool {
    crate::extensions::symbol(name).is_some() || crate::search::symbol(name).is_some() || matches!(name,"#ext&&"|"#ext@>"|"#ext<@"|"#ext<<"|"#ext>>"|"#ext&<"|"#ext&>"|"#ext-|-"|"@>"|"<@"|"?"|"?|"|"?&")
}

/// The operator with its operands swapped, if it has a commutator.
fn commute(op: &str) -> Option<&'static str> {
    Some(match op { "&&" => "&&", "@>" => "<@", "<@" => "@>", "<<" => ">>", ">>" => "<<", "-|-" => "-|-", "=" => "=",
        "@@" => "@@",
        "%" => "%", "<%" => "%>", "%>" => "<%", "<<%" => "%>>", "%>>" => "<<%", _ => return None })
}

/// `column OP value` for one term against key column `n`, with the
/// operator commuted when the column is on the right.
fn term(engine: &Execution, index: &Index, n: usize, ty: Type, b: &Bound) -> Option<(String,Value)> {
    let (op,l,r) = match &b.kind {
        Kind::Cmp(bind::CmpOp::Eq,l,r) => ("=".to_string(),&**l,&**r),
        Kind::Like { operand, pattern, escape: None, negated: false, case_insensitive } =>
            ((if *case_insensitive { "~~*" } else { "~~" }).to_string(),&**operand,&**pattern),
        Kind::Call(name,args) if folds(name) => match args.as_slice() {
            [l,r] => (crate::extensions::symbol(name).or_else(|| crate::search::symbol(name))
                .unwrap_or_else(|| name.trim_start_matches("#ext")).to_string(),l,r),
            _ => return None,
        },
        _ => return None,
    };
    if index.matches(n,l) { return Some((op,access::literal(engine,r,ty)?)); }
    if index.matches(n,r) {
        let value = access::literal(engine,l,ty)?;
        return Some((commute(&op)?.to_string(),value));
    }
    None
}

fn hash_probe(engine: &Execution, index: &Index, ty: Type, tests: &[&Bound]) -> Option<(Probe,Vec<usize>)> {
    for (i,b) in tests.iter().enumerate() {
        let Some((op,v)) = term(engine,index,0,ty,b) else { continue; };
        if op != "=" { continue; }
        let spans = match am::hash_key(ty,&v) {
            Ok(Some(k)) => vec![(k.clone(),k)],
            Ok(None) => Vec::new(),
            Err(_) => continue,
        };
        return Some((Probe { groups: vec![(false,spans)] },vec![i]));
    }
    None
}

/// Every `column = value` term narrows the rows, on whichever columns.
fn bloom_probe(engine: &Execution, index: &Index, types: &[Type], tests: &[&Bound]) -> Option<(Probe,Vec<usize>)> {
    let mut probe = Probe::default();
    let mut used = Vec::new();
    for (i,b) in tests.iter().enumerate() {
        for (n,&ty) in types.iter().enumerate() {
            let Some((op,v)) = term(engine,index,n,ty,b) else { continue; };
            if op != "=" { continue; }
            let spans = match am::bloom::key(n,ty,&v) {
                Ok(Some(k)) => vec![(k.clone(),k)],
                Ok(None) => Vec::new(),
                Err(_) => continue,
            };
            probe.groups.push((false,spans));
            used.push(i);
            break;
        }
    }
    if used.is_empty() { return None; }
    Some((probe,used))
}

/// What a btree_gin column needs for a comparison or an IN list. The entry
/// is made from the value alone, so the value has to encode as a key of the
/// column's type.
fn scalar_need(engine: &Execution, index: &Index, n: usize, ty: Type, b: &Bound) -> Option<am::gin::Need> {
    use bind::CmpOp::*;
    let ask = |test: &Bound| {
        let (op,v) = access::comparison(engine,test,index,n,ty)?;
        if !v.is_null() { btree::encode(&[btree::Column::new(ty,false)],std::slice::from_ref(&v)).ok()?; }
        let op = match op { Eq => "=", Lt => "<", LtEq => "<=", Gt => ">", GtEq => ">=", NotEq => return None };
        am::gin::query(am::gin::Class::Scalar,op,&v).ok().flatten()
    };
    let Kind::InList { tests, negated: false } = &b.kind else { return ask(b); };
    let mut any = Vec::new();
    for test in tests {
        match ask(test)? {
            am::gin::Need::All(e) | am::gin::Need::Any(e) => any.extend(e),
            _ => return None,
        }
    }
    Some(am::gin::Need::Any(any))
}

/// btree_gin's `enum_ops` takes a named type, which `syscat` can't tell from a
/// composite one.
pub(super) fn check_enums(db: &Engine, spec: &sql::Access, access: &Access, columns: &[(Type,bool,bool)]) -> Result<(),SqlError> {
    for (n,(&oid,(ty,..))) in access.classes.iter().zip(columns).enumerate() {
        if !enum_class(oid) { continue; }
        if matches!(db.objects.types.get(&ty.oid()),Some(named::Named { kind: named::Data::Enum(_),.. })) { continue; }
        let name = db.type_name(*ty);
        return Err(match spec.opclasses.get(n).and_then(|c| c.as_deref()) {
            Some(class) => SqlError::new("42804",format!("operator class \"{}\" does not accept data type {}",class,name)),
            None => {
                let mut e = SqlError::new("42704",format!(
                    "data type {} has no default operator class for access method \"gin\"",name));
                e.hint = Some("You must specify an operator class for the index or define a default operator class for the data type.".to_string());
                e
            }
        });
    }
    Ok(())
}

fn gin_probe(engine: &Execution, index: &Index, access: &Access, types: &[Type], tests: &[&Bound]) -> Option<(Probe,Vec<usize>)> {
    let mut probe = Probe::default();
    let mut used = Vec::new();
    for (i,b) in tests.iter().enumerate() {
        for (n,ty) in types.iter().enumerate() {
            let Some(class) = access.classes.get(n).and_then(|c| gin_class(*c)) else { continue; };
            let need = if class == am::gin::Class::Scalar { scalar_need(engine,index,n,*ty,b) }
                else { term(engine,index,n,*ty,b).and_then(|(op,v)| am::gin::query(class,&op,&v).ok().flatten()) };
            let Some(need) = need else { continue; };
            let column = Value::Int2(i16::try_from(n).ok()?);
            let span = |e: Vec<u8>| { let k = vec![column.clone(),Value::Bytea(e)]; (k.clone(),k) };
            let whole = || vec![(vec![column.clone()],vec![column.clone()])];
            let group = match need {
                am::gin::Need::All(e) => (true,e.into_iter().map(span).collect()),
                am::gin::Need::Any(e) => (false,e.into_iter().map(span).collect()),
                am::gin::Need::Full => (false,whole()),
                am::gin::Need::Clauses(clauses) => {
                    if clauses.is_empty() { probe.groups.push((false,whole())); }
                    for clause in clauses {
                        let key = |e: Vec<u8>| vec![column.clone(),Value::Bytea(e)];
                        probe.groups.push((false,clause.into_iter().map(|(lo,hi)| (key(lo),key(hi))).collect()));
                    }
                    used.push(i);
                    break;
                }
            };
            probe.groups.push(group);
            used.push(i);
            break;
        }
    }
    if used.is_empty() { None } else { Some((probe,used)) }
}

fn gist_probe(engine: &Execution, index: &Index, access: &Access, types: &[Type], tests: &[&Bound]) -> Option<(Probe,Vec<usize>)> {
    let (scalars,range) = access.split(types);
    let mut prefix = Vec::new();
    let mut used = Vec::new();
    for n in 0..scalars {
        let ty = *types.get(n)?;
        let found = tests.iter().enumerate().find_map(|(i,b)| match term(engine,index,n,ty,b) {
            Some((op,v)) if op == "=" && !v.is_null() => Some((i,v)),
            _ => None,
        });
        let Some((i,v)) = found else { break; };
        prefix.push(v);
        used.push(i);
    }
    let complete = prefix.len() == scalars;
    if let (true,Some(r)) = (complete,range) {
        let ty = *types.get(r)?;
        for (i,b) in tests.iter().enumerate() {
            let Some((op,v)) = term(engine,index,r,ty,b) else { continue; };
            let Ok(Some(windows)) = am::gist::windows(&op,ty,&v) else { continue; };
            let spans = windows.into_iter().map(|w| {
                let mut lo = prefix.clone();
                lo.push(Value::Int2(w.class));
                let mut hi = lo.clone();
                lo.extend(w.lo);
                hi.extend(w.hi);
                (lo,hi)
            }).collect();
            used.push(i);
            return Some((Probe { groups: vec![(false,spans)] },used));
        }
    }
    if prefix.is_empty() { return None; }
    Some((Probe { groups: vec![(false,vec![(prefix.clone(),prefix)])] },used))
}

/// Logical key types of an index.
pub(super) fn types(table: &Table, index: &Index) -> Vec<Type> {
    index.keys.iter().enumerate().map(|(n,&k)| match index.extra.expressions.get(&n) {
        Some((_,b)) => b.ty,
        None => table.columns.get(k).map_or(Type::Unknown,|c| c.ty),
    }).collect()
}

/// The non-btree index serving the most WHERE terms.
pub(super) fn probe<'a>(engine: &Execution, table: &'a Table, tests: &[&Bound]) -> Option<(&'a Index,Probe,Vec<usize>)> {
    let mut best: Option<(&Index,Probe,Vec<usize>)> = None;
    for index in &table.indexes {
        let Some(access) = &index.extra.access else { continue; };
        if !index.implied(tests) { continue; }
        let types = types(table,index);
        let found = match access.method {
            Method::Hash => hash_probe(engine,index,*types.first()?,tests),
            Method::Gin => gin_probe(engine,index,access,&types,tests),
            Method::Gist => gist_probe(engine,index,access,&types,tests),
            Method::Bloom => bloom_probe(engine,index,&types,tests),
        };
        if let Some((p,used)) = found {
            if best.as_ref().map_or(true,|b| used.len() > b.2.len()) { best = Some((index,p,used)); }
        }
    }
    best
}

/// A used term as PostgreSQL prints it in Index Cond: column first.
pub(super) fn index_cond(index: &Index, b: &Bound) -> Bound {
    let swap = |l: &Bound, r: &Bound| (0..index.keys.len()).any(|n| index.matches(n,r)) && !(0..index.keys.len()).any(|n| index.matches(n,l));
    let mut out = b.clone();
    match &b.kind {
        Kind::Cmp(op,l,r) if swap(l,r) => {
            use bind::CmpOp::*;
            let op = match op { Lt => Gt, Gt => Lt, LtEq => GtEq, GtEq => LtEq, other => *other };
            out.kind = Kind::Cmp(op,r.clone(),l.clone());
        }
        Kind::Call(name,args) if folds(name) => if let [l,r] = args.as_slice() {
            if let Some(swapped) = crate::search::swapped(name).filter(|_| swap(l,r)) {
                out.kind = Kind::Call(swapped,vec![r.clone(),l.clone()]);
            } else if swap(l,r) {
                let op = crate::extensions::symbol(name).unwrap_or_else(|| name.trim_start_matches("#ext"));
                if let Some(c) = commute(op) {
                    let prefix = name.strip_suffix(op).unwrap_or("");
                    out.kind = Kind::Call(format!("{}{}",prefix,c),vec![r.clone(),l.clone()]);
                }
            }
        },
        _ => {}
    }
    out
}

/// The operator class name pg_get_indexdef shows after key column `n`:
/// only a class that is not the column type's default.
pub(super) fn shown_class(table: &Table, index: &Index, n: usize) -> Option<String> {
    if let Some(&c) = index.extra.classes.get(&n) { return class(c).map(|c| c.name.to_string()); }
    let access = index.extra.access.as_ref()?;
    let oid = *access.classes.get(n)?;
    let c = class(oid)?;
    let ty = *types(table,index).get(n)?;
    if default_class(c.method,ty).map(|d| d.oid) == Some(oid) { return None; }
    Some(c.name.to_string())
}

/// conexclop of an exclusion constraint as an oid[] literal.
pub(super) fn exclusion_operators(table: &Table, index: &Index) -> String {
    let types = types(table,index);
    let ops: Vec<String> = types.iter().enumerate().map(|(n,ty)| {
        let op = index.extra.access.as_ref().and_then(|a| a.operators.get(n)).map_or("=",|o| o.as_str());
        operator_oid(op,*ty).to_string()
    }).collect();
    format!("{{{}}}",ops.join(","))
}
