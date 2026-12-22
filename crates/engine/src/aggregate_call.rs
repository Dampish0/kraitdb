//! A call of a user aggregate: the bound support functions, and how they run
//! over a group. A support function is a user routine, or a built-in one
//! that is written here as the expression it computes.
use super::*;
use aggregates::{builtin_line, SFUNC, FINAL};
use bind::Kind;
use join::{Scope, Slot};
use plpgsql::Argument;

/// The built-in support functions and the expression of each, `$1` the first
/// parameter.
fn template(name: &str) -> Option<&'static str> {
    Some(match name {
        "int2pl" | "int4pl" | "int8pl" | "float4pl" | "float8pl" | "numeric_add" | "interval_pl" => "$1 + $2",
        "int2mi" | "int4mi" | "int8mi" | "float8mi" | "numeric_sub" => "$1 - $2",
        "int4mul" | "int8mul" | "float8mul" | "numeric_mul" => "$1 * $2",
        "int2larger" | "int4larger" | "int8larger" | "float4larger" | "float8larger" | "numeric_larger"
        | "text_larger" | "date_larger" | "timestamp_larger" | "timestamptz_larger" | "interval_larger"
        | "array_larger" => "greatest($1, $2)",
        "int2smaller" | "int4smaller" | "int8smaller" | "float4smaller" | "float8smaller" | "numeric_smaller"
        | "text_smaller" | "date_smaller" | "timestamp_smaller" | "timestamptz_smaller" | "interval_smaller"
        | "array_smaller" => "least($1, $2)",
        "int8inc" | "int8inc_any" => "$1 + 1",
        "int8dec" | "int8dec_any" => "$1 - 1",
        "int2_sum" | "int4_sum" => "coalesce($1 + $2, $1, $2::bigint)",
        "int2_avg_accum" | "int4_avg_accum" => "array[($1)[1] + 1, ($1)[2] + $2]",
        "int2_avg_accum_inv" | "int4_avg_accum_inv" => "array[($1)[1] - 1, ($1)[2] - $2]",
        "int4_avg_combine" => "array[($1)[1] + ($2)[1], ($1)[2] + ($2)[2]]",
        "int8_avg" => "case when ($1)[1] = 0 then null else ($1)[2]::numeric / ($1)[1] end",
        // N, the sum and the sum of squared differences (Youngs-Cramer).
        "float4_accum" | "float8_accum" => "array[($1)[1] + 1, ($1)[2] + $2, case when ($1)[1] > 0 then \
            ($1)[3] + ($2 * (($1)[1] + 1) - (($1)[2] + $2)) * ($2 * (($1)[1] + 1) - (($1)[2] + $2)) \
            / ((($1)[1] + 1) * ($1)[1]) else 0 end]",
        "float8_combine" => "array[($1)[1] + ($2)[1], ($1)[2] + ($2)[2], case when ($1)[1] = 0 then ($2)[3] \
            when ($2)[1] = 0 then ($1)[3] else ($1)[3] + ($2)[3] + ($1)[1] * ($2)[1] \
            * (($1)[2] / ($1)[1] - ($2)[2] / ($2)[1]) * (($1)[2] / ($1)[1] - ($2)[2] / ($2)[1]) \
            / (($1)[1] + ($2)[1]) end]",
        "float8_avg" => "case when ($1)[1] = 0 then null else ($1)[2] / ($1)[1] end",
        "float8_var_pop" => "case when ($1)[1] = 0 then null else ($1)[3] / ($1)[1] end",
        "float8_var_samp" => "case when ($1)[1] <= 1 then null else ($1)[3] / (($1)[1] - 1) end",
        "float8_stddev_pop" => "case when ($1)[1] = 0 then null else sqrt(($1)[3] / ($1)[1]) end",
        "float8_stddev_samp" => "case when ($1)[1] <= 1 then null else sqrt(($1)[3] / (($1)[1] - 1)) end",
        "textcat" | "byteacat" | "jsonb_concat" => "$1 || $2",
        "array_append" => "array_append($1, $2)",
        "array_prepend" => "array_prepend($1, $2)",
        "array_cat" => "array_cat($1, $2)",
        "booland_statefunc" => "$1 and $2",
        "boolor_statefunc" => "$1 or $2",
        "int4and" | "int8and" => "$1 & $2",
        "int4or" | "int8or" => "$1 | $2",
        "int4xor" => "$1 # $2",
        _ => return None,
    })
}

pub(super) fn is_support(name: &str) -> bool { template(name).is_some() }

/// One aggregate call, bound for the argument types it has.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Call {
    pub oid: u32,
    /// Over the row of the state, then the arguments.
    transition: Bound,
    /// Over the row of the state, then a NULL for each argument it asks for.
    finish: Option<Bound>,
    initial: Option<Value>,
    strict: bool,
    final_strict: bool,
    arguments: usize,
    extra: bool,
    state: Type,
}

/// The state of one group.
pub(crate) struct State {
    value: Value,
    /// Whether a strict transition function has a state to start from.
    seeded: bool,
}

impl State {
    pub fn new(call: &Call) -> State {
        State { value: call.initial.clone().unwrap_or(Value::Null), seeded: call.initial.is_some() }
    }

