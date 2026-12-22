//! User-defined types have persistent OIDs. Domains keep the base value
//! representation and add a validation step at each assignment boundary.
use super::*;
use sql::{DomainAction,TypeAction};

#[derive(Clone)]
pub(super) struct Named {
    pub schema: u32,
    pub name: String,
    pub history: Vec<String>,
    pub kind: Data,
}

#[derive(Clone)]
pub(super) enum Data {
    Enum(Vec<String>),
    Domain(Domain),
    Composite(Vec<(String,Type)>),
}

#[derive(Clone)]
pub(super) struct Domain {
    pub ty: Type,
    pub modifier: Option<usize>,
    pub default: Option<sql::Expr>,
    pub required: bool,
    pub checks: BTreeMap<String,sql::Expr>,
}

impl Domain {
    fn bind_default(&self,e:&sql::Expr,db:literals::Session) -> Result<Bound,SqlError> {
        let mut binder=default_binder(db);
        let b=binder.bind(e)?;
        let pos=b.pos;
        binder.try_coerce(b,self.ty,self.modifier,Coercion::Assignment,pos)?.ok_or_else(invalid)
    }
}

fn bind_check(d: &Domain,e: &sql::Expr,db: literals::Session) -> Result<Bound,SqlError> {
    let mut scope = Scope::default();
    scope.columns.push(join::Slot { wire:None,name:"value".to_string(),table:String::new(),ty:d.ty,typmod:-1,origin:None });
    scope.visible.push(0);
    let mut binder = Binder::new(Some(&scope),"CHECK");
    binder.engine = db;
    let b = binder.bind(e)?;
    binder.require_bool(b,"CHECK")
}

fn invalid() -> SqlError { SqlError::new("XX001","invalid type definition".to_string()) }

fn label(s: &str) -> Result<(),SqlError> {
    if s.len() > 63 {
        return Err(SqlError::new("42602",format!("invalid enum label \"{}\"",s)).with_detail("Labels must be 63 bytes or less.".to_string()));
    }
    Ok(())
}

impl Named {
    pub fn new(schema: u32,name: &str,a: &TypeAction) -> Result<Self,SqlError> {
        let kind = match a {
            TypeAction::Enum(labels) => {
                let mut seen = BTreeSet::new();
                for s in labels {
                    label(s)?;
                    if !seen.insert(s) { return Err(SqlError::new("23505","duplicate key value violates unique constraint \"pg_enum_typid_label_index\"".to_string())); }
                }
                Data::Enum(labels.clone())
            }
            TypeAction::Domain(t,_) => {
                let (ty,modifier) = resolve_type(t)?;
                Data::Domain(Domain { ty,modifier,default: None,required: false,checks: BTreeMap::new() })
            }
            TypeAction::Composite(fields) => {
                if fields.len() > MAX_COLUMNS { return Err(SqlError::new("54011","too many columns".to_string())); }
                let mut out = Vec::new();
                let mut seen = BTreeSet::new();
                for (n,t) in fields {
                    if !seen.insert(n) { return Err(SqlError::new("42701",format!("column \"{}\" specified more than once",n))); }
                    out.push((n.clone(),resolve_type(t)?.0));
                }
                Data::Composite(out)
            }
            _ => return Err(invalid()),
        };
        let mut ty = Named { schema,name: name.to_string(),history: Vec::new(),kind };
        if let TypeAction::Domain(_,actions) = a {
            for action in actions { ty.alter(&TypeAction::AlterDomain(action.clone()))?; }
        }
        Ok(ty)
    }

