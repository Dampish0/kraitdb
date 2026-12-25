//! Evaluating bound expressions against a row, and computing aggregates.

use std::cmp::Ordering;

use types::{arithmetic, codes, compare, negate, Numeric, SqlError, Type, Value};

use crate::bind::{AggFunc, AggSpec, Bound, CmpOp, Func, Kind};
use crate::SERVER_VERSION;
use crate::memory;

fn overflow() -> SqlError {
    SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("value out of range: overflow"))
}

pub(crate) fn as_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

fn matches_order(op: CmpOp, o: Ordering) -> bool {
    match op {
        CmpOp::Eq => o == Ordering::Equal,
        CmpOp::NotEq => o != Ordering::Equal,
        CmpOp::Lt => o == Ordering::Less,
        CmpOp::LtEq => o != Ordering::Greater,
        CmpOp::Gt => o == Ordering::Greater,
        CmpOp::GtEq => o != Ordering::Less,
    }
}

fn three_valued(value: Option<bool>) -> Value {
    match value {
        Some(b) => Value::Bool(b),
        None => Value::Null,
    }
}

/// Evaluates `b` for one row. `aggregates` holds the finished aggregate values of the query.
pub(crate) fn eval(engine: &crate::Execution, b: &Bound, row: &[Value], aggregates: &[Value]) -> Result<Value, SqlError> {
    if engine.missing.contains(b) { return Ok(Value::Null); }
    match &b.kind {
        Kind::Extra(i) => Ok(aggregates.iter().rev().nth(*i).cloned().unwrap_or(Value::Null)),
        Kind::Grouping(args) => {
            let mut mask = 0i32;
            for a in args { mask = mask.saturating_mul(2).saturating_add(i32::from(engine.missing.contains(a))); }
            Ok(Value::Int4(mask))
        }
        Kind::TypeOf(arg) => {
            eval(engine,arg,row,aggregates)?;
            if let Kind::Call(name,_) = &arg.kind {
                if name == "#pseudo2277" { return Ok(Value::Text("anyarray".to_string())); }
                if name == "#pseudo2275" { return Ok(Value::Text("cstring".to_string())); }
            }
            let seen = arg.wire().or_else(|| crate::builtin::wire(arg).map(|w| w.0)
                .filter(|&o| crate::builtin_domains::is_wire(o) || crate::vectors::label(o).is_some()));
            if let Some(name) = seen.and_then(crate::vectors::label) { return Ok(Value::Text(name.to_string())); }
            Ok(Value::Text(match seen {
                Some(2206) => "regtype".to_string(), Some(2249) => "record".to_string(),
                Some(2287) => "record[]".to_string(),
                Some(oid) if crate::builtin_domains::of_wire(oid).is_some() => crate::builtin_domains::of_wire(oid)
                    .and_then(|(id,array)| crate::builtin_domains::full_label(id,array)).unwrap_or_default(),
                _ => engine.engine.type_name(arg.ty),
            }))
        }
        Kind::Call(name,args) if name.starts_with("#json") =>
            crate::json_eval::eval_call(engine,name,args,b.ty,row,aggregates),
        Kind::Call(name,args) => {
            let mut values = Vec::new();
            for a in args { values.push(eval(engine,a,row,aggregates)?); }
            if matches!(name.as_str(), "#identity" | "nextval" | "setval" | "currval" | "lastval" | "pg_get_serial_sequence") {
                return engine.engine.counter(name,&values,args.first().map_or(b.pos, |a| a.pos));
            }
            if matches!(name.as_str(), "txid_current"|"pg_current_xact_id"|"txid_current_if_assigned"|"pg_current_xact_id_if_assigned") {
                return engine.engine.current_xid(name);
            }
            if name == "#row" {
                let fields = args.iter().zip(values).map(|(a,v)| (if a.ty == Type::Unknown { Type::Text } else { a.ty },v)).collect();
                let row = Value::Record(2249,fields,None);
                // Rows in rows can be short here and endless when printed.
                if args.iter().any(|a| matches!(a.ty, Type::Named(_)) || a.ty.element().is_some()) { types::printable(&row)?; }
                return Ok(row);
            }
            if crate::rows::whole_parts(name).is_some() {
                return Ok(crate::rows::whole_value(name,b.ty,values,args.iter().map(|a| a.ty)));
            }
            if let Some(n) = name.strip_prefix("#attr") {
                if let Some(Value::Record(_,fields,_)) = values.first() {
                    return Ok(n.parse::<usize>().ok().and_then(|i| fields.get(i)).map_or(Value::Null,|p| p.1.clone()));
                }
                return Ok(Value::Null);
            }
            if let Some(id) = name.strip_prefix("#domain") {
                let v = values.pop().unwrap_or(Value::Null);
                engine.engine.check_domain(id.parse().map_err(|_| crate::no_transaction())?,&v)?;
                return Ok(v);
            }
            if name.starts_with("#pseudo") { return Ok(Value::Null); }
            if name == "#named" {
                let value = values.first().unwrap_or(&Value::Null);
                return if values.len() > 1 { engine.engine.named_cast(b.ty,value) } else { engine.engine.named_value(b.ty,value) };
            }
            if name.starts_with("#enum_") { return engine.engine.enum_function(name,b.ty,&values); }
            if crate::builtin::signature(name,values.len()).is_some() || name.starts_with("cast_") || name.starts_with("regout_") {
                // Database lookups fail at run time, which PostgreSQL reports
                // without a position.
                let runtime = matches!(name.as_str(), "pg_database_size" | "has_database_privilege" | "set_config" | "current_setting")
                    || name.strip_prefix("cast_").map_or(false,|n| crate::builtin_domains::lookup(n).is_some())
                    || name.starts_with("pg_event_trigger_") || name.starts_with("brin_")
                    || matches!(name.as_str(), "to_regtype" | "to_regtypemod" | "cast_int2vector" | "cast_oidvector");
                return crate::builtin::apply(engine.engine,name,&values).map_err(|e| if runtime { e } else { e.or_at(b.pos) }).and_then(types::sized);
            }
            crate::scalar::apply(engine.engine,name,&values,b.ty).and_then(types::sized)
        }
        Kind::User(..) => engine.engine.scalar_function(engine, b, row, aggregates),
        Kind::Quantify { left, array, test, all } => {
            let left = eval(engine, left, row, aggregates)?;
            let Value::Array(_, items) = eval(engine, array, row, aggregates)? else { return Ok(Value::Null); };
            let mut unknown = false;
            for item in items.unnest() {
                engine.engine.check_cancel()?;
                match eval(engine, test, &[left.clone(), item.clone().unwrap_or(Value::Null)], &[])? {
                    Value::Bool(found) if found != *all => return Ok(Value::Bool(found)),
                    Value::Null => unknown = true,
                    _ => {}
                }
            }
            Ok(if unknown { Value::Null } else { Value::Bool(*all) })
        }
        Kind::Param(n) => engine.engine.parameter_value(*n, b.pos),
        Kind::Stable(_,v) | Kind::Const(v) => Ok(v.clone()),
        Kind::NumericLiteral(text) => Numeric::parse(text).map(Value::Number),
        Kind::WireColumn(i,_) | Kind::Column(i) => Ok(row.get(*i).cloned().unwrap_or(Value::Null)),
        Kind::OuterAgg(i) => engine.outer.get(*i).cloned().ok_or_else(crate::no_transaction),
        Kind::Agg(i) => Ok(aggregates.get(*i).cloned().unwrap_or(Value::Null)),
        Kind::Cast { operand, truncate } => {
            let v = eval(engine, operand, row, aggregates)?;
            if b.ty.is_text() && matches!(v, Value::Record(..) | Value::Array(..)) { types::printable(&v)?; }
            let v = if operand.wire().is_some() && b.ty.is_text() {
                engine.engine.settings.format(&v).map(Value::Text).unwrap_or(Value::Null)
            } else { types::cast_in(&v, operand.ty, b.ty, engine.engine.clock()?)? };
            Ok(match (v, truncate) {
                (Value::Array(t,a),Some(n)) => crate::arrays::typmod(t,&a,*n,true)?,
                (Value::Number(x), Some(n)) => {
                    let (p,s) = crate::bind::precision(*n);
                    Value::Number(x.coerce(p,s)?)
                }
                (Value::Bpchar(s), Some(n)) => types::bpchar(&s, *n, true)?,
                (Value::Text(s), Some(n)) => Value::Text(s.chars().take(*n).collect()),
                (Value::Bit(s), Some(n)) => Value::Bit(types::fit_bits(&s, *n, false, true)?),
                (Value::Varbit(s), Some(n)) => Value::Varbit(types::fit_bits(&s, *n, true, true)?),
                (Value::Timetz(t,z), Some(n)) => Value::Timetz(types::temporal_modify(&t, i32::try_from(*n).unwrap_or(-1))?,z),
                (Value::Temporal(t), Some(n)) => Value::Temporal(types::temporal_modify(&t, i32::try_from(*n).unwrap_or(-1))?),
                (v, _) => v,
            })
        }
        Kind::Arith(op, l, r) => {
            let lv = eval(engine, l, row, aggregates)?;
            let rv = eval(engine, r, row, aggregates)?;
            arithmetic(*op, &lv, &rv)
        }
        Kind::Pow(l, r) => {
            let lv = eval(engine, l, row, aggregates)?;
            let rv = eval(engine, r, row, aggregates)?;
            match (lv, rv) {
                (Value::Float8(x), Value::Float8(y)) => power(x, y),
                _ => Ok(Value::Null),
            }
        }
        Kind::Neg(operand) => negate(&eval(engine, operand, row, aggregates)?),
        Kind::Cmp(op, l, r) => {
            let lv = eval(engine, l, row, aggregates)?;
            let rv = eval(engine, r, row, aggregates)?;
            Ok(three_valued(compare(&lv, &rv)?.map(|o| matches_order(*op, o))))
        }
        Kind::ArrayQuery(plan) => {
            let values: Vec<_> = plan.subquery(engine,row,aggregates)?.iter()
                .map(|r| r.first().cloned().unwrap_or(Value::Null)).collect();
            let nested = plan.targets.first().map_or(false,|t| t.bound.ty.element().is_some());
            crate::arrays::construct(b.ty,&values,nested)
        }
        Kind::Scalar(plan) => {
            let result = plan.subquery(engine,row,aggregates)?;
            if result.len() > 1 {
                return Err(SqlError::new("21000", String::from("more than one row returned by a subquery used as an expression")));
            }
            if plan.targets.len() > 1 {
                return Ok(result.first().map_or(Value::Null,|r| Value::Record(2249,plan.targets.iter().map(|t| match t.bound.ty {
                    Type::Unknown => Type::Text,
                    ty => ty,
                }).zip(r.iter().cloned()).collect(),None)));
            }
            Ok(result.first().and_then(|r| r.first()).cloned().unwrap_or(Value::Null))
        }
        Kind::Rows { left, test, keys, all, plan } =>
            crate::row_compare::quantified(engine, (left, test, keys, *all), plan.as_deref(), row, aggregates),
        Kind::Exists(plan) => Ok(Value::Bool(!plan.subquery(engine,row,aggregates)?.is_empty())),
        Kind::Quantified { left, op, ty, all, plan } => {
            let lhs = eval(engine, left, row, aggregates)?;
            let from = plan.targets.first().map_or(*ty, |t| t.bound.ty);
            let equality = matches!((op, all), (CmpOp::Eq, false) | (CmpOp::NotEq, true));
            if equality && left.ty == *ty && !matches!(ty, Type::Named(_)) {
                if let Some(members) = plan.members(engine, from, *ty)? {
                    return Ok(match members.contains(&lhs) {
                        Some(true) => Value::Bool(!*all),
                        Some(false) => Value::Bool(*all),
                        None => Value::Null,
                    });
                }
            }
            let mut answer = Value::Bool(*all);
            for r in plan.subquery(engine,row,aggregates)?.iter() {
                let rhs = types::cast_in(r.first().unwrap_or(&Value::Null), from, *ty, engine.engine.clock()?)?;
                match compare(&lhs, &rhs)? {
                    None => answer = Value::Null,
                    Some(o) if matches_order(*op, o) != *all => return Ok(Value::Bool(!*all)),
                    _ => {}
                }
            }
            Ok(answer)
        }
        Kind::Distinct { left, right, negated } => {
            let lv = eval(engine, left, row, aggregates)?;
            let rv = eval(engine, right, row, aggregates)?;
            let distinct = match (lv.is_null(), rv.is_null()) {
                (true, true) => false,
                (true, false) | (false, true) => true,
                (false, false) => compare(&lv, &rv)? != Some(Ordering::Equal),
            };
            Ok(Value::Bool(distinct != *negated))
        }
        Kind::Concat(l, r) => {
            let lv = eval(engine, l, row, aggregates)?;
            let rv = eval(engine, r, row, aggregates)?;
            match (lv, rv) {
                (Value::Text(mut a), Value::Text(c)) => {
                    types::within(a.len().saturating_add(c.len()))?;
                    a.push_str(&c);
                    Ok(Value::Text(a))
                }
                _ => Ok(Value::Null),
            }
        }
        Kind::Not(operand) => {
            let v = eval(engine, operand, row, aggregates)?;
            Ok(three_valued(as_bool(&v).map(|x| !x)))
        }
        Kind::And(l, r) => {
            let lv = as_bool(&eval(engine, l, row, aggregates)?);
            if lv == Some(false) {
                return Ok(Value::Bool(false));
            }
            let rv = as_bool(&eval(engine, r, row, aggregates)?);
            Ok(match (lv, rv) {
                (_, Some(false)) => Value::Bool(false),
                (Some(true), Some(true)) => Value::Bool(true),
                _ => Value::Null,
            })
        }
        Kind::Or(l, r) => {
            let lv = as_bool(&eval(engine, l, row, aggregates)?);
            if lv == Some(true) {
                return Ok(Value::Bool(true));
            }
            let rv = as_bool(&eval(engine, r, row, aggregates)?);
            Ok(match (lv, rv) {
                (_, Some(true)) => Value::Bool(true),
                (Some(false), Some(false)) => Value::Bool(false),
                _ => Value::Null,
            })
        }
        Kind::IsNull { operand, negated } => {
            let v = eval(engine, operand, row, aggregates)?;
            if let Value::Record(_,fields,_) = &v {
                return Ok(Value::Bool(fields.iter().all(|(_,f)| f.is_null() != *negated)));
            }
            Ok(Value::Bool(v.is_null() != *negated))
        }
        Kind::IsBool { operand, value, negated } => {
            let v = as_bool(&eval(engine, operand, row, aggregates)?);
            Ok(Value::Bool((v == *value) != *negated))
        }
        Kind::InList { tests, negated, known } =>
            Ok(crate::in_list::evaluate(engine, tests, *known, row, aggregates)?.map_or(Value::Null, |found| Value::Bool(found != *negated))),
        Kind::Like { operand, pattern, escape, negated, case_insensitive } => {
            let v = eval(engine, operand, row, aggregates)?;
            let p = eval(engine, pattern, row, aggregates)?;
            let e = match escape {
                Some(e) => Some(eval(engine, e, row, aggregates)?),
                None => None,
            };
            let (text, pattern) = match (v, p) {
                (Value::Text(t) | Value::Bpchar(t), Value::Text(p)) => (t, p),
                _ => return Ok(Value::Null),
            };
            let escape = match &e {
                Some(Value::Text(s)) => Some(s.as_str()),
                None => None,
                _ => return Ok(Value::Null),
            };
            let matched = regex::like(&text,&pattern,escape,*case_insensitive,|| engine.engine.check_cancel().is_err())?;
            Ok(Value::Bool(matched != *negated))
        }
        Kind::Case { whens, else_result } => {
            for (condition, result) in whens {
                if as_bool(&eval(engine, condition, row, aggregates)?) == Some(true) {
                    return eval(engine, result, row, aggregates);
                }
            }
            match else_result {
                Some(e) => eval(engine, e, row, aggregates),
                None => Ok(Value::Null),
            }
        }
        Kind::Coalesce(args) => {
            for arg in args {
                let v = eval(engine, arg, row, aggregates)?;
                if !v.is_null() {
                    return Ok(v);
                }
            }
            Ok(Value::Null)
        }
        Kind::Extreme { args, greatest } => {
            let mut best = Value::Null;
            for arg in args {
                let v = eval(engine, arg, row, aggregates)?;
                if v.is_null() {
                    continue;
                }
                let better = match compare(&v, &best)? {
                    None => true,
                    Some(o) => (o == Ordering::Greater) == *greatest && o != Ordering::Equal,
                };
                if better {
                    best = v;
                }
            }
            Ok(best)
        }
        Kind::Once { values, test } => crate::held::evaluate(engine, values, test, row, aggregates),
        Kind::Held(i, _) => crate::held::value(engine, *i),
        Kind::NullIf { value, other } => {
            // PostgreSQL leaves out the other argument of a constant NULL.
            if matches!(value.kind, Kind::Const(Value::Null)) { return Ok(Value::Null); }
            let v = eval(engine, value, row, aggregates)?;
            let same = compare(&v, &eval(engine, other, row, aggregates)?)?.map_or(false, |o| matches_order(CmpOp::Eq, o));
            Ok(if same { Value::Null } else { v })
        }
        Kind::Func(func, args) => {
            let mut values = Vec::new();
            for arg in args {
                values.push(eval(engine, arg, row, aggregates)?);
            }
            if let Func::Replication(name) = func {
                return operation(engine.engine, name, &values);
            }
            function(*func, values, &engine.engine.settings).and_then(types::sized)
        }
    }
}

