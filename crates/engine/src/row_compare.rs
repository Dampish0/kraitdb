//! Row comparisons. `(a, b) = (c, d)` compares column by column, so that a
//! NULL leaves the answer open only where it matters; it isn't one comparison
//! of two records. The same tests serve `(a, b) IN (SELECT ...)` and
//! `(a, b) = (SELECT ...)`. Also the binding of jsonb subscripts.
use super::*;
use crate::bind::{self, Binder, Bound, Coercion, CmpOp, Kind};
use crate::operator_call::{binary_op, is_comparison};
use sql::BinaryOp;

type Res<T> = Result<T, SqlError>;

/// The columns of a written `ROW(...)`.
pub(super) fn cells(b: &Bound) -> Option<&[Bound]> {
    match &b.kind {
        Kind::Call(name, fields) if name == "#row" => Some(fields),
        _ => None,
    }
}

fn boolean(kind: Kind, pos: usize) -> Bound { Bound::new(kind, Type::Bool, pos) }

/// `tests` joined from the left by AND or OR.
fn chain(tests: Vec<Bound>, and: bool, pos: usize) -> Bound {
    let mut out: Option<Bound> = None;
    for t in tests {
        out = Some(match out {
            None => t,
            Some(l) if and => boolean(Kind::And(Box::new(l), Box::new(t)), pos),
            Some(l) => boolean(Kind::Or(Box::new(l), Box::new(t)), pos),
        });
    }
    out.unwrap_or_else(|| boolean(Kind::Const(Value::Bool(and)), pos))
}

