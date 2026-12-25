//! Range types made by `CREATE TYPE ... AS RANGE`: what only the database
//! knows of them. The values themselves are `types::spans`' `Span::User`.
use super::*;
use crate::named::{Data, Named};
use sql::RangeDef;
use types::spans::Family;

/// A range type as its statement defines it. The multirange made with it is a
/// second entry of the type catalog, two OIDs up.
#[derive(Clone)]
pub(super) struct RangeType {
    pub subtype: Type,
    /// The domain that the subtype is, or 0.
    pub domain: u32,
    /// The name the type was made with, which its constructor keeps.
    pub made: String,
    pub multi_schema: u32,
    pub multi_name: String,
    pub def: RangeDef,
}

/// The multirange's OID, after the range's and its array's.
pub(super) fn multi_oid(range: u32) -> u32 { range.saturating_add(2) }

/// The name PostgreSQL gives the multirange of the range type `name`.
pub(super) fn multi_name(name: &str) -> String {
    match name.find("range") {
        Some(_) => name.replacen("range","multirange",1),
        None => format!("{}_multirange",name),
    }
}

/// Put a type and, for a range type, its multirange into the catalog.
pub(super) fn register(types: &mut BTreeMap<u32,Named>,id: u32,t: Named) {
    if let Data::Range(r) = &t.kind {
        types.insert(multi_oid(id),Named { modifiers: Vec::new(), schema: r.multi_schema,name: r.multi_name.clone(),
            history: Vec::new(),kind: Data::Multirange(id),domains: Vec::new() });
    }
    types.insert(id,t);
}

impl Engine {
    /// The range or multirange type whose constructor `name` is. Renaming a
    /// range type leaves its constructor's name.
    fn range_constructor(&self,name: &str) -> Option<Type> {
        let (path,local) = match name.split_once('.') {
            Some((schema,n)) => (vec![self.space_id(schema)?],n),
            None => (self.path_ids(true),name),
        };
        path.into_iter().find_map(|schema| self.objects.types.iter().find(|(_,t)| t.schema == schema && match &t.kind {
            Data::Range(r) => r.made == local,
            Data::Multirange(_) => t.name == local,
            _ => false,
        }).map(|(&id,_)| Type::Named(id)))
    }

    /// The range type that `ty` is, or is the multirange of.
    fn range_entry(&self,ty: Type) -> Option<(u32,&RangeType,bool)> {
        let Type::Named(id) = ty else { return None; };
        let (range,multi) = match &self.objects.types.get(&id)?.kind {
            Data::Range(_) => (id,false),
            Data::Multirange(range) => (*range,true),
            _ => return None,
        };
        match &self.objects.types.get(&range)?.kind {
            Data::Range(r) => Some((range,r,multi)),
            _ => None,
        }
    }

    /// The range, multirange and subtype of a range or multirange type,
    /// built in or not.
    pub(super) fn range_family(&self,ty: Type) -> Option<Family> {
        if let Some(found) = ty.family() { return Some(found); }
        let (id,r,_) = self.range_entry(ty)?;
        Some((Type::Named(id),Type::Named(multi_oid(id)),r.subtype))
    }

    pub(super) fn is_multirange(&self,ty: Type) -> bool {
        self.range_family(ty).map_or(false,|f| f.1 == ty)
    }

    /// A value of a user's range or multirange type, from its text or from
    /// its range's value.
    pub(super) fn range_value(&self,ty: Type,v: &Value,depth: u32) -> Result<Value,SqlError> {
        let (id,r,multi) = self.range_entry(ty).ok_or_else(no_type)?;
        let family = (Type::Named(id),Type::Named(multi_oid(id)),r.subtype);
        if let Value::Range(from,_) = v {
            if *from == ty { return Ok(v.clone()); }
            if multi && *from == family.0 { return types::cast(v,*from,ty); }
            return Err(SqlError::new("42846",format!("cannot cast type {} to {}",self.type_name(*from),self.type_name(ty))));
        }
        let text = crate::catalog::display(v);
        types::spans::parse_user(family,multi,&text,&|s| self.range_bound(r,s,depth))
    }

    fn range_bound(&self,r: &RangeType,s: &str,depth: u32) -> Result<Value,SqlError> {
        let value = match r.subtype {
            Type::Named(_) => self.value_at(r.subtype,&Value::Text(s.to_string()),false,depth.saturating_add(1))?,
            _ => types::parse_in(r.subtype,s,self.clock()?)?,
        };
        self.check_typed(r.domain,r.subtype,&value)?;
        Ok(value)
    }