/// Keep signal checks and replication administration off the recursive
/// expression evaluation stack.
fn operation(db: &crate::Engine, name: &str, values: &[Value]) -> Result<Value, SqlError> {
    let node = db.replication.as_ref().ok_or_else(crate::no_transaction)?;
    if matches!(name, "pg_cancel_backend" | "pg_terminate_backend") {
        let Some(Value::Int4(pid)) = values.first() else { return Ok(Value::Null); };
        let timeout = match values.get(1) {
            None => 0,
            Some(Value::Int8(t)) if *t >= 0 => *t as u64,
            Some(Value::Null) => return Ok(Value::Null),
            _ => return Err(SqlError::new("22003", "\"timeout\" must not be negative".to_string())),
        };
        let allowed = |oid, admin| db.superuser() || (!admin && !db.sec().admin(oid)
            && (db.sec().has(db.uid(), oid, "usage") || db.sec().has(db.uid(), 4200, "usage")));
        let wait = if *pid as u32 == db.settings.pid { 0 } else { timeout };
        return Ok(Value::Bool(node.sessions.signal(*pid as u32, name == "pg_terminate_backend", wait, &allowed)?));
    }
    if name == "pg_reload_conf" {
        if !db.superuser() { return Err(SqlError::new("42501", "permission denied for function pg_reload_conf".to_string())); }
        return Ok(Value::Bool(node.sessions.reload()));
    }
    if matches!(name, "pg_switch_wal" | "pg_create_restore_point" | "pg_promote" | "pg_create_physical_replication_slot" | "pg_drop_replication_slot")
        && db.tx()?.read_view() {
        db.tx()?.deny();
        return Err(crate::no_transaction());
    }
    node.function(db.store()?, db.superuser(), name, values)
}