    pub fn alter(&mut self,a: &TypeAction) -> Result<(),SqlError> {
        let missing = |s: &str| SqlError::new("22023",format!("\"{}\" is not an existing enum label",s));
        let duplicate = |s: &str| SqlError::new("42710",format!("enum label \"{}\" already exists",s));
        match (&mut self.kind,a) {
            (Data::Enum(labels),TypeAction::AddValue(value,place,skip)) => {
                label(value)?;
                if labels.contains(value) {
                    if *skip { return Ok(()); }
                    return Err(duplicate(value));
                }
                let at = match place {
                    None => labels.len(),
                    Some((before,other)) => labels.iter().position(|v| v == other).ok_or_else(|| missing(other))?
                        .saturating_add(usize::from(!*before)),
                };
                if at > labels.len() { return Err(invalid()); }
                labels.insert(at,value.clone());
            }
            (Data::Enum(labels),TypeAction::RenameValue(old,new)) => {
                label(new)?;
                if labels.contains(new) { return Err(duplicate(new)); }
                *labels.iter_mut().find(|x| *x == old).ok_or_else(|| missing(old))? = new.clone();
            }
            (Data::Domain(d),TypeAction::AlterDomain(action)) => match action {
                DomainAction::NotNull(b) => d.required = *b,
                DomainAction::Default(e) => d.default = e.clone(),
                DomainAction::Drop(n,skip) => {
                    if d.checks.remove(n).is_none() && !skip {
                        return Err(SqlError::new("42704",format!("constraint \"{}\" of domain \"{}\" does not exist",n,self.name)));
                    }
                }
                DomainAction::Check(name,e) => {
                    let mut n = format!("{}_check",self.name);
                    if let Some(name) = name { n = name.clone(); }
                    else {
                        let mut i = 0usize;
                        while d.checks.contains_key(&n) {
                            i = i.checked_add(1).ok_or_else(invalid)?;
                            n = format!("{}_check{}",self.name,i);
                        }
                    }
                    if d.checks.insert(n.clone(),e.clone()).is_some() {
                        return Err(SqlError::new("42710",format!("constraint \"{}\" for domain \"{}\" already exists",n,self.name)));
                    }
                }
            },
            _ => return Err(SqlError::new("42809",format!("\"{}\" is not an enum",self.name))),
        }
        Ok(())
    }

    pub fn tag(&self) -> u8 {
        match self.kind { Data::Enum(_) => 124, Data::Domain(_) => 125, Data::Composite(_) => 126 }
    }

    pub fn scalar(&self,oid: u32,text: &str) -> Result<Value,SqlError> {
        match &self.kind {
            Data::Enum(labels) => {
                let i = labels.iter().position(|v| v == text).ok_or_else(||
                    SqlError::new("22P02",format!("invalid input value for enum {}: \"{}\"",self.name,text)))?;
                Ok(Value::Enum(oid,u32::try_from(i).map_err(|_| invalid())?,text.to_string()))
            }
            Data::Composite(fields) => composite(oid,fields,text),
            _ => Err(invalid()),
        }
    }
}

/// A composite value from its literal form, `(a,b)`.
fn composite(oid: u32,fields: &[(String,Type)],text: &str) -> Result<Value,SqlError> {
    let parts = parse_record(text)?;
    if fields.len() != parts.len() { return Err(malformed(text)); }
    let mut values = Vec::new();
    for ((_,ty),s) in fields.iter().zip(parts) {
        let value = match s { None => Value::Null,Some(s) => types::parse_text(*ty,&s)? };
        values.push((*ty,value));
    }
    Ok(Value::Record(oid,values,None))
}

fn malformed(s: &str) -> SqlError { SqlError::new("22P02",format!("malformed record literal: \"{}\"",s)) }

/// Unquoted empty fields are NULL. Inside quoted fields doubled quotes and
/// backslash escapes consume exactly one following character.
fn parse_record(s: &str) -> Result<Vec<Option<String>>,SqlError> {
    let body = s.trim().strip_prefix('(').and_then(|v| v.strip_suffix(')')).ok_or_else(|| malformed(s))?;
    let mut chars = body.chars().peekable();
    let mut fields = Vec::new();
    loop {
        let mut quoted = false;
        let mut present = false;
        let mut text = String::new();
        let mut more = false;
        while let Some(c) = chars.next() {
            if !quoted && c == ',' { more = true; break; }
            present = true;
            if c == '\\' { text.push(chars.next().ok_or_else(|| malformed(s))?); }
            else if c == '"' {
                if quoted && chars.peek() == Some(&'"') { chars.next(); text.push('"'); }
                else { quoted = !quoted; }
            } else { text.push(c); }
        }
        if quoted { return Err(malformed(s)); }
        fields.push(if present { Some(text) } else { None });
        if !more { break; }
    }
    Ok(fields)
}