    /// Only btree indexes a user's range type.
    pub(super) fn user_range_method(&self,spec: &sql::Access,columns: &[(Type,bool,bool)]) -> Result<(),SqlError> {
        let ours = columns.iter().any(|c| matches!(c.0,Type::Named(_)) && self.range_family(c.0).is_some());
        if ours && spec.method != "btree" {
            return Err(SqlError::new("0A000",format!("{} indexes on range types made by CREATE TYPE are not supported",spec.method)));
        }
        Ok(())
    }

    /// Binary input of a user's range or multirange.
    pub(super) fn range_receive(&self,ty: Type,bytes: &[u8]) -> Result<Value,SqlError> {
        let (id,r,multi) = self.range_entry(ty).ok_or_else(no_type)?;
        let family = (Type::Named(id),Type::Named(multi_oid(id)),r.subtype);
        types::spans::receive_user(family,multi,bytes,&|data| {
            let value = match r.subtype {
                Type::Named(_) => {
                    let s = std::str::from_utf8(data).map_err(|_| no_type())?;
                    self.value_at(r.subtype,&Value::Text(s.to_string()),false,1)?
                }
                _ => types::receive(r.subtype,data)?,
            };
            self.check_typed(r.domain,r.subtype,&value)?;
            Ok(value)
        })
    }

    /// What `CREATE TYPE ... AS RANGE` refuses that needs the database, and
    /// the multirange's place.
    pub(super) fn check_range(&mut self,t: &mut Named) -> Result<(),SqlError> {
        let Data::Range(r) = &mut t.kind else { return Ok(()); };
        let subtype = r.subtype;
        let shown = self.type_name(subtype);
        let default = syscat::methods::default_class(403,subtype).map(|c| c.name);
        let ordered = match subtype {
            Type::Named(_) => true,
            _ => default.is_some() && subtype.element().is_none(),
        };
        if !ordered {
            let mut e = SqlError::new("42704",format!("data type {} has no default operator class for access method \"btree\"",shown));
            e.hint = Some("You must specify an operator class for the range type or define a default operator class for the subtype.".to_string());
            return Err(e);
        }
        if let Some(name) = &r.def.opclass {
            if default != Some(name.as_str()) {
                return Err(match syscat::methods::btree_class(name,subtype) {
                    Some(true) => SqlError::new("0A000",format!("operator class \"{}\" is not supported",name)),
                    Some(false) => SqlError::new("42804",format!("operator class \"{}\" does not accept data type {}",name,shown)),
                    None => SqlError::new("42704",format!("operator class \"{}\" does not exist for access method \"btree\"",name)),
                });
            }
        }
        if let Some(name) = &r.def.collation {
            if !crate::collations::collatable(subtype) {
                return Err(SqlError::new("42809","range collation specified but subtype does not support collation".to_string()));
            }
            self.collation_oid(name)?;
            if !matches!(name.as_str(),"C" | "POSIX" | "default" | "ucs_basic") {
                return Err(SqlError::new("0A000",format!("collation \"{}\" of a range type is not supported",name)));
            }
        }
        if r.def.canonical.is_some() {
            let mut e = SqlError::new("42P17","cannot specify a canonical function without a pre-created shell type".to_string());
            e.hint = Some("Create the type as a shell type, then create its canonicalization function, then do a full CREATE TYPE.".to_string());
            return Err(e);
        }
        if let Some(name) = &r.def.diff {
            if self.diff_function(name,subtype) == 0 {
                return Err(SqlError::new("42883",format!("function {}({}, {}) does not exist",name,shown,shown)));
            }
        }
        let qualified = r.def.multirange.as_ref().and_then(|m| m.split_once('.')).map(|(s,n)| (s.to_string(),n.to_string()));
        if let Some((schema,name)) = qualified {
            let space = self.space_id(&schema).ok_or_else(|| SqlError::new("3F000",format!("schema \"{}\" does not exist",schema)))?;
            self.require(space,"schema",&schema,"create")?;
            r.multi_schema = space;
            r.multi_name = name;
        } else {
            r.multi_schema = t.schema;
        }
        let (space,name) = (r.multi_schema,r.multi_name.clone());
        if space == t.schema && name == t.name {
            return Err(SqlError::new("23505","duplicate key value violates unique constraint \"pg_type_typname_nsp_index\"".to_string()));
        }
        if self.relation_exists(space,&name) || self.objects.types.values().any(|x| x.schema == space && x.name == name) {
            let mut e = SqlError::new("42710",format!("type \"{}\" already exists",name));
            if r.def.multirange.is_none() {
                e.detail = Some(format!("Failed while creating a multirange type for type \"{}\".",t.name));
                e.hint = Some("You can manually specify a multirange type name using the \"multirange_type_name\" attribute.".to_string());
            }
            return Err(e);
        }
        Ok(())
    }