pub(crate) fn power(x: f64, y: f64) -> Result<Value, SqlError> {
    if x == 0.0 && y < 0.0 {
        return Err(SqlError::new(
            codes::INVALID_ARGUMENT_FOR_POWER_FUNCTION,
            String::from("zero raised to a negative power is undefined"),
        ));
    }
    if x < 0.0 && y.is_finite() && y.floor() != y {
        return Err(SqlError::new(
            codes::INVALID_ARGUMENT_FOR_POWER_FUNCTION,
            String::from("a negative number raised to a non-integer power yields a complex result"),
        ));
    }
    let result = x.powf(y);
    if result.is_infinite() && x.is_finite() && y.is_finite() {
        return Err(overflow());
    }
    if result == 0.0 && x != 0.0 && x.is_finite() && y.is_finite() {
        return Err(SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("value out of range: underflow")));
    }
    Ok(Value::Float8(result))
}

fn function(func: Func, mut values: Vec<Value>, settings: &crate::Settings) -> Result<Value, SqlError> {
    if let Func::Builtin(f) = func { return crate::functions::apply(f, &values, settings); }
    if func == Func::Version {
        return Ok(Value::Text(format!(
            "PostgreSQL {} on x86_64-pc-linux-gnu, compiled by rattle, 64-bit",
            SERVER_VERSION
        )));
    }
    let v = match values.pop() {
        Some(v) => v,
        None => return Ok(Value::Null),
    };
    match (func, v) {
        (_, Value::Null) => Ok(Value::Null),
        (Func::Lower, Value::Text(s)) => Ok(Value::Text(s.to_ascii_lowercase())),
        (Func::Upper, Value::Text(s)) => Ok(Value::Text(s.to_ascii_uppercase())),
        (Func::Length, Value::Text(s)) => {
            let n = s.chars().count();
            Ok(Value::Int4(i32::try_from(n).unwrap_or(i32::MAX)))
        }
        (Func::Abs, Value::Int4(n)) => n
            .checked_abs()
            .map(Value::Int4)
            .ok_or_else(|| SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("integer out of range"))),
        (Func::Abs, Value::Int8(n)) => n
            .checked_abs()
            .map(Value::Int8)
            .ok_or_else(|| SqlError::new(codes::NUMERIC_VALUE_OUT_OF_RANGE, String::from("bigint out of range"))),
        (Func::Abs, Value::Int2(x)) => builtins::numbers::int2("abs",x,0).map(Value::Int2),
        (Func::Abs, Value::Float4(x)) => Ok(Value::Float4(x.abs())),
        (Func::Abs, Value::Float8(f)) => Ok(Value::Float8(f.abs())),
        (Func::Abs, Value::Number(d)) => Ok(Value::Number(d.abs())),
        _ => Ok(Value::Null),
    }
}