impl Binder<'_> {
    /// Each column's test by `symbol`.
    fn each_cell(&mut self, symbol: &str, l: &[Bound], r: &[Bound], at: usize, pos: usize) -> Res<Vec<Bound>> {
        if l.len() != r.len() {
            return Err(SqlError::at(codes::SYNTAX_ERROR, "unequal number of entries in row expressions".to_string(), at));
        }
        if l.is_empty() {
            return Err(SqlError::at("0A000", "cannot compare rows of zero length".to_string(), at));
        }
        let op = binary_op(symbol);
        let mut tests = Vec::new();
        for (a, b) in l.iter().zip(r) { tests.push(self.binary(&op, a.clone(), b.clone(), at, pos)?); }
        Ok(tests)
    }

    /// The comparison of two written rows; `None` for any other operands.
    pub(super) fn row_test(&mut self, symbol: &str, l: &Bound, r: &Bound, at: usize, pos: usize) -> Res<Option<Bound>> {
        let (Some(a), Some(b)) = (cells(l), cells(r)) else { return Ok(None); };
        if !is_comparison(symbol) { return Ok(None); }
        // The tests of `<` read a value several times, so that others than
        // plain ones go into slots first.
        let plain = |b: &Bound| match &b.kind {
            Kind::Column(_) | Kind::WireColumn(..) | Kind::Const(_) | Kind::NumericLiteral(_) | Kind::Param(_) | Kind::Stable(..) => true,
            Kind::Cast { operand, .. } => matches!(operand.kind, Kind::Column(_) | Kind::WireColumn(..) | Kind::Const(_) | Kind::Param(_)),
            _ => false,
        };
        if matches!(symbol, "=" | "<>") || a.len() != b.len() || a.iter().chain(b).all(plain) {
            return self.compare_cells(symbol, a, b, at, pos).map(Some);
        }
        let mut values = Vec::new();
        let mut slots = |cells: &[Bound]| cells.iter().map(|b| {
            if matches!(b.kind, Kind::Const(_)) { return b.clone(); }
            values.push(b.clone());
            Bound { kind: Kind::Column(values.len().saturating_sub(1)), ty: b.ty, typmod: b.typmod, pos: b.pos }
        }).collect::<Vec<_>>();
        let (l, r) = (slots(a), slots(b));
        let test = Box::new(self.compare_cells(symbol, &l, &r, at, pos)?);
        Ok(Some(boolean(Kind::Rows { left: values, test, keys: Vec::new(), all: None, plan: None }, pos)))
    }

    /// `(l...) symbol (r...)`.
    pub(super) fn compare_cells(&mut self, symbol: &str, l: &[Bound], r: &[Bound], at: usize, pos: usize) -> Res<Bound> {
        let last = self.each_cell(symbol, l, r, at, pos)?;
        if matches!(symbol, "=" | "<>") { return Ok(chain(last, symbol == "=", pos)); }
        // The first pair that differs decides. A NULL in it, or before it,
        // makes `equal` NULL, which leads to the ordering test: NULL as well.
        let strict = self.each_cell(symbol.trim_end_matches('='), l, r, at, pos)?;
        let equal = self.each_cell("=", l, r, at, pos)?;
        let mut tests = last.into_iter().rev();
        let mut out = tests.next().ok_or_else(scalar::bad)?;
        for (test, same) in strict.into_iter().zip(equal).rev().skip(1) {
            let whens = vec![(same, out)];
            out = boolean(Kind::Case { whens, else_result: Some(Box::new(test)) }, pos);
        }
        // An index on the first column can use this part.
        if l.len() > 1 {
            let bound = if symbol.starts_with('<') { "<=" } else { ">=" };
            if let (Some(a), Some(b)) = (l.first(), r.first()) {
                let first = self.binary(&binary_op(bound), a.clone(), b.clone(), at, pos)?;
                out = boolean(Kind::And(Box::new(first), Box::new(out)), pos);
            }
        }
        Ok(out)
    }

    /// `(l...) IS DISTINCT FROM (r...)`.
    pub(super) fn distinct_cells(&mut self, l: &[Bound], r: &[Bound], negated: bool, at: usize, pos: usize) -> Res<Bound> {
        if l.len() != r.len() {
            return Err(SqlError::at(codes::SYNTAX_ERROR, "unequal number of entries in row expressions".to_string(), at));
        }
        let mut tests = Vec::new();
        for (a, b) in l.iter().zip(r) {
            let (a, b) = self.comparison_operands(a.clone(), b.clone(), "=", at)?;
            tests.push(boolean(Kind::Distinct { left: Box::new(a), right: Box::new(b), negated }, pos));
        }
        Ok(chain(tests, negated, pos))
    }

    /// `(left...) op ANY|ALL (query)`, or without a quantifier the row that
    /// the query returns.
    pub(super) fn row_query(&mut self, left: Vec<Bound>, op: &BinaryOp, all: Option<bool>, query: &sql::Select,
        at: usize, pos: usize) -> Res<Bound> {
        let symbol = op.symbol();
        if !is_comparison(symbol) {
            return Err(SqlError::at("0A000",
                format!("could not determine interpretation of row comparison operator {}", symbol), at));
        }
        let plan = self.subplan(query, at)?;
        let few = plan.targets.len() < left.len();
        if few || plan.targets.len() > left.len() {
            return Err(SqlError::at(codes::SYNTAX_ERROR,
                format!("subquery has too {} columns", if few { "few" } else { "many" }), at));
        }
        // The tests read the left values, then the query's row.
        let (mut values, mut l, mut r) = (Vec::new(), Vec::new(), Vec::new());
        for (n, (b, t)) in left.into_iter().zip(&plan.targets).enumerate() {
            let ty = if t.bound.ty == Type::Unknown { Type::Text } else { t.bound.ty };
            let b = if b.ty == Type::Unknown { self.coerce_implicit(b, ty)? } else { b };
            l.push(Bound { kind: Kind::Column(n), ty: b.ty, typmod: b.typmod, pos: b.pos });
            r.push(Bound::new(Kind::Column(n.saturating_add(plan.targets.len())), ty, at));
            values.push(b);
        }
        let test = self.compare_cells(symbol, &l, &r, at, pos)?;
        // Equality of every column can be looked up instead of tested per row.
        let mut keys = Vec::new();
        if matches!((symbol, all), ("=", Some(false)) | ("<>", Some(true))) {
            for b in self.each_cell(symbol, &l, &r, at, pos)? {
                match b.kind {
                    Kind::Cmp(CmpOp::Eq | CmpOp::NotEq, a, b) if a.ty == b.ty && !matches!(a.ty, Type::Named(_)) => keys.push((*a, *b)),
                    _ => { keys.clear(); break; }
                }
            }
        }
        Ok(boolean(Kind::Rows { left: values, test: Box::new(test), keys, all, plan: Some(plan) }, pos))
    }

    /// Column `n` of the `width` that `SET (a, b) = (SELECT ...)` assigns.
    pub(super) fn assigned_cell(&mut self, name: &str, query: &sql::Select, at: usize) -> Res<Bound> {
        let mut parts = name.split('/').map(|s| s.parse::<usize>().unwrap_or(0));
        let (n, width) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
        let plan = self.subplan(query, at)?;
        let ty = match plan.targets.get(n) {
            Some(t) if plan.targets.len() == width => if t.bound.ty == Type::Unknown { Type::Text } else { t.bound.ty },
            _ => return Err(SqlError::at(codes::SYNTAX_ERROR, "number of columns does not match number of values".to_string(), at)),
        };
        if width == 1 { return Ok(Bound::new(Kind::Scalar(plan), ty, at)); }
        let row = Bound::new(Kind::Scalar(plan), Type::Named(2249), at);
        Ok(Bound::new(Kind::Call(format!("#attr{}", n), vec![row]), ty, at))
    }

    /// One subscript of a jsonb value: an integer or a text.
    pub(super) fn json_key(&mut self, b: Bound) -> Res<Bound> {
        let (from, pos) = (b.ty, b.pos);
        let to = if from == Type::Int4 || bind::implicit_cast(from, Type::Int4) { Type::Int4 } else { Type::Text };
        if from != Type::Unknown && from != to && !bind::implicit_cast(from, to) {
            return Err(SqlError::at(codes::DATATYPE_MISMATCH, format!("subscript type {} is not supported", from.name()), pos)
                .with_hint("jsonb subscript must be coercible to either integer or text.".to_string()));
        }
        self.coerce_implicit(b, to)
    }

    /// A subscript of a jsonb value, `#get...`, or an assignment through one,
    /// `#set...`. Integers index arrays and text names keys.
    pub(super) fn json_subscript(&mut self, name: &str, args: Vec<Bound>, at: usize) -> Res<Bound> {
        let set = name.starts_with("#set");
        let mismatch = |message: String, pos: usize| SqlError::at(codes::DATATYPE_MISMATCH, message, pos);
        if name.chars().skip(4).any(|c| c != 'i') {
            let mut seen = 0usize;
            for c in name.chars().skip(4) {
                seen = seen.saturating_add(match c { 'a' => 0, 'b' => 2, _ => 1 });
                if c != 'i' { break; }
            }
            return Err(mismatch("jsonb subscript does not support slices".to_string(), args.get(seen).map_or(at, |b| b.pos)));
        }
        let last = args.len().saturating_sub(1);
        let mut out = Vec::new();
        let mut target = String::new();
        for (i, b) in args.into_iter().enumerate() {
            let (from, pos) = (b.ty, b.pos);
            if i == 0 {
                if let (Some(n), Some(scope)) = (b.kind.column_slot(), self.scope) {
                    target = scope.columns.get(n).map_or_else(String::new, |c| c.name.clone());
                }
                out.push(b);
            } else if set && i == last {
                match self.try_coerce(b, Type::Jsonb, None, Coercion::Assignment, pos)? {
                    Some(b) => out.push(b),
                    None => {
                        let mut e = mismatch(format!("subscripted assignment to \"{}\" requires type jsonb but expression is of type {}",
                            target, from.name()), pos);
                        e = e.with_hint("You will need to rewrite or cast the expression.".to_string());
                        return Err(e);
                    }
                }
            } else {
                out.push(self.json_key(b)?);
            }
        }
        Ok(Bound::new(Kind::Call(format!("#ext{}j{}", name.get(..4).unwrap_or(""), name.get(4..).unwrap_or("")), out), Type::Jsonb, at))
    }
}

