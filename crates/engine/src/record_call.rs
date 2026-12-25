//! Calls of functions that return `record`: the column definition list that
//! the caller writes in `FROM`, and how the rows of the function match it.
use super::*;
use plpgsql::Expected;
use std::sync::Arc;

/// What the names of already bound parts of a call start with. No query can
/// hold such a name.
pub(crate) const READY: &str = "\0ready:";

pub(crate) type Definitions = Vec<(sql::Ident,sql::TypeName)>;

/// The column definition list written after a `FROM` item's alias, which only
/// an item with one function may have.
pub(crate) fn outer_definitions(r: &sql::TableRef,ord: bool) -> Result<Definitions,SqlError> {
    let Some(first) = r.columns.first().filter(|_| !r.column_types.is_empty()) else { return Ok(Vec::new()); };
    let refuse = |message: &str| SqlError::at("42601",message.to_string(),first.position);
    if ord {
        return Err(refuse("WITH ORDINALITY cannot be used with a column definition list")
            .with_hint("Put the column definition list inside ROWS FROM().".to_string()));
    }
    if r.item_columns.iter().any(|own| !own.is_empty()) {
        return Err(refuse("multiple column definition lists are not allowed for the same function"));
    }
    if !r.rows_from.is_empty() {
        return Err(refuse("ROWS FROM() with multiple functions cannot have a column definition list")
            .with_hint("Put a separate column definition list for each function inside ROWS FROM().".to_string()));
    }
    Ok(r.columns.iter().cloned().zip(r.column_types.iter().cloned()).collect())
}

/// The columns of a FROM item that have the types of `fields`.
pub(crate) fn slots(fields: &[rows::Field],alias: &str) -> Vec<join::Slot> {
    fields.iter().map(|f| join::Slot { wire: builtin_domains::column_wire(f.domain,f.ty), name: f.name.clone(),
        table: alias.to_string(), ty: f.ty,
        typmod: f.modifier.and_then(|n| i32::try_from(n).ok()).and_then(|n| n.checked_add(4)).unwrap_or(-1), origin: None,
    }).collect()
}

fn returns_record(f: &plpgsql::Routine) -> bool {
    matches!(f.outputs.as_slice(), [(_,ty)] if ty.oid() == 2249)
}

fn attributes(n: usize) -> &'static str { if n == 1 { "attribute" } else { "attributes" } }

fn row_mismatch(detail: String) -> SqlError {
    SqlError::new("42804","function return row and query-specified return row do not match".to_string()).with_detail(detail)
}

fn result_mismatch(detail: String) -> SqlError {
    SqlError::new("42P13","return type mismatch in function declared to return record".to_string()).with_detail(detail)
}

/// Where the value starts that fields and elements are taken from, one after
/// the other. Errors about any of them point there, as in PostgreSQL.
pub(crate) fn origin(e: &sql::Expr) -> usize {
    let mut e = e;
    while let ExprKind::Function { name,args,.. } = &e.kind {
        match args.first() {
            Some(from) if name.starts_with("#field") || name.starts_with("#get") => e = from,
            _ => break,
        }
    }
    e.position
}

impl Engine {
    /// The fields that a column definition list names.
    pub(crate) fn definition_fields(&self,definitions: &[(sql::Ident,sql::TypeName)]) -> Result<Vec<rows::Field>,SqlError> {
        let mut fields: Vec<rows::Field> = Vec::new();
        for (id,ty) in definitions {
            if matches!(ty.name.as_str(),"record" | "anyelement" | "anyarray" | "anynonarray" | "anyenum" | "anyrange"
                | "cstring" | "void" | "trigger") {
                return Err(SqlError::new("42P16",format!("column \"{}\" has pseudo-type {}",id.name,ty.name)));
            }
            let (ty,modifier,domain) = self.expression_type(ty)?;
            if fields.iter().any(|f| f.name == id.name) {
                return Err(SqlError::new("42701",format!("column name \"{}\" specified more than once",id.name)));
            }
            fields.push(rows::Field { name: id.name.clone(),ty,modifier,domain });
        }
        Ok(fields)
    }