/// The running state of one aggregate.
pub(crate) struct AggState {
    value: Accumulator,
    count: i64,
    seen: std::collections::BTreeSet<Vec<u8>>,
    ordered: Vec<crate::stats::Item>,
}

impl AggState {
    pub fn new(spec: &AggSpec) -> AggState {
        AggState { value: Accumulator::new(spec), count: 0, ordered: Vec::new(), seen: std::collections::BTreeSet::new() }
    }

    pub fn step(&mut self, engine: &crate::Execution, spec: &AggSpec, row: &[Value], finished: &[Value]) -> Result<(), SqlError> {
        if let Some(f) = &spec.filter {
            if !crate::is_true(&eval(engine,f,row,finished)?) { return Ok(()); }
        }
        let value = match &spec.arg {
            Some(arg) => eval(engine, arg, row, finished)?,
            None => Value::Null,
        };
        if spec.arg.is_some() && value.is_null() && !matches!(spec.func,AggFunc::Collect | AggFunc::User | AggFunc::JsonArray(..) | AggFunc::JsonObject(..) | AggFunc::Ordered("rank"|"dense_rank"|"percent_rank"|"cume_dist")) {
            return Ok(());
        }
        let sep = match &spec.separator {
            Some(arg) => eval(engine, arg, row, finished)?,
            None => Value::Null,
        };
        if spec.distinct {
            let mut key = Vec::new();
            crate::catalog::encode_key_part(&value, &mut key);
            crate::catalog::encode_key_part(&sep, &mut key);
            let bytes = key.len().saturating_add(crate::query::KEY);
            if !self.seen.insert(key) { return Ok(()); }
            engine.hold(bytes)?;
        }
        if !spec.order.is_empty() {
            let mut keys = Vec::new();
            for k in &spec.order {
                keys.push(if spec.arg.as_ref() == Some(&k.bound) { value.clone() } else { eval(engine,&k.bound,row,finished)? });
            }
            engine.hold(memory::row_bytes(&keys).saturating_add(std::mem::size_of::<crate::stats::Item>())
                .saturating_add(memory::value_bytes(&value,0)).saturating_add(memory::value_bytes(&sep,0)))?;
            self.ordered.push((keys,value,sep));
            return Ok(());
        }
        // The other states have a size that the input doesn't change.
        if let Accumulator::Collect(..) | Accumulator::Array(..) | Accumulator::Object(..) | Accumulator::Strings(_)
            | Accumulator::Bytes(_) | Accumulator::Ranges(..) | Accumulator::Xml(_) = &self.value {
            let item = if matches!(self.value,Accumulator::Strings(_) | Accumulator::Bytes(_)) { 0 }
                else { std::mem::size_of::<Value>() };
            engine.hold(item.saturating_add(memory::value_bytes(&value,0)).saturating_add(memory::value_bytes(&sep,0)))?;
        }
        self.add(engine,spec,value,sep)
    }