impl Engine {
    pub(super) fn named(&self,name: &str) -> Option<(u32,&Named)> {
        let name = name.strip_suffix("[]").unwrap_or(name);
        let (path,local) = match name.split_once('.') {
            Some((schema,n)) => (vec![self.space_id(schema)?],n),
            None => (self.path_ids(true),name),
        };
        for schema in path {
            if let Some((&id,t)) = self.objects.types.iter().find(|(_,t)| t.schema == schema && t.name == local) {
                return Some((id,t));
            }
        }
        None
    }

    pub(super) fn enum_function(&self,name: &str,ty: Type,args: &[Value]) -> Result<Value,SqlError> {
        let id = ty.element().unwrap_or(ty).oid();
        let n = self.objects.types.get(&id).ok_or_else(invalid)?;
        if let Data::Enum(labels) = &n.kind {
            let index = |v: Option<&Value>,fallback: usize| match v { Some(Value::Enum(_,i,_)) => *i as usize,_ => fallback };
            let lo = if args.len()==2 { index(args.first(),0) } else { 0 };
            let hi = index(args.get(1),labels.len());
            if name == "#enum_range" {
                let mut out = Vec::new();
                for (i,s) in labels.iter().enumerate() { if i >= lo && i <= hi { out.push(n.scalar(id,s)?); } }
                return types::arrays::vector(Type::Named(id),out);
            }
            let value = if name == "#enum_first" { labels.first() } else { labels.last() };
            return n.scalar(id,value.ok_or_else(invalid)?);
        }
        Err(invalid())
    }

    pub(super) fn column_default(&self,c: &ColumnDef) -> Result<Bound,SqlError> {
        if c.default.is_none() && c.domain != 0 {
            if let Some(Named { kind:Data::Domain(d),.. }) = self.objects.types.get(&c.domain) {
                let mut column = c.clone();
                column.default = d.default.clone();
                return bind_default(&column,None);
            }
        }
        bind_default(c,None)
    }

    /// The fields of a composite type or of a relation's row type.
    pub(super) fn row_fields(&self,oid: u32) -> Option<Vec<(String,Type)>> {
        if let Some(Named { kind:Data::Composite(fields),.. }) = self.objects.types.get(&oid) { return Some(fields.clone()); }
        let table = self.tables.values().find(|t| oid != 0 && system::relations::row_type(t.oid) == oid)?;
        Some(table.columns.iter().map(|c| (c.name.clone(),c.ty)).collect())
    }

    /// The row type a relation's name denotes. Casts and literals use it;
    /// columns can't be declared with one.
    fn relation_type(&self,name: &str) -> Option<u32> {
        let table = self.lookup(&crate::builtin::object(name)?).ok()?;
        Some(system::relations::row_type(table.oid)).filter(|&oid| oid != 0)
    }

    /// A built-in type by name. An extension's type is one only while the
    /// extension is installed, so that until then the name is free.
    fn plain_type(&self,t:&sql::TypeName) -> Option<(Type,Option<usize>)> {
        let (ty,m) = resolve_type(t).ok()?;
        let hidden = ty.element().unwrap_or(ty) == Type::Citext && !self.extension_installed("citext");
        (!hidden).then_some((ty,m))
    }

    pub(super) fn expression_type(&self,t:&sql::TypeName) -> Result<(Type,Option<usize>,u32),SqlError> {
        if let Some((ty,m))=self.plain_type(t) { return Ok((ty,m,0)); }
        if self.named(&t.name).is_none() {
            if let Some(id) = self.relation_type(&t.name) {
                return Ok((if t.dimensions>0 { Type::Array(id) } else { Type::Named(id) },None,0));
            }
        }
        if let Some(id)=self.pinned()? {
            let n=self.objects.types.get(&id).ok_or_else(invalid)?;
            self.record_binding(id,false)?;
            if let Data::Domain(d)=&n.kind { return Ok((d.ty,d.modifier,id)); }
            return Ok((if t.dimensions>0 { Type::Array(id) } else { Type::Named(id) },None,0));
        }
        let resolved=self.resolve_column(t)?;
        let (ty,_,domain)=resolved;
        if domain!=0 { self.record_binding(domain,false)?; }
        else if let Type::Named(id)=ty.element().unwrap_or(ty) { self.record_binding(id,false)?; }
        Ok(resolved)
    }

