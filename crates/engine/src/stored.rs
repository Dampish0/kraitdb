//! Bind stored expressions once per table definition. Evaluation never
//! consults a user-defined function or a second relation during tree edits.
use super::*;

pub(super) fn write_error(c:&ColumnDef,insert:bool) -> SqlError {
    let message = if insert { format!("cannot insert a non-DEFAULT value into column \"{}\"",c.name) }
        else { format!("column \"{}\" can only be updated to DEFAULT",c.name) };
    SqlError::new("428C9",message).with_detail(format!("Column \"{}\" is a generated column.",c.name))
}

pub(super) fn volatility_error(clause:&str) -> SqlError {
    let message = match clause {
        "index expression" => "functions in index expression must be marked IMMUTABLE",
        "index predicate" => "functions in index predicate must be marked IMMUTABLE",
        _ => "generation expression is not immutable",
    };
    SqlError::new("42P17",message.to_string())
}

/// Index deletion may happen in a different session from insertion.
/// Reject conversions that consult the current clock or time zone.
fn mutable(b:&Bound) -> bool {
    use Type::*;
    match &b.kind {
        Kind::Cast {operand,..} => {
            let from = operand.ty.element().unwrap_or(operand.ty);
            let to = b.ty.element().unwrap_or(b.ty);
            from != to && (matches!(from,Timestamptz) || matches!(to,Timestamptz|Timetz)
                || matches!(from,Text|Varchar|Bpchar) && to.temporal().is_some()
                || from == Unknown && to.temporal().is_some() && matches!(&operand.kind,
                    Kind::Const(Value::Text(s)) if matches!(s.to_ascii_lowercase().trim(),"now"|"today"|"yesterday"|"tomorrow")))
        }
        Kind::Func(bind::Func::Builtin(functions::Builtin::Concat | functions::Builtin::ConcatWs),_) => true,
        Kind::Call(name,args) => matches!(name.as_str(),"now"|"current_date"|"current_time"|"localtime"|
            "localtimestamp"|"statement_timestamp"|"transaction_timestamp"|"current_timestamp"|
            "clock_timestamp"|"#extgen_random_uuid"|"set_config"|"nextval"|"setval"|"currval"|"lastval"|
            "current_user"|"session_user"|"current_schema"|"current_setting"|"random") ||
            matches!(name.as_str(),"to_char"|"to_date"|"make_timestamptz"|"to_json"|"to_jsonb") ||
            name=="age" && args.len()==1 || name=="to_timestamp" && args.len()==2 ||
            matches!(name.as_str(),"+"|"-"|"age"|"date_part"|"extract"|"date_trunc") && args.len()==2
                && args.iter().any(|a|a.ty==Timestamptz) ||
            builtin::signature(name,args.len()).is_some(),
        Kind::User(..) | Kind::Param(_) | Kind::Stable(..) | Kind::Extra(_) |
        Kind::Func(bind::Func::Replication(_) | bind::Func::Version,_) => true,
        _ => false,
    }
}

impl Table {
    pub fn stored(&self,e:&sql::Expr,clause:&'static str,column:Option<&ColumnDef>) -> Result<Bound,SqlError> {
        let name = QualifiedName { name:self.name.clone(),schema:None,position:0 };
        let r = sql::TableRef { lateral:false, rows_from:Vec::new(), name, alias:None, function:None, derived:None, columns:Vec::new() };
        let scope = Scope::table(self,&r)?;
        let mut binder = Binder::new(Some(&scope),clause);
        let mut b = binder.bind(e)?;
        if let Some(c) = column { b = binder.assign(b,c)?; }
        let mut stack = vec![&b];
        while let Some(node) = stack.pop() {
            if clause!="transform expression" && mutable(node) { return Err(volatility_error(clause)); }
            if column.is_some() {
                if let Kind::Column(i) | Kind::WireColumn(i,_) = node.kind {
                    let source = self.columns.get(i).ok_or_else(no_transaction)?;
                    if source.generated.is_some() {
                        return Err(SqlError::at("42P17",format!("cannot use generated column \"{}\" in column generation expression",source.name),node.pos)
                            .with_detail("A generated column cannot reference another generated column.".to_string()));
                    }
                }
            }
            stack.extend(node.children());
        }
        if clause=="index predicate" { binder.require_bool(b,"WHERE") }
        else { Ok(b) }
    }

    pub fn bind_generated(&mut self) -> Result<(),SqlError> {
        let mut generated = Vec::new();
        for (i,c) in self.columns.iter().enumerate() {
            if let Some(e) = &c.generated {
                generated.push((i,self.stored(e,"column generation expression",Some(c))?));
            }
        }
        self.generated = generated;
        Ok(())
    }

    pub fn generate(&self,db:&Engine,row:&mut Row) -> Result<(),SqlError> {
        for (i,b) in &self.generated {
            let v = eval(&Execution::new(db),b,row,&[])?;
            *row.get_mut(*i).ok_or_else(no_transaction)? = v;
        }
        Ok(())
    }
}