    fn add(&mut self, engine: &crate::Execution, spec: &AggSpec, value: Value, sep: Value) -> Result<(),SqlError> {
        let zone = engine.engine.settings.zone;
        match &mut self.value {
            Accumulator::User(state) => {
                let (Some(state),Some(call)) = (state.as_mut(),spec.user.as_ref()) else { return Err(crate::scalar::bad()); };
                return state.step(engine,call,value);
            }
            Accumulator::Collect(_,a,nested) => {
                if *nested {
                    return a.push_array(match &value { Value::Array(_,v) => Some(v.as_ref()), _ => None });
                }
                return a.push(types::arrays::item(value));
            }
            Accumulator::Array(a,_,strict) => {
                if let Some(seen) = strict {
                    *seen = true;
                    if value.is_null() { return Ok(()); }
                }
                let datum = engine.engine.datum(&value)?;
                return a.add(datum.input(&value),crate::rows::composite_value(&value));
            }
            Accumulator::Object(a,b,strict,seen) => {
                let k = engine.engine.datum(&value)?;
                let v = engine.engine.datum(&sep)?;
                let key = k.input(&value);
                let item = v.input(&sep);
                if let Some(seen) = seen.as_mut().filter(|_| !matches!(key,json::Input::Null)) {
                    let written = json::Json::build_object(&[key,json::Input::Null])?.as_str().to_string();
                    let quoted = written.strip_prefix('{').and_then(|s| s.strip_suffix(" : null}")).unwrap_or("").to_string();
                    if !seen.insert(quoted.clone()) {
                        let message = if *b { "duplicate JSON object key value".to_string() }
                            else { format!("duplicate JSON object key value: {}",quoted) };
                        return Err(SqlError::new("22030",message));
                    }
                }
                if *strict && sep.is_null() && !matches!(key,json::Input::Null) { return Ok(()); }
                return Ok(if *b { a.add_jsonb(key,item)? } else { a.add(key,item)? });
            }
            _ => {}
        }
        if spec.func == AggFunc::Avg && matches!(spec.ty, Type::Float8 | Type::Interval) {
            self.count = self.count.checked_add(1).ok_or_else(overflow)?;
        }
        self.value.add(spec.func, value, sep)
    }