    /// A call of a user function as a FROM item, with its columns.
    pub(crate) fn user_item(&self,call: Bound,definitions: &[(sql::Ident,sql::TypeName)],alias: &str,pos: usize)
        -> Result<(srf::Function,Vec<join::Slot>),SqlError> {
        // A call that shows its `oid` result as one wraps the user call.
        let f = self.called(&call).ok();
        let record_type = f.as_ref().map_or(false,|f| returns_record(f));
        let Some((first,_)) = definitions.first() else {
            if record_type {
                return Err(SqlError::at("42601",
                    "a column definition list is required for functions returning \"record\"".to_string(),pos));
            }
            let columns = self.function_columns(&call,alias)?;
            let record = self.function_record(&call);
            return Ok((srf::Function { record,..srf::Function::user(call,pos) },columns));
        };
        if !record_type {
            let composite = !self.function_record(&call).is_empty();
            let outputs = f.as_ref().map_or(false,|f| f.outputs.len() > 1);
            let message = if outputs { "a column definition list is redundant for a function with OUT parameters" }
                else if composite { "a column definition list is redundant for a function returning a named composite type" }
                else { "a column definition list is only allowed for functions returning \"record\"" };
            return Err(SqlError::at("42601",message.to_string(),first.position));
        }
        let record = self.definition_fields(definitions)?;
        let columns = slots(&record,alias);
        Ok((srf::Function { record,..srf::Function::user(call,pos) },columns))
    }

    /// What a `record` function has to give for a call whose columns are
    /// `fields`. Nothing for a call of any other function.
    pub(crate) fn expected_columns(&self,call: &Bound,fields: &[rows::Field]) -> Vec<Expected> {
        if !self.called(call).ok().map_or(false,|f| returns_record(&f)) { return Vec::new(); }
        fields.iter().map(|f| {
            let typmod = f.modifier.and_then(|n| i32::try_from(n).ok()).and_then(|n| n.checked_add(4));
            let shown = match typmod {
                _ if f.domain != 0 => self.type_name(Type::Named(f.domain)),
                Some(m) => crate::system::type_label(self,f.ty.oid(),m).unwrap_or_else(|| self.type_name(f.ty)),
                None => self.type_name(f.ty),
            };
            Expected { name: f.name.clone(),ty: f.ty,shown,modifier: f.modifier,domain: f.domain }
        }).collect()
    }

    /// The rows of a SQL function that returns `record`, from the result of
    /// its last statement. A single composite value is the row and has to
    /// match exactly; separate columns convert as in an assignment.
    pub(crate) fn record_results(&self,f: &plpgsql::Routine,last: plpgsql::Rows) -> Result<Vec<Row>,SqlError> {
        let columns = &f.columns;
        let single = matches!(last.columns.as_slice(), [(_,t)] if t.oid() == 2249 || self.has_fields(*t));
        let names: Arc<[String]> = if columns.is_empty() { last.columns.iter().map(|c| c.0.clone()).collect::<Vec<_>>() }
            else { columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>() }.into();
        if !single && !columns.is_empty() {
            if last.columns.len() != columns.len() {
                let many = if last.columns.len() > columns.len() { "many" } else { "few" };
                return Err(result_mismatch(format!("Final statement returns too {} columns.",many)));
            }
            for (i,((_,from),want)) in last.columns.iter().zip(columns).enumerate() {
                let from = *from;
                if from == want.ty || from == Type::Unknown || bind::implicit_cast(from,want.ty)
                    || bind::assignment_cast(from,want.ty) || self.implicit_user_cast(from,want.ty) { continue; }
                return Err(result_mismatch(format!("Final statement returns {} instead of {} at column {}.",
                    self.type_name(from),self.type_name(want.ty),i.saturating_add(1))));
            }
        }
        let mut out = Vec::new();
        for row in last.rows {
            if single {
                let value = match row.into_iter().next() {
                    Some(Value::Record(_,parts,_)) if !columns.is_empty() => {
                        if parts.len() != columns.len() {
                            return Err(row_mismatch(format!("Returned row contains {} {}, but query expects {}.",
                                parts.len(),attributes(parts.len()),columns.len())));
                        }
                        for (i,((ty,_),want)) in parts.iter().zip(columns).enumerate() {
                            if *ty != want.ty {
                                return Err(row_mismatch(format!("Returned type {} at ordinal position {}, but query expects {}.",
                                    self.type_name(*ty),i.saturating_add(1),want.shown)));
                            }
                        }
                        Value::Record(2249,parts,Some(names.clone()))
                    }
                    other => other.unwrap_or(Value::Null),
                };
                out.push(vec![value]);
                continue;
            }
            let mut parts = Vec::new();
            if columns.is_empty() {
                parts.extend(last.columns.iter().map(|c| c.1).zip(row));
            } else {
                for ((value,(_,from)),want) in row.into_iter().zip(&last.columns).zip(columns) {
                    let value = plpgsql::Spi::coerce(self,&value,*from,want.ty,want.modifier)?;
                    self.check_typed(want.domain,want.ty,&value)?;
                    parts.push((want.ty,value));
                }
            }
            out.push(vec![Value::Record(2249,parts,Some(names.clone()))]);
        }
        Ok(out)
    }
}

