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
    /// The domain of each field of a composite type, or 0.
    pub domains: Vec<u32>,
    /// The length or precision of each field, as a column keeps it.
    pub modifiers: Vec<Option<usize>>,
}

#[derive(Clone)]
pub(super) enum Data {
    Enum(Vec<String>),
    Domain(Domain),
    Composite(Vec<(String,Type)>),
    Range(Box<ranges_user::RangeType>),
    /// The multirange of the range type with this OID. It has no record.
    Multirange(u32),
}

#[derive(Clone)]
pub(super) struct Domain {
    /// The domain that this one is over, whose constraints hold too, or 0.
    /// `ty` is the base type under all of them.
    pub parent: u32,
    pub ty: Type,
    pub modifier: Option<usize>,
    pub default: Option<sql::Expr>,
    pub required: bool,
    pub checks: BTreeMap<String,sql::Expr>,
    pub collation: Option<String>,
}

impl Domain {
    pub(super) fn bind_default(&self,e:&sql::Expr,db:literals::Session) -> Result<Bound,SqlError> {
        let mut binder=default_binder(db);
        let b=binder.bind(e)?;
        let pos=b.pos;
        binder.try_coerce(b,self.ty,self.modifier,Coercion::Assignment,pos)?.ok_or_else(invalid)
    }
}

pub(super) fn bind_check(d: &Domain,e: &sql::Expr,db: literals::Session) -> Result<Bound,SqlError> {
    let mut scope = Scope::default();
    scope.columns.push(join::Slot { wire:None,name:"value".to_string(),table:String::new(),ty:d.ty,typmod:-1,origin:None });
    scope.visible.push(0);
    let mut binder = Binder::new(Some(&scope),"CHECK");
    binder.engine = db;
    let b = binder.bind(e)?;
    binder.require_bool(b,"CHECK")
}

fn invalid() -> SqlError { SqlError::new("XX001","invalid type definition".to_string()) }

/// How a type name in a definition is read: its value type, type modifier and
/// domain.
pub(super) type Resolve<'a> = dyn Fn(&sql::TypeName) -> Result<(Type,Option<usize>,u32),SqlError> + 'a;

/// A type name of a stored definition: a built-in one, or a pin.
pub(super) fn stored_type(t: &sql::TypeName) -> Result<(Type,Option<usize>,u32),SqlError> {
    // The parser keeps the brackets of an array type in its name.
    if let Some(pin) = plpgsql::TypePin::read(t.name.trim_end_matches("[]")) {
        let (ty,domain) = pin.value(t.dimensions > 0);
        return Ok((ty,pin.base.and_then(|b| b.1),domain));
    }
    // The schema of an extension's type was checked when the text was written,
    // and the extension may have moved since.
    let local = t.name.rsplit_once('.').map(|p| p.1)
        .filter(|n| matches!(n.trim_end_matches("[]"), "citext" | "hstore" | "ltree" | "lquery" | "ltxtquery"));
    match local {
        Some(name) => resolve_type(&sql::TypeName { name: name.to_string(), ..t.clone() }),
        None => resolve_type(t),
    }.map(|(ty,m)| (ty,m,0))
}

/// The type of a field, domain, argument or result in a stored definition.
/// Besides what [`stored_type`] reads, a definition names `oid`, `name` and the
/// `reg*` types, which `resolve_column` keeps as domains over other values.
pub(super) fn stored_field(t: &sql::TypeName) -> Result<(Type,Option<usize>,u32),SqlError> {
    match builtin_domains::lookup(&t.name) {
        Some((id,array)) => Ok((builtin_domains::base(id,array || t.dimensions > 0),None,id)),
        None => stored_type(t),
    }
}

/// Deeper nesting of types in one value or definition is refused.
const DEPTH: u32 = 32;

fn label(s: &str) -> Result<(),SqlError> {
    if s.len() > 63 {
        return Err(SqlError::new("42602",format!("invalid enum label \"{}\"",s)).with_detail("Labels must be 63 bytes or less.".to_string()));
    }
    Ok(())
}