    /// Combine disjoint blocks left to right. Only bounded-size states
    /// participate. A collection must still write every output element.
    pub fn merge(&mut self, spec: &AggSpec, rhs: &AggState) -> Result<(),SqlError> {
        use Accumulator::*;
        self.count = self.count.checked_add(rhs.count).ok_or_else(overflow)?;
        match (&mut self.value,&rhs.value) {
            (Count(a),Count(b)) => *a = a.checked_add(*b).ok_or_else(overflow)?,
            (Numbers(a),Numbers(b)) => a.merge(b)?,
            (FloatStats(_,a),FloatStats(_,b)) => a.merge(b)?,
            (_,SumInt(Some(v))) => self.value.add(spec.func,Value::Int8(*v),Value::Null)?,
            (_,SumFloat(Some(v))) => self.value.add(spec.func,Value::Float8(*v),Value::Null)?,
            (_,Extreme(v) | Fold(_,v)) => self.value.add(spec.func,v.clone(),Value::Null)?,
            (_,SumInt(None) | SumFloat(None)) => {}
            _ => return Err(crate::scalar::bad()),
        }
        Ok(())
    }

    /// Read a running prefix without consuming its transition state.
    pub fn current(&self) -> Result<Option<Value>,SqlError> {
        use Accumulator::*;
        Ok(Some(match &self.value {
            Count(n) => Value::Int8(*n),
            SumInt(n) => n.map(Value::Int8).unwrap_or(Value::Null),
            SumFloat(n) => n.map(|v| Value::Float8(if self.count == 0 { v } else { v / self.count as f64 })).unwrap_or(Value::Null),
            Extreme(v) => v.clone(),
            Fold(_,v) => divided(v.clone(),self.count)?,
            Numbers(a) => a.finish()?.map(Value::Number).unwrap_or(Value::Null),
            FloatStats(op,a) => a.finish(op),
            _ => return Ok(None),
        }))
    }

    /// A running prefix, a user aggregate's included.
    pub fn peek(&self, engine: &crate::Execution, spec: &AggSpec) -> Result<Option<Value>,SqlError> {
        match (&self.value,&spec.user) {
            (Accumulator::User(Some(state)),Some(call)) => state.result(engine,call).map(Some),
            _ => self.current(),
        }
    }