    pub(super) fn resolve_column(&self,t: &sql::TypeName) -> Result<(Type,Option<usize>,u32),SqlError> {
        if let Some((ty,m)) = self.plain_type(t) { return Ok((ty,m,0)); }
        if let Some((id,n)) = self.named(&t.name) {
            if let Data::Domain(d) = &n.kind { return Ok((d.ty,d.modifier,id)); }
            return Ok((if t.dimensions > 0 { Type::Array(id) } else { Type::Named(id) },None,0));
        }
        resolve_type(t).and_then(|(ty,m)| {
            if ty.element().unwrap_or(ty) != Type::Citext { return Ok((ty,m,0)); }
            Err(SqlError::at("42704",format!("type \"{}\" does not exist",t.name),t.position))
        })
    }

    /// USAGE controls dependencies created by DDL. Existing data and casts
    /// remain usable when the privilege is revoked.
    pub(super) fn declared_column(&self,t:&sql::TypeName) -> Result<(Type,Option<usize>,u32),SqlError> {
        let column = self.resolve_column(t)?;
        self.type_usage(column.0,column.2)?;
        Ok(column)
    }

    pub(super) fn type_usage(&self,ty:Type,domain:u32) -> Result<(),SqlError> {
        let oid = if domain != 0 { domain } else { ty.element().unwrap_or(ty).oid() };
        if let Some(t) = self.objects.types.get(&oid) {
            self.require(t.schema,"schema",self.space_name(t.schema),"usage")?;
            self.require(oid,"type",&t.name,"usage")?;
        }
        Ok(())
    }

    pub(super) fn named_oid(&self,n:&QualifiedName) -> Result<u32,SqlError> {
        let (id,t) = self.named(&namespace::display_name(n))
            .ok_or_else(|| SqlError::new("42704",format!("type \"{}\" does not exist",n.name)))?;
        self.require(t.schema,"schema",self.space_name(t.schema),"usage")?;
        Ok(id)
    }