impl Named {
    pub fn new(schema: u32,name: &str,a: &TypeAction,resolve: &Resolve) -> Result<Self,SqlError> {
        let mut domains = Vec::new();
        let mut modifiers = Vec::new();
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
                let (ty,modifier,parent) = resolve(t)?;
                Data::Domain(Domain { parent,ty,modifier,default: None,required: false,checks: BTreeMap::new(),collation: None })
            }
            TypeAction::Composite(fields) => {
                if fields.len() > MAX_COLUMNS { return Err(SqlError::new("54011","too many columns".to_string())); }
                let mut out = Vec::new();
                let mut seen = BTreeSet::new();
                for (n,t) in fields {
                    if !seen.insert(n) { return Err(SqlError::new("42701",format!("column \"{}\" specified more than once",n))); }
                    let (ty,modifier,domain) = resolve(t)?;
                    out.push((n.clone(),ty));
                    domains.push(domain);
                    modifiers.push(modifier);
                }
                Data::Composite(out)
            }
            TypeAction::Range(def) => {
                // PostgreSQL gives no position for the subtype's name.
                let (subtype,_,domain) = resolve(&def.subtype).map_err(|e| SqlError::new(e.code,e.message))?;
                let multi = def.multirange.clone().unwrap_or_else(|| ranges_user::multi_name(name));
                let multi_name = multi.rsplit('.').next().unwrap_or_default().to_string();
                Data::Range(Box::new(ranges_user::RangeType { subtype,domain,made: name.to_string(),multi_schema: schema,multi_name,def: (**def).clone() }))
            }
            _ => return Err(invalid()),
        };
        let mut ty = Named { schema,name: name.to_string(),history: Vec::new(),kind,domains,modifiers };
        if let TypeAction::Domain(_,actions) = a {
            for action in actions { ty.alter(&TypeAction::AlterDomain(action.clone()),resolve)?; }
        }
        Ok(ty)
    }

    pub fn alter(&mut self,a: &TypeAction,resolve: &Resolve) -> Result<(),SqlError> {
        if let TypeAction::Rename(name,_) = a {
            self.name = name.clone();
            return Ok(());
        }
        // The catalog record itself says which schema the type is in.
        if matches!(a,TypeAction::SetSchema(..)) { return Ok(()); }
        if let TypeAction::Attributes(changes) = a {
            for change in changes { self.alter_attribute(change,resolve)?; }
            return Ok(());
        }
        if matches!(a,TypeAction::AddAttribute(..) | TypeAction::DropAttribute(..)
            | TypeAction::AlterAttribute(..) | TypeAction::RenameAttribute(..)) {
            return self.alter_attribute(a,resolve);
        }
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
                DomainAction::Collate(name) => d.collation = Some(name.name.clone()),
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

    fn alter_attribute(&mut self,a: &TypeAction,resolve: &Resolve) -> Result<(),SqlError> {
        let name = self.name.clone();
        let Data::Composite(fields) = &mut self.kind else {
            return Err(SqlError::new("42809",format!("\"{}\" is not a composite type",name)));
        };
        let missing = |f: &str| SqlError::new("42703",format!("column \"{}\" of relation \"{}\" does not exist",f,name));
        let duplicate = |f: &str| SqlError::new("42701",format!("column \"{}\" of relation \"{}\" already exists",f,name));
        let find = |fields: &[(String,Type)],f: &str| fields.iter().position(|(n,_)| n == f);
        match a {
            TypeAction::AddAttribute(f,t,_) => {
                if find(fields,f).is_some() { return Err(duplicate(f)); }
                if fields.len() >= MAX_COLUMNS { return Err(SqlError::new("54011","too many columns".to_string())); }
                let (ty,modifier,domain) = resolve(t)?;
                fields.push((f.clone(),ty));
                self.domains.push(domain);
                self.modifiers.push(modifier);
            }
            TypeAction::DropAttribute(f,skip,_) => match find(fields,f) {
                Some(i) => {
                    if i >= self.domains.len() || i >= self.modifiers.len() { return Err(invalid()); }
                    fields.remove(i);
                    self.domains.remove(i);
                    self.modifiers.remove(i);
                }
                None if *skip => {}
                None => return Err(missing(f)),
            },
            TypeAction::AlterAttribute(f,t,_) => {
                let i = find(fields,f).ok_or_else(|| missing(f))?;
                let (ty,modifier,domain) = resolve(t)?;
                if let (Some(field),Some(d),Some(m)) =
                    (fields.get_mut(i),self.domains.get_mut(i),self.modifiers.get_mut(i)) {
                    field.1 = ty;
                    *d = domain;
                    *m = modifier;
                }
            }
            TypeAction::RenameAttribute(f,to,_) => {
                let i = find(fields,f).ok_or_else(|| missing(f))?;
                if find(fields,to).is_some() { return Err(duplicate(to)); }
                if let Some(field) = fields.get_mut(i) { field.0 = to.clone(); }
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }

    pub fn tag(&self) -> u8 {
        match self.kind {
            Data::Enum(_) => 124, Data::Domain(_) => 125, Data::Composite(_) => 126, Data::Range(_) => 153,
            Data::Multirange(_) => 0,
        }
    }

    pub fn scalar(&self,oid: u32,text: &str) -> Result<Value,SqlError> {
        match &self.kind {
            Data::Enum(labels) => {
                let i = labels.iter().position(|v| v == text).ok_or_else(||
                    SqlError::new("22P02",format!("invalid input value for enum {}: \"{}\"",system::quote(&self.name),text)))?;
                Ok(Value::Enum(oid,u32::try_from(i).map_err(|_| invalid())?,text.to_string()))
            }
            _ => Err(invalid()),
        }
    }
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
        let qualified = name.split_once('.').and_then(|(schema,n)| self.named_in(&[self.space_id(schema)?],n));
        // A quoted name may hold dots itself.
        qualified.or_else(|| self.named_in(&self.path_ids(true),name))
    }

    fn named_in(&self,path: &[u32],local: &str) -> Option<(u32,&Named)> {
        for &schema in path {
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

    /// A domain after the domains that it is over, outermost first.
    pub(super) fn domain_chain(&self,id: u32) -> Vec<(u32,&Named,&Domain)> {
        let mut chain = Vec::new();
        let mut next = id;
        while chain.len() < DEPTH as usize {
            let Some(named) = self.objects.types.get(&next) else { break; };
            let Data::Domain(d) = &named.kind else { break; };
            chain.push((next,named,d));
            next = d.parent;
        }
        chain.reverse();
        chain
    }

    pub(super) fn column_default(&self,c: &ColumnDef) -> Result<Bound,SqlError> {
        if c.default.is_none() && c.domain != 0 {
            // The nearest domain that has one gives the default.
            if let Some(default) = self.domain_chain(c.domain).iter().rev().find_map(|(_,_,d)| d.default.as_ref()) {
                let mut column = c.clone();
                column.default = Some(default.clone());
                return bind_default(&column,None);
            }
        }
        // A range type's constructor needs the database, even in a stored
        // default.
        bind_default(c,None).or_else(|e| if e.code != "42883" { Err(e) }
            else { self.as_stored(|| bind_default(c,Some(self))) })
    }

    /// The fields of a composite type or of a relation's row type.
    pub(super) fn row_fields(&self,oid: u32) -> Option<Vec<(String,Type)>> {
        if let Some(Named { kind:Data::Composite(fields),.. }) = self.objects.types.get(&oid) { return Some(fields.clone()); }
        let table = self.tables.values().find(|t| oid != 0 && system::relations::row_type(t.oid) == oid)?;
        Some(table.columns.iter().map(|c| (c.name.clone(),c.ty)).collect())
    }

    /// The row type a relation's name denotes. Casts and literals use it;
    /// columns can't be declared with one.
    pub(super) fn relation_type(&self,name: &str) -> Option<u32> {
        let table = self.lookup(&crate::builtin::object(name)?).ok()?;
        Some(system::relations::row_type(table.oid)).filter(|&oid| oid != 0)
    }

    /// Whether `ty` is that of an extension that is not installed.
    fn hidden(&self,ty:Type,space:Option<&str>) -> bool {
        let ext = match ty.element().unwrap_or(ty) {
            Type::Citext => "citext",
            Type::Hstore => "hstore",
            Type::Ltree | Type::Lquery | Type::Ltxtquery => "ltree",
            _ => return false,
        };
        !self.extension_reached(ext,space)
    }

    /// A built-in type by name. An extension's type is one only while the
    /// extension is installed, so that until then the name is free.
    pub(super) fn plain_type(&self,t:&sql::TypeName) -> Option<(Type,Option<usize>)> {
        let written = t.name.split_once('.')
            .filter(|(_,local)| matches!(local.trim_end_matches("[]"),"citext" | "hstore" | "ltree" | "lquery" | "ltxtquery"));
        let (ty,m) = match written {
            Some((_,local)) => resolve_type(&sql::TypeName { name: local.to_string(),..t.clone() }),
            None => resolve_type(t),
        }.ok()?;
        (!self.hidden(ty,written.map(|w| w.0))).then_some((ty,m))
    }

    pub(super) fn expression_type(&self,t:&sql::TypeName) -> Result<(Type,Option<usize>,u32),SqlError> {
        // A stored expression's pin. No binding is recorded for it.
        if stored_types::pin_of(&t.name).is_some() { return stored_type(t); }
        if let Some((ty,m))=self.plain_type(t) { return Ok((ty,m,0)); }
        if builtin_domains::lookup(&t.name).is_some() { return self.resolve_column(t); }
        if self.named(&t.name).is_none() {
            if let Some(id) = self.relation_type(&t.name) {
                return Ok((if t.dimensions>0 { Type::Array(id) } else { Type::Named(id) },None,0));
            }
        }
        if let Some(id)=self.pinned()? {
            let n=self.objects.types.get(&id).ok_or_else(invalid)?;
            self.record_binding(id,false)?;
            if let Data::Domain(d)=&n.kind { return Ok((if t.dimensions>0 { d.ty.array() } else { d.ty },d.modifier,id)); }
            return Ok((if t.dimensions>0 { Type::Array(id) } else { Type::Named(id) },None,0));
        }
        let resolved=self.resolve_column(t)?;
        let (ty,_,domain)=resolved;
        if domain!=0 { self.record_binding(domain,false)?; }
        else if let Type::Named(id)=ty.element().unwrap_or(ty) { self.record_binding(id,false)?; }
        Ok(resolved)
    }

    pub(super) fn resolve_column(&self,t: &sql::TypeName) -> Result<(Type,Option<usize>,u32),SqlError> {
        if let Some((id,array)) = builtin_domains::lookup(&t.name) {
            return Ok((builtin_domains::base(id,array || t.dimensions > 0),None,id));
        }
        if let Some((ty,m)) = self.plain_type(t) { return Ok((ty,m,0)); }
        if let Some((id,n)) = self.named(&t.name) {
            if let Data::Domain(d) = &n.kind {
                return Ok((if t.dimensions > 0 { d.ty.array() } else { d.ty },d.modifier,id));
            }
            return Ok((if t.dimensions > 0 { Type::Array(id) } else { Type::Named(id) },None,0));
        }
        if let Some(n) = crate::builtin::object(&t.name).filter(|n| n.schema.is_some()) {
            self.known_schema(&n).map_err(|e| e.or_at(t.position))?;
        }
        resolve_type(t).and_then(|(ty,m)| {
            if !self.hidden(ty,None) { return Ok((ty,m,0)); }
            Err(SqlError::at("42704",format!("type \"{}\" does not exist",t.name),t.position))
        })
    }

    /// USAGE controls dependencies created by DDL. Existing data and casts
    /// remain usable when the privilege is revoked.
    pub(super) fn declared_column(&self,t:&sql::TypeName) -> Result<(Type,Option<usize>,u32),SqlError> {
        let column = self.resolve_column(t)?;
        self.type_usage(column.0,column.2)?;
        self.warn_precision(column.0,t);
        Ok(column)
    }

    /// Seconds keep six digits at most, and PostgreSQL says so.
    pub(super) fn warn_precision(&self,ty: Type,t: &sql::TypeName) {
        let (name,zone) = match ty.element().unwrap_or(ty) {
            Type::Time => ("TIME",""), Type::Timetz => ("TIME"," WITH TIME ZONE"),
            Type::Timestamp => ("TIMESTAMP",""), Type::Timestamptz => ("TIMESTAMP"," WITH TIME ZONE"),
            Type::Interval => ("INTERVAL",""),
            _ => return,
        };
        let Some(&p) = t.modifiers.first().filter(|&&p| p > 6) else { return; };
        let message = format!("{}({}){} precision reduced to maximum allowed, 6",name,p,zone);
        let mut warning = SqlError::new("22023",message);
        if t.position > 0 { warning = warning.or_at(t.position); }
        self.warn(warning);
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
        let found = self.named(&namespace::display_name(n));
        if found.is_none() { self.known_schema(n)?; }
        let (id,t) = found.ok_or_else(|| SqlError::new("42704",format!("type \"{}\" does not exist",n.name)))?;
        self.require(t.schema,"schema",self.space_name(t.schema),"usage")?;
        Ok(id)
    }

    pub(super) fn type_ddl(&mut self,n: &QualifiedName,a: &TypeAction,src: &str) -> Result<QueryResult,SqlError> {
        if matches!(a,TypeAction::Owner(..)) && self.named_oid(n).is_ok_and(crate::tablefunc::member_type) {
            return Err(SqlError::new("0A000",format!("altering type {} of an extension is not supported",n.name)));
        }
        if let TypeAction::Owner(role,domain) = a {
            let id = self.named_oid(n)?;
            let schema = self.objects.types.get(&id).ok_or_else(invalid)?.schema;
            self.change_owner(id,"type",&n.name,role,schema)?;
            return Ok(QueryResult::command(if *domain { "ALTER DOMAIN" } else { "ALTER TYPE" }.to_string()));
        }
        if self.named_oid(n).is_ok_and(crate::tablefunc::member_type) && !matches!(a,TypeAction::Enum(_) | TypeAction::Composite(_)
            | TypeAction::Domain(..) | TypeAction::Range(_)) {
            return Err(SqlError::new("0A000",format!("altering type {} of an extension is not supported",n.name)));
        }
        let create = matches!(a,TypeAction::Enum(_) | TypeAction::Composite(_) | TypeAction::Domain(..) | TypeAction::Range(_));
        let domain = matches!(a,TypeAction::Domain(..) | TypeAction::AlterDomain(_)
            | TypeAction::Rename(_,true) | TypeAction::SetSchema(_,true));
        let resolve = |t: &sql::TypeName| self.definition_type(t);
        let (id,mut ty) = if create {
            let schema = self.creation_schema(n)?;
            if schema == temporary::TEMP { return Err(SqlError::new("0A000","temporary types are not supported".to_string())); }
            if self.relation_exists(schema,&n.name) || self.type_in(schema,&n.name).is_some() {
                return Err(SqlError::new("42710",format!("type \"{}\" already exists",n.name)));
            }
            let mut t = Named::new(schema,&n.name,a,&resolve)?;
            if let Data::Domain(d) = &t.kind { self.column_collation(d.collation.as_deref(),d.ty)?; }
            self.check_range(&mut t)?;
            let range = matches!(t.kind,Data::Range(_));
            let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
            let oid = tx.catalog_oid()?;
            tx.catalog_oid()?;
            if range {
                tx.catalog_oid()?;
                tx.catalog_oid()?;
            }
            (oid,t)
        } else {
            let (id,t) = self.named(&namespace::display_name(n)).ok_or_else(|| SqlError::new("42704",format!("type \"{}\" does not exist",n.name)))?;
            if matches!(t.kind,Data::Domain(_)) != domain && matches!(a,TypeAction::AlterDomain(_) | TypeAction::Rename(_,true) | TypeAction::SetSchema(_,true)) {
                return Err(SqlError::new("42809",format!("\"{}\" is not a domain",self.type_name(Type::Named(id)))));
            }
            self.require_owner(id,"type",&n.name)?;
            if matches!(t.kind,Data::Multirange(_)) {
                return Err(SqlError::new("0A000","altering a multirange type is not supported".to_string()));
            }
            let mut ty = t.clone();
            match a {
                TypeAction::Rename(to,_) => {
                    if self.relation_exists(t.schema,to) || self.type_in(t.schema,to).is_some() {
                        return Err(SqlError::new("42710",format!("type \"{}\" already exists",to)));
                    }
                }
                TypeAction::SetSchema(to,_) => {
                    let schema = self.space_id(to).ok_or_else(|| SqlError::new("3F000",format!("schema \"{}\" does not exist",to)))?;
                    self.require(schema,"schema",to,"create")?;
                    if schema != t.schema && (self.relation_exists(schema,&t.name) || self.type_in(schema,&t.name).is_some()) {
                        return Err(SqlError::new("42710",format!("type \"{}\" already exists in schema \"{}\"",t.name,to)));
                    }
                    ty.schema = schema;
                }
                TypeAction::AddAttribute(..) | TypeAction::DropAttribute(..) | TypeAction::AlterAttribute(..)
                    | TypeAction::RenameAttribute(..) | TypeAction::Attributes(_) => self.attributes_free(id,a)?,
                _ => {}
            }
            ty.alter(a,&resolve)?;
            if let (TypeAction::Attributes(changes),Data::Composite(fields)) = (a,&t.kind) {
                for change in changes {
                    let TypeAction::DropAttribute(field,true,_) = change else { continue; };
                    if !fields.iter().any(|(n,_)| n == field) {
                        self.remark(SqlError::new("00000",
                            format!("column \"{}\" of relation \"{}\" does not exist, skipping",field,t.name)));
                    }
                }
            }
            if let TypeAction::DropAttribute(field,true,_) = a {
                if ty.domains.len() == t.domains.len() {
                    let notice = format!("column \"{}\" of relation \"{}\" does not exist, skipping",field,t.name);
                    return Ok(QueryResult::command("ALTER TYPE".to_string()).with_notice("NOTICE",SqlError::new("00000",notice)));
                }
            }
            (id,ty)
        };
        // A type can't hold itself, however far down.
        let own = match &ty.kind {
            Data::Composite(fields) => fields.iter().zip(&ty.domains).any(|((_,t),d)| self.holds(*t,*d,id,0)),
            _ => false,
        };
        if own {
            return Err(SqlError::new("42P16",format!("composite type {} cannot be made a member of itself",ty.name)));
        }
        // Reparse the standalone DDL so token offsets are local to the
        // history record, even in a multi-statement query.
        if let Data::Domain(d)=&mut ty.kind {
            let Some(Statement::TypeDdl(_,mut change,_))=sql::parse_stored(src)?.pop() else { return Err(invalid()); };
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
            // A domain's own statement also names its base type.
            ty.history.push(self.pin_types(&Self::pinned_sql(src,edits)?)?);
            let base=d.clone();
            if let Some(e)=&mut d.default {
                self.pin_literals(e)?;
                self.settle_expr(e,|e,db|base.bind_default(e,db))?;
            }
            for e in d.checks.values_mut() {
                self.pin_literals(e)?;
                self.settle_expr(e,|e,db|bind_check(&base,e,db))?;
            }
        } else {
            let stored = self.pin_types(src)?;
            ty.history.push(stored);
        }
        // A view's text holds the attribute's name, which nothing rewrites.
        let users: Vec<(u32,String)> = match a {
            TypeAction::RenameAttribute(old,_,_) => self.tables.values().filter(|t| t.view.as_ref()
                    .map_or(false,|v| v.source.to_lowercase().contains(&old.to_lowercase()) && self.expand(t.oid,v).is_ok()))
                .map(|t| (t.oid,t.name.clone())).collect(),
            _ => Vec::new(),
        };
        let before = match self.objects.types.get(&id).map(|t| &t.kind) {
            Some(Data::Composite(fields)) => fields.clone(),
            _ => Vec::new(),
        };
        ranges_user::register(&mut self.objects.types,id,ty.clone());
        for (oid,view) in users {
            if let Some(v) = self.tables.of(oid).and_then(|t| t.view.as_ref()) {
                if self.expand(oid,v).is_err() {
                    return Err(SqlError::new("0A000",format!("cannot rename an attribute of type \"{}\" because view {} uses it",ty.name,view)));
                }
            }
        }
        if let Data::Domain(d) = &ty.kind {
            for e in d.checks.values() { bind_check(d,e,None)?; }
        }
        if create { self.initial_acl(id,"type",ty.schema,self.uid())?; }
        else { self.revalidate(id,a,&before)?; }
        ty.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?,id)?;
        if !create { self.alter_typed_tables(id,&ty.name,a)?; }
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
                    result = result.with_notice("NOTICE",self.schema_skipped(n).unwrap_or_else(|| SqlError::new("00000",format!("type \"{}\" does not exist, skipping",name))));
                    continue;
                }
                None => {
                    self.known_schema(n)?;
                    return Err(SqlError::new("42704",format!("type \"{}\" does not exist",name)));
                }
            };
            self.require_owner(id,"type",&name)?;
            self.not_a_member(id)?;
            if !ids.contains(&id) { ids.push(id); }
        }
        let root = match ids.as_slice() { [id] => Some(format!("type {}",self.reg_name(2206,*id))), _ => None };
        // A range type takes its multirange with it, which can't go alone.
        for id in ids.clone() {
            match self.objects.types.get(&id).map(|t| &t.kind) {
                Some(Data::Range(_)) => {
                    let multi = ranges_user::multi_oid(id);
                    if !ids.contains(&multi) { ids.push(multi); }
                }
                Some(Data::Multirange(range)) if !ids.contains(range) => {
                    let (multi,range) = (self.reg_name(2206,id),self.reg_name(2206,*range));
                    let mut e = SqlError::new("2BP01",format!("cannot drop type {} because type {} requires it",multi,range));
                    e.hint = Some(format!("You can drop type {} instead.",range));
                    return Err(e);
                }
                _ => {}
            }
        }
        let gone = sequence::Gone { objects: ids.iter().copied().collect(),column: None };
        let mut found = views::Cascade::default();
        let typed = self.tables_of_types(&ids);
        self.report_typed(&typed,&mut found);
        self.drop_dependents(&ids,&gone,d.cascade,&mut found)?;
        found.finish(d.cascade,root.as_deref(),&mut result)?;
        self.drop_tables_of_types(&typed)?;
        for id in ids { self.delete_type(id)?; }
        Ok(result)
    }

    pub(super) fn delete_type(&mut self,id: u32) -> Result<(),SqlError> {
        match self.objects.types.get(&id).map(|t| &t.kind) {
            // The multirange has no record, and goes with its range.
            None => return Ok(()),
            Some(Data::Multirange(_)) => {}
            Some(kind) => {
                let multi = matches!(kind,Data::Range(_)).then(|| ranges_user::multi_oid(id));
                self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(id)?;
                if let Some(multi) = multi {
                    self.objects.types.remove(&multi);
                    self.remove_acl(multi)?;
                }
            }
        }
        self.objects.types.remove(&id);
        self.remove_acl(id)
    }

    fn type_in(&self,schema: u32,name: &str) -> Option<u32> {
        self.objects.types.iter().find(|(_,t)| t.schema == schema && t.name == name).map(|(&id,_)| id)
    }

    /// The type of a field or a domain's base, as a new definition names it.
    pub(super) fn definition_type(&self,t: &sql::TypeName) -> Result<(Type,Option<usize>,u32),SqlError> {
        if plpgsql::TypePin::read(&t.name).is_some() {
            return Err(SqlError::new("42704",format!("type \"{}\" does not exist",t.name)));
        }
        if self.named(&t.name).is_none() {
            if let Some(id) = self.relation_type(&t.name) {
                return Ok((if t.dimensions > 0 { Type::Array(id) } else { Type::Named(id) },None,0));
            }
        }
        let found = self.declared_column(t)?;
        Ok(found)
    }

    /// A type definition as it's stored: user types by pin, so that renaming
    /// one leaves the definitions that use it readable.
    fn pin_types(&self,src: &str) -> Result<String,SqlError> {
        let Some(Statement::TypeDdl(_,action,_)) = sql::parse_stored(src)?.pop() else { return Err(invalid()); };
        let named: Vec<&sql::TypeName> = match &action {
            TypeAction::Composite(fields) => fields.iter().map(|f| &f.1).collect(),
            TypeAction::Range(def) => vec![&def.subtype],
            TypeAction::Domain(t,_) | TypeAction::AddAttribute(_,t,_) | TypeAction::AlterAttribute(_,t,_) => vec![t],
            TypeAction::Attributes(changes) => changes.iter().filter_map(|c| match c {
                TypeAction::AddAttribute(_,t,_) | TypeAction::AlterAttribute(_,t,_) => Some(t),
                _ => None,
            }).collect(),
            _ => Vec::new(),
        };
        let mut edits = BTreeMap::new();
        for t in named {
            if plpgsql::TypePin::read(&t.name).is_some() { continue; }
            let (ty,_,domain) = self.definition_type(t)?;
            if let Some(pin) = self.type_pin(ty,domain) {
                let suffix = if t.dimensions > 0 { "[]" } else { "" };
                edits.insert(t.position,(plpgsql::type_end(src,t.position)?,format!("{}{}",pin.write(),suffix)));
            }
        }
        signature::splice(src,edits)
    }

    /// Whether a value of the type `ty` may hold one of the type `id`.
    pub(super) fn holds(&self,ty: Type,domain: u32,id: u32,depth: u32) -> bool {
        if depth > DEPTH { return true; }
        if domain != 0 && self.domain_chain(domain).iter().any(|(d,..)| *d == id) { return true; }
        let elem = ty.element().unwrap_or(ty);
        if !matches!(elem,Type::Named(_)) { return false; }
        if elem == Type::Named(id) { return true; }
        match self.objects.types.get(&elem.oid()) {
            Some(Named { kind:Data::Range(r),.. }) => self.holds(r.subtype,r.domain,id,depth.saturating_add(1)),
            Some(Named { kind:Data::Multirange(range),.. }) => self.holds(Type::Named(*range),0,id,depth.saturating_add(1)),
            Some(Named { kind:Data::Composite(fields),domains,.. }) =>
                fields.iter().zip(domains).any(|((_,t),d)| self.holds(*t,*d,id,depth.saturating_add(1))),
            _ => false,
        }
    }

    /// An attribute's type can change while no table stores the composite
    /// type's values. Adding and dropping rewrite them, renaming needs nothing.
    fn attributes_free(&self,id: u32,a: &TypeAction) -> Result<(),SqlError> {
        let retypes = match a {
            TypeAction::AlterAttribute(..) => true,
            TypeAction::Attributes(changes) => changes.iter().any(|c| matches!(c,TypeAction::AlterAttribute(..))),
            _ => false,
        };
        if !retypes { return Ok(()); }
        for table in self.tables.values().filter(|t| t.kind() != "view") {
            if let Some(c) = table.columns.iter().find(|c| self.holds(c.ty,c.domain,id,0)) {
                return Err(SqlError::new("0A000",format!("cannot alter type \"{}\" because column \"{}.{}\" uses it",
                    self.type_name(Type::Named(id)),table.name,c.name)));
            }
        }
        Ok(())
    }

    /// Check a value of the type `ty` against the domain `id`. A NULL array
    /// of a domain has no elements to check.
    pub(super) fn check_typed(&self,id: u32,ty: Type,v: &Value) -> Result<(),SqlError> {
        if id == 0 { return Ok(()); }
        if v.is_null() && ty.element().is_some() && self.domain_chain(id).first().map_or(false,|(_,_,d)| d.ty.element().is_none()) {
            return Ok(());
        }
        self.check_domain(id,v)
    }

    pub(super) fn check_domain(&self,id: u32,v: &Value) -> Result<(),SqlError> {
        if id == 0 { return Ok(()); }
        if builtin_domains::is(id) {
            // Input converts, so this only stops what came another way.
            return self.builtin_value(id,matches!(v,Value::Array(..)),v).map(drop);
        }
        let chain = self.domain_chain(id);
        if let (Value::Array(_,a),Some((_,_,base))) = (v,chain.first()) {
            // An array of the domain: each element holds its constraints.
            if base.ty.element().is_none() {
                for x in a.unnest() { self.check_domain(id,x.as_ref().unwrap_or(&Value::Null))?; }
                return Ok(());
            }
        }
        // Errors name the domain that the value was converted to, not the base
        // one whose constraint it may be.
        let named = |e: SqlError, constraint: &str| match self.objects.types.get(&id) {
            Some(n) => e.with_datatype(self.space_name(n.schema),&n.name,constraint),
            None => e,
        };
        for (_,_,d) in chain {
            if d.required && v.is_null() {
                return Err(named(SqlError::new("23502",format!("domain {} does not allow null values",self.domain_name(id))),""));
            }
            for (name,e) in &d.checks {
                let b = bind_check(d,e,None)?;
                if eval(&Execution::new(self),&b,std::slice::from_ref(v),&[])? == Value::Bool(false) {
                    return Err(named(SqlError::new("23514",format!("value for domain {} violates check constraint \"{}\"",self.domain_name(id),name)),name));
                }
            }
        }
        Ok(())
    }

    /// What ALTER DOMAIN says of a stored value: the column that holds it.
    fn stored_violation(&self,e: SqlError,table: &Table,column: &str) -> SqlError {
        match e.code {
            "23502" => SqlError::new("23502",format!("column \"{}\" of table \"{}\" contains null values",column,table.name))
                .with_column(self.space_name(table.schema),&table.name,column),
            "23514" => SqlError::new("23514",format!("column \"{}\" of table \"{}\" contains values that violate the new constraint",column,table.name))
                .with_column(self.space_name(table.schema),&table.name,column),
            _ => e,
        }
    }

    fn domain_name(&self,id: u32) -> String { self.type_name(Type::Named(id)) }

    pub(super) fn named_value(&self,ty: Type,v: &Value) -> Result<Value,SqlError> { self.value_at(ty,v,false,0) }

    /// `named_value` for a written cast, which cuts a record's strings to the
    /// modifiers of the fields.
    pub(super) fn named_cast(&self,ty: Type,v: &Value) -> Result<Value,SqlError> { self.value_at(ty,v,true,0) }

    pub(super) fn value_at(&self,ty: Type,v: &Value,explicit: bool,depth: u32) -> Result<Value,SqlError> {
        if v.is_null() { return Ok(Value::Null); }
        if depth > DEPTH { return Err(SqlError::new("54001","stack depth limit exceeded".to_string())); }
        let elem = ty.element().unwrap_or(ty);
        if ty.element().is_some() {
            let each = |x: &Value| self.value_at(elem,x,explicit,depth.saturating_add(1));
            if let Value::Array(_,a) = v { return types::arrays::map(a,elem,each); }
            let raw = types::parse_text(Type::Text.array(),&display(v))?;
            let Value::Array(_,a) = raw else { return Err(invalid()); };
            return types::arrays::map(&a,elem,each);
        }
        let id = elem.oid();
        let n = self.objects.types.get(&id);
        if let Some(n @ Named { kind:Data::Enum(_),.. }) = n { return n.scalar(id,&display(v)); }
        if matches!(n,Some(Named { kind:Data::Range(_) | Data::Multirange(_),.. })) { return self.range_value(elem,v,depth); }
        // A composite type or a row type.
        let fields = self.row_columns(id).ok_or_else(invalid)?;
        match v {
            Value::Record(_,parts,_) => self.record_as(id,&fields,parts,explicit,depth),
            _ => {
                let text = display(v);
                let parts = parse_record(&text)?;
                if fields.len() != parts.len() { return Err(malformed(&text)); }
                let mut values = Vec::new();
                for (f,s) in fields.iter().zip(parts) {
                    let mut value = match s {
                        None => Value::Null,
                        Some(s) if matches!(f.ty.element().unwrap_or(f.ty),Type::Named(_)) =>
                            self.value_at(f.ty,&Value::Text(s),false,depth.saturating_add(1))?,
                        Some(s) => types::parse_text(f.ty,&s)?,
                    };
                    apply_modifier(&mut value,f.modifier)?;
                    self.check_typed(f.domain,f.ty,&value)?;
                    values.push((f.ty,value));
                }
                Ok(Value::Record(id,values,None))
            }
        }
    }

    /// A record converted field by field to the composite type `id`.
    fn record_as(&self,id: u32,fields: &[rows::Field],parts: &[(Type,Value)],explicit: bool,depth: u32) -> Result<Value,SqlError> {
        if parts.len() != fields.len() {
            let detail = if parts.len() < fields.len() { "Input has too few columns." } else { "Input has too many columns." };
            return Err(SqlError::new("42846",format!("cannot cast type record to {}",self.type_name(Type::Named(id)))).with_detail(detail.to_string()));
        }
        let mut out = Vec::new();
        for ((from,value),f) in parts.iter().zip(fields) {
            let mut value = if matches!(f.ty.element().unwrap_or(f.ty),Type::Named(_)) {
                self.value_at(f.ty,value,explicit,depth.saturating_add(1))?
            } else { types::cast_in(value,*from,f.ty,self.clock()?)? };
            fit_modifier(&mut value,f.modifier,explicit)?;
            self.check_typed(f.domain,f.ty,&value)?;
            out.push((f.ty,value));
        }
        Ok(Value::Record(id,out,None))
    }

    /// Rebuild ranks, labels and index keys in one transaction on enum ALTER,
    /// and stored records when a composite type gains or loses attributes.
    /// `before` holds the attributes that the composite type had.
    pub(super) fn revalidate(&mut self,id: u32,a: &TypeAction,before: &[(String,Type)]) -> Result<(),SqlError> {
        let shape = reshaped(before,a);
        if shape.is_none() && !matches!(a,TypeAction::AddValue(..) | TypeAction::RenameValue(..) | TypeAction::AlterDomain(_)) { return Ok(()); }
        let after = match self.objects.types.get(&id).map(|t| &t.kind) {
            Some(Data::Composite(fields)) => fields.clone(),
            _ => Vec::new(),
        };
        let tables: Vec<_> = self.tables.values().filter(|t| t.kind() != "view" && t.columns.iter().any(|c| self.holds(c.ty,c.domain,id,0))).cloned().collect();
        let constrains = matches!(a,TypeAction::AlterDomain(_));
        for table in tables {
            let rows = table.scan(&self.tx()?,self.cancel.as_deref())?;
            let mut replacements = Vec::new();
            for (tid,mut row) in rows {
                self.check_cancel()?;
                let old = row.clone();
                for (c,v) in table.columns.iter().zip(&mut row) {
                    if !self.holds(c.ty,c.domain,id,0) { continue; }
                    if constrains {
                        if self.domain_chain(c.domain).iter().any(|(d,..)| *d == id) {
                            self.check_typed(c.domain,c.ty,v).map_err(|e| self.stored_violation(e,&table,&c.name))?;
                        }
                        continue;
                    }
                    let adjust = |x: &Value| -> Result<Value,SqlError> {
                        if let (Some(shape),Value::Record(oid,parts,_)) = (&shape,x) {
                            let out = shape.iter().zip(&after).map(|(from,(_,ty))| (*ty,
                                from.and_then(|i| parts.get(i)).map_or(Value::Null,|p| p.1.clone()))).collect();
                            return Ok(Value::Record(*oid,out,None));
                        }
                        let mut text = display(x);
                        if let TypeAction::RenameValue(before,after) = a { if text == *before { text = after.clone(); } }
                        self.objects.types.get(&id).ok_or_else(invalid)?.scalar(id,&text)
                    };
                    *v = rewrite(v,id,&adjust,0)?;
                }
                // Array equality uses enum ranks. A rename changes only the
                // stored label, so compare the representation on that path.
                if shape.is_some() && table.columns.iter().any(|c| self.holds(c.ty,c.domain,id,0))
                    || old != row || (matches!(a,TypeAction::RenameValue(..)) && old.iter().zip(&row).any(|(x,y)| display(x) != display(y))) {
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

/// Where each attribute of a composite type comes from once `a` is applied to
/// `before`: its old place, or none for a new one. `None` if values don't change.
fn reshaped(before: &[(String,Type)],a: &TypeAction) -> Option<Vec<Option<usize>>> {
    let mut fields: Vec<(&str,Option<usize>)> = before.iter().enumerate().map(|(i,f)| (f.0.as_str(),Some(i))).collect();
    let changes = match a { TypeAction::Attributes(changes) => changes.as_slice(), one => std::slice::from_ref(one) };
    for change in changes {
        match change {
            TypeAction::AddAttribute(name,..) => fields.push((name,None)),
            TypeAction::DropAttribute(name,..) => fields.retain(|f| f.0 != name.as_str()),
            TypeAction::RenameAttribute(from,to,_) => {
                for f in fields.iter_mut().filter(|f| f.0 == from.as_str()) { f.0 = to; }
            }
            _ => {}
        }
    }
    let same = fields.len() == before.len() && fields.iter().enumerate().all(|(i,f)| f.1 == Some(i));
    (!same).then(|| fields.into_iter().map(|f| f.1).collect())
}

/// Apply `adjust` to each value of the enum or composite type `id` in `v`.
fn rewrite(v: &Value,id: u32,adjust: &dyn Fn(&Value) -> Result<Value,SqlError>,depth: u32) -> Result<Value,SqlError> {
    if depth > DEPTH { return Err(invalid()); }
    Ok(match v {
        Value::Enum(oid,..) | Value::Record(oid,..) if *oid == id => adjust(v)?,
        Value::Range(..) => types::spans::user_map(v,&|x| rewrite(x,id,adjust,depth.saturating_add(1)))?,
        Value::Array(t,a) => types::arrays::map(a,*t,|x| rewrite(x,id,adjust,depth.saturating_add(1)))?,
        Value::Record(oid,parts,names) => {
            let mut out = Vec::new();
            for (ty,x) in parts { out.push((*ty,rewrite(x,id,adjust,depth.saturating_add(1))?)); }
            Value::Record(*oid,out,names.clone())
        }
        _ => v.clone(),
    })
}