    pub fn finish(mut self, engine: &crate::Execution, spec: &AggSpec, row: &[Value]) -> Result<Value, SqlError> {
        if !spec.order.is_empty() {
            let mut items = std::mem::take(&mut self.ordered);
            items.sort_by(|a,b| crate::compare_keys(&a.0,&b.0,&spec.order));
            if let AggFunc::Ordered(op) = spec.func {
                let v = match &spec.direct { Some(b) => eval(engine,b,row,&[])?, None => Value::Null };
                return crate::stats::ordered(op,&items,v,&spec.order);
            }
            for (_,v,sep) in items { self.add(engine,spec,v,sep)?; }
        }
        if let (Accumulator::User(Some(state)),Some(call)) = (&self.value,&spec.user) {
            return state.result(engine,call);
        }
        let value = self.value.finish()?;
        divided(value,self.count)
    }
}

/// The running sum as `avg(float8)` or `avg(interval)` reports it; other
/// aggregates count no rows.
fn divided(value: Value, count: i64) -> Result<Value,SqlError> {
    Ok(match value {
        Value::Float8(x) if count != 0 => Value::Float8(x / count as f64),
        Value::Temporal(x) if count != 0 => Value::Temporal(x.div(count as f64)?),
        v => v,
    })
}

enum Accumulator {
    Collect(Type,array::ArrayAgg<Value>,bool),
    Ranges(Type,&'static str,Vec<Value>),
    Fold(&'static str,Value),
    Bytes(Option<Vec<u8>>),
    Strings(Option<String>),
    /// The values of `xmlagg`, joined at the end.
    Xml(Vec<String>),
    Count(i64),
    SumInt(Option<i64>),
    Numbers(numeric::Accumulator),
    FloatStats(&'static str,crate::stats::Moments),
    /// The state, jsonb, strict; an empty strict group over rows is `[]`.
    Array(json::ArrayAgg,bool,Option<bool>),
    /// The state, jsonb, strict, and the keys seen where they must differ.
    Object(json::ObjectAgg,bool,bool,Option<std::collections::BTreeSet<String>>),
    SumFloat(Option<f64>),
    Extreme(Value),
    User(Option<crate::aggregate_call::State>),
}

impl Accumulator {
    pub fn new(spec: &AggSpec) -> Accumulator {
        match spec.func {
            AggFunc::User => Accumulator::User(spec.user.as_ref().map(|c| crate::aggregate_call::State::new(c))),
            AggFunc::Collect => Accumulator::Collect(spec.ty,array::ArrayAgg::new(),
                spec.arg.as_ref().map_or(false,|a| a.ty.element().is_some())),
            AggFunc::Ranges(name) => Accumulator::Ranges(spec.ty,name,Vec::new()),
            AggFunc::Bits(op) => Accumulator::Fold(op,Value::Null),
            AggFunc::CountStar | AggFunc::Count => Accumulator::Count(0),
            AggFunc::Ordered(_) => Accumulator::Extreme(Value::Null),
            AggFunc::FloatStats(op) => Accumulator::FloatStats(op,crate::stats::Moments::default()),
            AggFunc::Stats(op) => Accumulator::Numbers(numeric::Accumulator::new(op)),
            AggFunc::JsonArray(b,strict) => Accumulator::Array(json::ArrayAgg::default(),b,strict.then_some(false)),
            AggFunc::JsonObject(b,strict,unique) => Accumulator::Object(json::ObjectAgg::default(),b,strict,
                unique.then(Default::default)),
            AggFunc::Sum | AggFunc::Avg => match spec.ty {
                Type::Int8 => Accumulator::SumInt(None),
                Type::Float4 | Type::Money | Type::Interval => Accumulator::Fold("+",Value::Null),
                Type::Float8 => Accumulator::SumFloat(None),
                _ => Accumulator::Numbers(numeric::Accumulator::new(
                    if spec.func == AggFunc::Avg { numeric::Aggregate::Avg } else { numeric::Aggregate::Sum })),
            },
            AggFunc::StringAgg if spec.ty == Type::Bytea => Accumulator::Bytes(None),
            AggFunc::StringAgg => Accumulator::Strings(None),
            AggFunc::XmlAgg => Accumulator::Xml(Vec::new()),
            AggFunc::Min | AggFunc::Max | AggFunc::BoolAnd | AggFunc::BoolOr | AggFunc::Any => Accumulator::Extreme(Value::Null),
        }
    }

    /// Adds one row's value of the aggregate's argument (`Null` for `count(*)`).
    pub fn add(&mut self, func: AggFunc, value: Value, sep: Value) -> Result<(), SqlError> {
        if func == AggFunc::CountStar {
            if let Accumulator::Count(n) = self {
                *n = n.saturating_add(1);
            }
            return Ok(());
        }
        if value.is_null() {
            return Ok(());
        }
        match self {
            Accumulator::Count(n) => *n = n.saturating_add(1),
            Accumulator::SumInt(sum) => {
                let x = match value {
                    Value::Int2(x) => x as i64,
                    Value::Int4(x) => x as i64,
                    Value::Int8(x) => x,
                    _ => return Ok(()),
                };
                let next = match sum {
                    None => Some(x),
                    Some(s) => match s.checked_add(x) {
                        Some(n) => Some(n),
                        None => {
                            return Err(SqlError::new(
                                codes::NUMERIC_VALUE_OUT_OF_RANGE,
                                String::from("bigint out of range"),
                            ))
                        }
                    },
                };
                *sum = next;
            }
            Accumulator::FloatStats(op,a) => a.add(op,value,sep)?,
            Accumulator::Numbers(a) => match value {
                Value::Int2(x) => a.add_i64(x as i64)?,
                Value::Int4(x) => a.add_i64(x as i64)?,
                Value::Int8(x) => a.add_i64(x)?,
                Value::Number(x) => a.add(&x)?,
                _ => {}
            }
            Accumulator::Array(..) | Accumulator::Object(..) => {}
            Accumulator::SumFloat(sum) => {
                let x = match value {
                    Value::Float4(x) => x as f64,
                    Value::Float8(x) => x,
                    _ => return Ok(()),
                };
                let next = match sum {
                    None => x,
                    Some(s) => {
                        let r = *s + x;
                        if r.is_infinite() && s.is_finite() && x.is_finite() {
                            return Err(overflow());
                        }
                        r
                    }
                };
                *sum = Some(next);
            }
            Accumulator::Collect(..) => {}
            Accumulator::Ranges(_,_,items) => items.push(value),
            Accumulator::Fold(op,v) => {
                *v = if v.is_null() { value } else if let (Value::Temporal(a),Value::Temporal(b),"+") = (&*v,&value,*op) {
                    Value::Temporal(a.clone().add(b.clone(),datetime::Zone::UTC)?)
                } else if *op == "+" {
                    arithmetic(types::ArithmeticOp::Add,v,&value)?
                } else { crate::extras::bits(op,v,&value)? };
            }
            Accumulator::Bytes(buf) => {
                if let Value::Bytea(bytes) = value {
                    if let Some(out) = buf {
                        let delim = if let Value::Bytea(delim) = sep { delim } else { Vec::new() };
                        types::within(out.len().saturating_add(delim.len()).saturating_add(bytes.len()))?;
                        out.extend_from_slice(&delim);
                        out.extend_from_slice(&bytes);
                    } else { *buf = Some(bytes); }
                }
            }
            Accumulator::Xml(values) => if let Value::Xml(s) = value { values.push(s); }
            Accumulator::Strings(buf) => {
                if let Value::Text(s) = value {
                    match buf {
                        None => *buf = Some(s),
                        Some(out) => {
                            if let Value::Text(delim) = sep {
                                types::within(out.len().saturating_add(delim.len()))?;
                                out.push_str(&delim);
                            }
                            types::within(out.len().saturating_add(s.len()))?;
                            out.push_str(&s);
                        }
                    }
                }
            }
            // `AggState` runs these, with the engine.
            Accumulator::User(_) => return Err(crate::scalar::bad()),
            Accumulator::Extreme(best) if func == AggFunc::Any => {
                if best.is_null() { *best = value; }
            }
            Accumulator::Extreme(best) => {
                let greatest = func == AggFunc::Max || func == AggFunc::BoolOr;
                let better = match compare(&value, best)? {
                    None => true,
                    Some(o) => o != Ordering::Equal && (o == Ordering::Greater) == greatest,
                };
                if better {
                    *best = value;
                }
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Result<Value,SqlError> {
        Ok(match self {
            Accumulator::Collect(ty,a,_) => match a.finish() {
                Some(x) => Value::Array(ty.element().ok_or_else(crate::scalar::bad)?,Box::new(x)),
                None => Value::Null,
            },
            Accumulator::Bytes(b) => b.map(Value::Bytea).unwrap_or(Value::Null),
            Accumulator::Ranges(t,op,items) => types::spans::call(t,op,&items)?,
            Accumulator::Fold(_,v) => v,
            Accumulator::Count(n) => Value::Int8(n),
            Accumulator::SumInt(s) => s.map(Value::Int8).unwrap_or(Value::Null),
            Accumulator::FloatStats(op,a) => a.finish(op),
            Accumulator::Numbers(s) => s.finish()?.map(Value::Number).unwrap_or(Value::Null),
            Accumulator::Array(a,true,seen) => match a.finish_jsonb()? {
                Some(j) => Value::Jsonb(j),
                None if seen == Some(true) => Value::Jsonb(json::Jsonb::parse("[]")?),
                None => Value::Null,
            },
            Accumulator::Array(a,false,seen) => match a.finish()? {
                Some(j) => Value::Json(j),
                None if seen == Some(true) => Value::Json(json::Json::parse("[]")?),
                None => Value::Null,
            },
            Accumulator::Object(a,true,..) => a.finish_jsonb()?.map(Value::Jsonb).unwrap_or(Value::Null),
            Accumulator::Object(a,false,..) => a.finish()?.map(Value::Json).unwrap_or(Value::Null),
            Accumulator::SumFloat(s) => s.map(Value::Float8).unwrap_or(Value::Null),
            Accumulator::Strings(s) => s.map(Value::Text).unwrap_or(Value::Null),
            Accumulator::Xml(values) => crate::xml_sql::aggregated(&values),
            Accumulator::Extreme(v) => v,
            Accumulator::User(_) => return Err(crate::scalar::bad()),
        })
    }
}