    pub(super) fn type_ddl(&mut self,n: &QualifiedName,a: &TypeAction,src: &str) -> Result<QueryResult,SqlError> {
        if let TypeAction::Owner(role,domain) = a {
            let id = self.named_oid(n)?;
            let schema = self.objects.types.get(&id).ok_or_else(invalid)?.schema;
            self.change_owner(id,"type",&n.name,role,schema)?;
            return Ok(QueryResult::command(if *domain { "ALTER DOMAIN" } else { "ALTER TYPE" }.to_string()));
        }
        let create = matches!(a,TypeAction::Enum(_) | TypeAction::Composite(_) | TypeAction::Domain(..));
        let domain = matches!(a,TypeAction::Domain(..) | TypeAction::AlterDomain(_));
        let (id,mut ty) = if create {
            let schema = self.creation_schema(n)?;
            if schema == temporary::TEMP { return Err(SqlError::new("0A000","temporary types are not supported".to_string())); }
            if self.relation_exists(schema,&n.name) || self.objects.types.values().any(|t| t.schema == schema && t.name == n.name) {
                return Err(SqlError::new("42710",format!("type \"{}\" already exists",n.name)));
            }
            let t = Named::new(schema,&n.name,a)?;
            let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
            let oid = tx.catalog_oid()?;
            tx.catalog_oid()?;
            (oid,t)
        } else {
            let (id,t) = self.named(&namespace::display_name(n)).ok_or_else(|| SqlError::new("42704",format!("type \"{}\" does not exist",n.name)))?;
            self.require_owner(id,"type",&n.name)?;
            let mut ty = t.clone();
            ty.alter(a)?;
            (id,ty)
        };
        // Reparse the standalone DDL so token offsets are local to the
        // history record, even in a multi-statement query.
        if let Data::Domain(d)=&mut ty.kind {
            let Some(Statement::TypeDdl(_,mut change,_))=sql::parse(src)?.pop() else { return Err(invalid()); };
            let mut edits=BTreeMap::new();
            let ops=match &mut change {
                TypeAction::Domain(_,ops)=>ops.iter_mut().collect::<Vec<_>>(),
                TypeAction::AlterDomain(op)=>vec![op],
                _=>Vec::new(),
            };
            for op in ops {
                match op {
                    DomainAction::Check(_,e) => {
                        edits.extend(self.pin_literals(e)?);
                        edits.extend(self.settle_expr(e,|e,db|bind_check(d,e,db))?);
                    }
                    DomainAction::Default(Some(e)) => {
                        edits.extend(self.pin_literals(e)?);
                        edits.extend(self.settle_expr(e,|e,db|d.bind_default(e,db))?);
                    }
                    _ => {}
                }
            }
            ty.history.push(Self::pinned_sql(src,edits)?);
            let base=d.clone();
            if let Some(e)=&mut d.default {
                self.pin_literals(e)?;
                self.settle_expr(e,|e,db|base.bind_default(e,db))?;
            }
            for e in d.checks.values_mut() {
                self.pin_literals(e)?;
                self.settle_expr(e,|e,db|bind_check(&base,e,db))?;
            }
        } else { ty.history.push(src.to_string()); }
        self.objects.types.insert(id,ty.clone());
        if let Data::Domain(d) = &ty.kind {
            for e in d.checks.values() { bind_check(d,e,None)?; }
        }
        if create { self.initial_acl(id,"type",ty.schema,self.uid())?; }
        else { self.revalidate(id,a)?; }
        ty.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?,id)?;
        Ok(QueryResult::command(format!("{} {}",if create {"CREATE"} else {"ALTER"},if domain {"DOMAIN"} else {"TYPE"})))
    }

    pub(super) fn drop_type(&mut self,d: &DropTable,domain: bool) -> Result<QueryResult,SqlError> {
        let mut result = QueryResult::command(if domain { "DROP DOMAIN" } else { "DROP TYPE" }.to_string());
        let mut ids = Vec::new();
        for n in &d.names {
            let name = namespace::display_name(n);
            let id = match self.named(&name) {
                Some((id,_)) => id,
                None if d.if_exists => {
                    result = result.with_notice("NOTICE",SqlError::new("00000",format!("type \"{}\" does not exist, skipping",name)));
                    continue;
                }
                None => return Err(SqlError::new("42704",format!("type \"{}\" does not exist",name))),
            };
            self.require_owner(id,"type",&name)?;
            if !ids.contains(&id) { ids.push(id); }
        }
        let root = match ids.as_slice() { [id] => Some(format!("type {}",self.reg_name(2206,*id))), _ => None };
        let gone = sequence::Gone { objects: ids.iter().copied().collect(),column: None };
        let mut found = views::Cascade::default();
        self.drop_dependents(&ids,&gone,d.cascade,&mut found)?;
        found.finish(d.cascade,root.as_deref(),&mut result)?;
        for id in ids { self.delete_type(id)?; }
        Ok(result)
    }

    pub(super) fn delete_type(&mut self,id: u32) -> Result<(),SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(id)?;
        self.objects.types.remove(&id);
        self.remove_acl(id)
    }

    pub(super) fn check_domain(&self,id: u32,v: &Value) -> Result<(),SqlError> {
        if id == 0 { return Ok(()); }
        let ty = self.objects.types.get(&id).ok_or_else(invalid)?;
        if let Data::Domain(d) = &ty.kind {
            if d.required && v.is_null() {
                return Err(SqlError::new("23502",format!("domain {} does not allow null values",ty.name)));
            }
            for (name,e) in &d.checks {
                let b = bind_check(d,e,None)?;
                if eval(&Execution::new(self),&b,std::slice::from_ref(v),&[])? == Value::Bool(false) {
                    return Err(SqlError::new("23514",format!("value for domain {} violates check constraint \"{}\"",ty.name,name)));
                }
            }
        }
        Ok(())
    }

    pub(super) fn named_value(&self,ty: Type,v: &Value) -> Result<Value,SqlError> {
        if v.is_null() { return Ok(Value::Null); }
        let elem = ty.element().unwrap_or(ty);
        let id = elem.oid();
        let Some(n) = self.objects.types.get(&id) else {
            let fields = self.row_fields(id).ok_or_else(invalid)?;
            let row = |x: &Value| composite(id,&fields,&display(x));
            return match v {
                Value::Array(_,a) if ty.element().is_some() => types::arrays::map(a,elem,row),
                _ if ty.element().is_some() => match types::parse_text(Type::Text.array(),&display(v))? {
                    Value::Array(_,a) => types::arrays::map(&a,elem,row),
                    _ => Err(invalid()),
                },
                Value::Record(_,parts,_) => self.record_as(id,&self.type_name(elem),&fields,parts),
                _ => row(v),
            };
        };
        if ty.element().is_some() {
            if let Value::Array(_,a) = v {
                return types::arrays::map(a,elem,|x| n.scalar(id,&display(x)));
            }
            let raw = types::parse_text(Type::Text.array(),&display(v))?;
            if let Value::Array(_,a) = raw { return types::arrays::map(&a,elem,|x| n.scalar(id,&display(x))); }
            return Err(invalid());
        }
        if let (Value::Record(_,parts,_),Data::Composite(fields)) = (v,&n.kind) {
            return self.record_as(id,&n.name,fields,parts);
        }
        n.scalar(id,&display(v))
    }

    /// A record converted field by field to the composite type `id`.
    fn record_as(&self,id: u32,name: &str,fields: &[(String,Type)],parts: &[(Type,Value)]) -> Result<Value,SqlError> {
        if parts.len() != fields.len() {
            let detail = if parts.len() < fields.len() { "Input has too few columns." } else { "Input has too many columns." };
            return Err(SqlError::new("42846",format!("cannot cast type record to {}",name)).with_detail(detail.to_string()));
        }
        let mut out = Vec::new();
        for ((from,value),(_,to)) in parts.iter().zip(fields) {
            out.push((*to,types::cast_in(value,*from,*to,self.clock()?)?));
        }
        Ok(Value::Record(id,out,None))
    }

    /// Rebuild ranks, labels and index keys in one transaction on enum ALTER.
    fn revalidate(&mut self,id: u32,a: &TypeAction) -> Result<(),SqlError> {
        let tables: Vec<_> = self.tables.values().filter(|t| t.kind() != "view" && t.columns.iter().any(|c| uses(c,id))).cloned().collect();
        for table in tables {
            let rows = table.scan(&self.tx()?,self.cancel.as_deref())?;
            let mut replacements = Vec::new();
            for (tid,mut row) in rows {
                self.check_cancel()?;
                let old = row.clone();
                for (c,v) in table.columns.iter().zip(&mut row) {
                    if !uses(c,id) { continue; }
                    if c.domain == id { self.check_domain(id,v)?; continue; }
                    let adjust = |x: &Value| -> Result<Value,SqlError> {
                        let mut text = display(x);
                        if let TypeAction::RenameValue(before,after) = a { if text == *before { text = after.clone(); } }
                        self.objects.types.get(&id).ok_or_else(invalid)?.scalar(id,&text)
                    };
                    if !v.is_null() {
                        *v = match v {
                            Value::Array(t,arr) => types::arrays::map(arr,*t,adjust)?,
                            _ => adjust(v)?,
                        };
                    }
                }
                // Array equality uses enum ranks. A rename changes only the
                // stored label, so compare the representation on that path.
                if old != row || (matches!(a,TypeAction::RenameValue(..)) && old.iter().zip(&row).any(|(x,y)| display(x) != display(y))) {
                    let old = table.keyed(self,&old)?;
                    table.delete(self.batch.try_borrow_mut().map_err(|_|no_transaction())?.as_mut().ok_or_else(no_transaction)?,self,tid,&old)?;
                    replacements.push(row);
                }
            }
            for row in replacements {
                let row = table.keyed(self,&row)?;
                table.insert(self.batch.try_borrow_mut().map_err(|_|no_transaction())?.as_mut().ok_or_else(no_transaction)?,self,&row,&Visibility::default())?;
            }
        }
        Ok(())
    }
}

fn uses(c: &ColumnDef,id: u32) -> bool {
    c.domain == id || c.ty.element().unwrap_or(c.ty) == Type::Named(id)
}