    /// The OID of the `subtype_diff` function, or 0 if there is none.
    fn diff_function(&self,name: &str,subtype: Type) -> u32 {
        if name == "float8mi" && subtype == Type::Float8 { return 219; }
        let local = name.rsplit('.').next().unwrap_or(name);
        self.objects.functions.iter().find(|(_,f)| f.name == local && f.args.len() == 2
            && f.args.iter().all(|a| a.ty == subtype)).map_or(0,|(&oid,_)| oid)
    }

    /// pg_range's columns for a user's range type: subtype, multirange,
    /// collation, operator class, canonical and difference functions.
    pub(super) fn range_row(&self,id: u32,r: &RangeType) -> [u32;6] {
        let class = syscat::methods::default_class(403,r.subtype).map_or(0,|c| c.oid);
        let collation = if crate::collations::collatable(r.subtype) {
            r.def.collation.as_deref().and_then(|n| self.collation_oid(n).ok()).unwrap_or(100)
        } else { 0 };
        let diff = r.def.diff.as_ref().map_or(0,|n| self.diff_function(n,r.subtype));
        [r.subtype.oid(),multi_oid(id),collation,class,0,diff]
    }
}

fn no_type() -> SqlError { SqlError::new("XX001","invalid range type".to_string()) }

/// A call of a user's range or multirange type as a function: its
/// constructors. The call's name carries the family, so that running it
/// needs no database.
pub(crate) fn call(b: &mut bind::Binder,name: &str,args: &[Bound],at: usize) -> Result<Option<Bound>,SqlError> {
    let Some(db) = b.engine else { return Ok(None); };
    // A schema-qualified function name arrives with a NUL between.
    let dotted = name.replacen('\0',".",1);
    // A routine of this name is resolved as routines are.
    let local = dotted.rsplit('.').next().unwrap_or_default();
    if db.objects.functions.values().any(|f| f.name == local) { return Ok(None); }
    let written = db.named(&dotted).map(|(id,_)| Type::Named(id));
    // One untyped literal is a cast to the type of this name.
    if let ([only],Some(ty)) = (args,written) {
        if only.ty == Type::Unknown && db.range_entry(ty).is_some() { return Ok(Some(b.coerce_implicit(only.clone(),ty)?)); }
    }
    let Some(ty) = db.range_constructor(&dotted) else { return Ok(None); };
    let Some((range,r,multi)) = db.range_entry(ty) else { return Ok(None); };
    let (r_type,m_type,subtype,domain) = (Type::Named(range),Type::Named(multi_oid(range)),r.subtype,r.domain);
    let wrong = || bind::not_exist_function(name,args,at);
    let params: Vec<Type> = if multi {
        if args.iter().any(|a| a.ty != r_type && a.ty != Type::Unknown) { return Err(wrong()); }
        vec![r_type;args.len()]
    } else {
        if !matches!(args.len(),2 | 3) { return Err(wrong()); }
        [subtype,subtype,Type::Text].into_iter().take(args.len()).collect()
    };
    let mut bound = Vec::new();
    for (i,(arg,to)) in args.iter().zip(params).enumerate() {
        let mut value = b.coerce_implicit(arg.clone(),to).map_err(|e| if e.code == "42846" || e.code == "42804" { wrong() } else { e })?;
        if domain != 0 && !multi && i < 2 {
            value = Bound::new(Kind::Call(format!("#domain{}",domain),vec![value]),to,at);
        }
        bound.push(value);
    }
    let call = format!("#ur {} {} {} {}",r_type.oid(),m_type.oid(),subtype.oid(),u8::from(multi));
    Ok(Some(Bound::new(Kind::Call(format!("#ext{}",call),bound),ty,at)))
}