impl<'a> Binder<'a> {
    /// Whether `t.name` and `(row).name` may mean `name(row)`: a user's
    /// function, or a built-in one that reads a whole row.
    pub(crate) fn callable_as_field(&self,name: &str) -> bool {
        matches!(name,"row_to_json" | "to_json" | "to_jsonb" | "count")
            || self.engine.map_or(false,|db| db.has_user_function(name) && !db.has_aggregate(name))
    }

    /// The part of `ready` that a name made by `field_call` stands for.
    pub(crate) fn ready_part(&self,name: &str) -> Result<Bound,SqlError> {
        name.strip_prefix(READY).and_then(|n| n.parse::<usize>().ok()).and_then(|n| self.ready.get(n)).cloned()
            .ok_or_else(|| SqlError::new("XX000","unknown part of an expression".to_string()))
    }

    /// `name(row)` for a field that the row has no column of. `None` if no
    /// function takes the row.
    pub(crate) fn field_call(&mut self,row: Bound,name: &str,at: usize) -> Result<Option<Bound>,SqlError> {
        if !self.composite(row.ty) { return Ok(None); }
        let n = self.ready.len();
        self.ready.push(row);
        let part = sql::Expr { kind: ExprKind::Function { name: format!("{}{}",READY,n),args: Vec::new(),star: false,
            distinct: false,builtin: false },position: at,height: 1 };
        let call = sql::Expr { kind: ExprKind::Function { name: name.to_string(),args: vec![part],star: false,
            distinct: false,builtin: false },position: at,height: 2 };
        let result = self.bind(&call);
        self.ready.truncate(n);
        match result {
            Ok(bound) => Ok(Some(bound)),
            Err(e) if e.code == "42883" => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The column `name` of the row that a call has as its one argument, when
    /// no function takes the row: `column(row)` is `row.column`. `missing` is
    /// the call's error, whose message names a table's row type, not `record`.
    pub(crate) fn call_field(&mut self,name: &str,arg: &sql::Expr,at: usize,mut missing: SqlError) -> Result<Bound,SqlError> {
        let Some((_,row)) = self.row_argument.take().filter(|r| r.0 == at) else { return Err(missing); };
        if !name.contains('\0') && crate::call_names::label(arg).is_none() {
            if let Ok(fields) = self.fields(&row) {
                if let Some((_,found)) = fields.into_iter().find(|(field,_)| field == name) { return Ok(found); }
            }
        }
        if let Some(db) = self.engine {
            if missing.message == format!("function {}(record) does not exist",name) {
                missing.message = format!("function {}({}) does not exist",name,db.type_name(row.ty));
            }
        }
        Err(missing)
    }
}
