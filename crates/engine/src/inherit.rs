//! Table inheritance: the tables that `INHERITS` a table's columns, and how
//! their rows read as rows of it.
//!
//! A child has its parents' columns by name, not by position, and may have
//! more. A [`Lens`] is the way from the one row to the other. `inherit_ddl`
//! creates, changes and drops such tables.
use super::*;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use store::Tid;

/// For each column of a parent, its place in the child. None where the rows
/// have the same columns at the same places.
pub(super) type Lens = Option<Arc<Vec<usize>>>;

/// A table that holds rows of the one that a statement names.
#[derive(Clone)]
pub(super) struct Member<'a> {
    pub table: &'a Table,
    pub lens: Lens,
}

impl Member<'_> {
    /// Its rows, as rows of the named table.
    pub fn scan(&self, tx: &store::Txn, cancel: Option<&AtomicBool>) -> Result<Vec<(Tid,Row)>,SqlError> {
        let rows = self.table.scan(tx,cancel)?;
        if self.lens.is_none() { return Ok(rows); }
        Ok(rows.into_iter().map(|(tid,row)| (tid,through(&self.lens,row))).collect())
    }

    /// Where the named table's column `i` is here.
    pub fn slot(&self, i: usize) -> usize { place(&self.lens,i) }
}

/// Where the parent's column `i` is in the child.
pub(super) fn place(lens: &Lens, i: usize) -> usize {
    lens.as_ref().map_or(i,|l| l.get(i).copied().unwrap_or(usize::MAX))
}

/// A child's row as its parent's.
pub(super) fn through(lens: &Lens, row: Row) -> Row {
    match lens {
        Some(l) => l.iter().map(|&i| row.get(i).cloned().unwrap_or(Value::Null)).collect(),
        None => row,
    }
}

/// The child's row `full` with the parent's columns from `seen`.
pub(super) fn laid(lens: &Lens, full: &Row, seen: Row) -> Row {
    let Some(l) = lens else { return seen; };
    let mut row = full.clone();
    for (&i,v) in l.iter().zip(seen) {
        if let Some(slot) = row.get_mut(i) { *slot = v; }
    }
    row
}

fn inner(b: &mut Bound) -> Vec<&mut Bound> {
    use Kind::*;
    match &mut b.kind {
        Extra(_) | Held(..) | Param(_) | Const(_) | NumericLiteral(_) | Agg(_) | OuterAgg(_) | WireColumn(..) | Column(_) | ArrayQuery(_) | Scalar(_) | Exists(_) => Vec::new(),
        Stable(operand,_) | TypeOf(operand) | Quantified { left: operand, .. } | Cast { operand, .. } | Neg(operand) | Not(operand)
        | IsNull { operand, .. } | IsBool { operand, .. } => vec![&mut **operand],
        Arith(_, a, b) | Cmp(_, a, b) | Pow(a, b) | Concat(a, b) | And(a, b) | Or(a, b)
        | Distinct { left: a, right: b, .. } | NullIf { value: a, other: b } | Quantify { left: a, array: b, .. } => vec![&mut **a, &mut **b],
        Grouping(args) | Call(_, args) | User(_, args) | Func(_, args) | Coalesce(args) | InList { tests: args, .. }
        | Rows { left: args, .. } | Extreme { args, .. } => args.iter_mut().collect(),
        Once { values, test } => values.iter_mut().chain(std::iter::once(&mut **test)).collect(),
        Like { operand, pattern, escape, .. } => {
            let mut v = vec![&mut **operand, &mut **pattern];
            if let Some(e) = escape { v.push(&mut **e); }
            v
        }
        Case { whens, else_result } => {
            let mut v = Vec::new();
            for (a, b) in whens { v.push(a); v.push(b); }
            if let Some(e) = else_result { v.push(&mut **e); }
            v
        }
    }
}

/// A condition on the parent's row as one on the child's, to choose an access
/// path by and to print. Sub-queries keep the parent's columns.
pub(super) fn mapped(lens: &Lens, b: &Bound) -> Bound {
    let mut all = b.clone();
    if lens.is_none() { return all; }
    let mut work = vec![&mut all];
    while let Some(b) = work.pop() {
        match &mut b.kind {
            Kind::Column(i) | Kind::WireColumn(i,_) => *i = place(lens,*i),
            _ => work.extend(inner(b)),
        }
    }
    all
}

/// How rows of `child` read as rows of `t`.
pub(super) fn lens(t: &Table, child: &Table) -> Lens {
    if t.oid == child.oid { return None; }
    let at: Vec<usize> = t.columns.iter().map(|c| child.column_index(&c.name).unwrap_or(usize::MAX)).collect();
    let same = child.columns.len() == at.len() && at.iter().enumerate().all(|(n,&i)| n == i);
    if same { None } else { Some(Arc::new(at)) }
}

impl Engine {
    /// The tables that inherit directly from `t`, the oldest first.
    pub(super) fn heirs(&self, t: &Table) -> Vec<&Table> {
        if !t.part.heirs { return Vec::new(); }
        let mut all: Vec<&Table> = self.tables.values().filter(|c| c.part.inherits.contains(&t.oid)).collect();
        all.sort_by_key(|c| c.oid);
        all
    }

    /// `t` and every table that inherits from it, each once and the nearest first.
    pub(super) fn descendants<'a>(&'a self, t: &'a Table) -> Vec<&'a Table> {
        let mut all = vec![t];
        let mut at = 0usize;
        while let Some(t) = all.get(at).copied() {
            for c in self.heirs(t) {
                if !all.iter().any(|a| a.oid == c.oid) { all.push(c); }
            }
            at = at.saturating_add(1);
        }
        all
    }

    /// The tables whose rows a statement that names `t` reads.
    pub(super) fn members<'a>(&'a self, t: &'a Table, only: bool) -> Vec<Member<'a>> {
        if only { return vec![Member { table:t,lens:None }]; }
        if !t.part.heirs { return self.leaves(t).into_iter().map(|table| Member { table,lens:None }).collect(); }
        self.descendants(t).into_iter().map(|table| Member { table,lens:lens(t,table) }).collect()
    }

    /// The tables that a statement that names `t` locks.
    pub(super) fn below<'a>(&'a self, t: &'a Table, only: bool) -> Vec<&'a Table> {
        if only { vec![t] } else if t.part.heirs { self.descendants(t) } else { self.tree(t) }
    }

    /// Every table that `t` inherits from, directly or not.
    pub(super) fn ancestors(&self, t: &Table) -> Vec<u32> {
        let mut all = t.part.inherits.clone();
        let mut at = 0usize;
        while let Some(oid) = all.get(at).copied() {
            if let Some(p) = self.tables.of(oid) {
                for up in &p.part.inherits { if !all.contains(up) { all.push(*up); } }
            }
            at = at.saturating_add(1);
        }
        all
    }

    /// A row read from the table `home` as a row of the table `named`.
    pub(super) fn seen(&self, named: u32, home: u32, row: Row) -> Result<Row,SqlError> {
        if named == home { return Ok(row); }
        Ok(through(&lens(self.trigger_table(named)?,self.trigger_table(home)?),row))
    }
}