/// [`Kind::Rows`].
pub(super) fn quantified(engine: &query::Execution, rows: (&[Bound], &Bound, &[(Bound, Bound)], Option<bool>),
    plan: Option<&query::Plan>, row: &[Value], aggregates: &[Value]) -> Res<Value> {
    let (left, test, keys, all) = rows;
    let mut cells = Vec::new();
    for b in left { cells.push(eval(engine, b, row, aggregates)?); }
    let Some(plan) = plan else { return eval(engine, test, &cells, &[]); };
    if let (Some(all), false) = (all, keys.is_empty()) {
        if let Some(found) = plan.row_member(engine, &cells, keys)? { return Ok(Value::Bool(found != all)); }
    }
    let found = plan.subquery(engine, row, aggregates)?;
    let mut answer = |r: &Row| {
        cells.truncate(left.len());
        cells.extend(r.iter().take(left.len()).cloned());
        eval(engine, test, &cells, &[])
    };
    let Some(all) = all else {
        if found.len() > 1 {
            return Err(SqlError::new("21000", "more than one row returned by a subquery used as an expression".to_string()));
        }
        return found.first().map_or(Ok(Value::Null), |r| answer(r));
    };
    let mut unknown = false;
    for r in found.iter() {
        engine.engine.check_cancel()?;
        match answer(r)? {
            Value::Bool(b) if b != all => return Ok(Value::Bool(b)),
            Value::Null => unknown = true,
            _ => {}
        }
    }
    Ok(if unknown { Value::Null } else { Value::Bool(all) })
}

/// Reads or assigns a jsonb subscript. The arguments are the value, the
/// subscripts, and for an assignment the new element.
pub(super) fn json_apply(set: bool, args: &[Value]) -> Res<Value> {
    let count = args.len().saturating_sub(if set { 2 } else { 1 });
    let mut path = Vec::new();
    for v in args.iter().skip(1).take(count) {
        path.push(match v {
            Value::Int4(n) => n.to_string(),
            Value::Text(s) => s.clone(),
            _ if set => return Err(SqlError::new("22004", "jsonb subscript in assignment must not be null".to_string())),
            _ => return Ok(Value::Null),
        });
    }
    let base = match args.first() { Some(Value::Jsonb(v)) => Some(v), _ => None };
    let refs: Vec<&str> = path.iter().map(String::as_str).collect();
    if !set {
        return Ok(base.and_then(|v| v.path(&refs)).map_or(Value::Null, |v| Value::Jsonb(v.clone())));
    }
    let value = match args.last() { Some(Value::Jsonb(v)) => Some(v), _ => None };
    let array = matches!(args.get(1), Some(Value::Int4(_)));
    Ok(Value::Jsonb(json::Jsonb::assign(base, &refs, array, value)?))
}