    /// Take one row. `value` is the argument, or the record of several.
    pub fn step(&mut self, engine: &crate::Execution, call: &Call, value: Value) -> Result<(), SqlError> {
        let mut row = vec![std::mem::replace(&mut self.value, Value::Null)];
        match (call.arguments, value) {
            (0, _) => {}
            (1, v) => row.push(v),
            (_, Value::Record(_, fields, _)) => row.extend(fields.into_iter().map(|(_, v)| v)),
            _ => return Err(crate::scalar::bad()),
        }
        if call.strict {
            let null = row.iter().skip(1).any(Value::is_null);
            if null || self.seeded && row.first().map_or(true, Value::is_null) {
                self.value = row.into_iter().next().unwrap_or(Value::Null);
                return Ok(());
            }
            if !self.seeded {
                self.value = row.into_iter().nth(1).unwrap_or(Value::Null);
                self.seeded = true;
                return Ok(());
            }
        }
        self.value = crate::eval::eval(engine, &call.transition, &row, &[])?;
        Ok(())
    }

    /// The result so far. The state stays for more rows.
    pub fn result(&self, engine: &crate::Execution, call: &Call) -> Result<Value, SqlError> {
        let Some(finish) = &call.finish else { return Ok(self.value.clone()); };
        if call.final_strict && self.value.is_null() { return Ok(Value::Null); }
        let mut row = vec![self.value.clone()];
        if call.extra { row.extend(std::iter::repeat(Value::Null).take(call.arguments)); }
        crate::eval::eval(engine, finish, &row, &[])
    }
}

impl Engine {
    /// The support function `oid` applied to the columns of these types.
    fn support_call(&self, oid: u32, columns: &[Type], at: usize) -> Result<Bound, SqlError> {
        let column = |i: usize, ty: Type| Bound::new(Kind::Column(i), ty, at);
        if oid >= 16384 {
            let f = self.objects.functions.get(&oid).ok_or_else(functions_user::invalid)?;
            let concrete;
            let f = if polymorphic::is(f) {
                concrete = self.instance(f, columns)?;
                &concrete
            } else { f.as_ref() };
            let mut binder = Binder::query(self, None, "SELECT");
            let mut args = Vec::new();
            for ((i, &from), to) in columns.iter().enumerate().zip(f.args.iter().filter(|a| a.mode != "out")) {
                args.push(binder.coerce_implicit(column(i, from), to.ty)?);
            }
            return Ok(Bound::new(Kind::User(oid, args), functions_user::result_type(f), at));
        }
        let (name, ..) = builtin_line(oid).ok_or_else(functions_user::invalid)?;
        let mut text = template(name).ok_or_else(functions_user::invalid)?.to_string();
        let mut scope = Scope::default();
        for (i, &ty) in columns.iter().enumerate() {
            let slot = format!("#agg{}", i.saturating_add(1));
            text = text.replace(&format!("${}", i.saturating_add(1)), &format!("\"{}\"", slot));
            scope.columns.push(Slot { wire: None, name: slot, table: String::new(), ty, typmod: -1, origin: None });
            scope.visible.push(i);
        }
        let Some(Statement::Select(s)) = sql::parse(&format!("SELECT ({})", text))?.pop()
            else { return Err(functions_user::invalid()); };
        let [SelectItem::Expr { expr, .. }] = s.items.as_slice() else { return Err(functions_user::invalid()); };
        // The expression is the server's own, so it pins nothing of the
        // statement that is being bound.
        Ok(self.stored(None, || Binder::query(self, Some(&scope), "SELECT").bind(expr))?.0)
    }

    /// Bind the aggregate `oid` for arguments of these types.
    pub(super) fn aggregate_call(&self, oid: u32, types: &[Type], at: usize) -> Result<Call, SqlError> {
        let a = self.objects.aggregates.get(&oid).ok_or_else(functions_user::invalid)?;
        let f = self.objects.functions.get(&oid).ok_or_else(functions_user::invalid)?;
        let declared: &Argument = a.state()?;
        let state = if declared.declared.poly == 0 { declared.ty } else {
            let passed: Vec<(u32, Type)> = f.args.iter().zip(types).filter(|(x, _)| x.declared.poly != 0)
                .map(|(x, t)| (x.declared.poly, *t)).collect();
            polymorphic::solve(&passed, &|t| self.is_enum(t)).and_then(|s| s.concrete(declared.declared.poly))
                .ok_or_else(polymorphic::undetermined)?
        };
        let support = |slot: usize| a.support.get(slot).copied().unwrap_or(0);
        let strict = |id: u32| if id >= 16384 { self.objects.functions.get(&id).map_or(false, |f| f.strict) }
            else { builtin_line(id).map_or(false, |l| l.3) };
        let mut columns = vec![state];
        columns.extend_from_slice(types);
        let mut transition = self.support_call(support(SFUNC), &columns, at)?;
        if transition.ty != state {
            transition = Binder::query(self, None, "SELECT").coerce_implicit(transition, state)?;
        }
        let last = support(FINAL);
        let finish = if last == 0 { None } else {
            let columns = if a.def.extra { &columns } else { columns.get(..1).ok_or_else(functions_user::invalid)? };
            Some(self.support_call(last, columns, at)?)
        };
        let initial = match &a.def.initcond {
            Some(text) => Some(self.converted(&Value::Text(text.clone()), Type::Unknown, state)?),
            None => None,
        };
        Ok(Call { oid, transition, finish, initial, strict: strict(support(SFUNC)), final_strict: strict(last),
            arguments: types.len(), extra: a.def.extra, state })
    }
}
