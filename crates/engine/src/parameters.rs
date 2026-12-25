//! Storage parameters, the storage of columns and replica identity. They are
//! kept and shown as PostgreSQL does; the storage engine itself has one
//! layout and doesn't act on them.

use super::*;
use sql::Alter;

/// What a table has besides its columns, indexes and rules.
#[derive(Clone,Default)]
pub(super) struct Settings {
    /// `WITH (...)`, in the order PostgreSQL keeps.
    pub options: Vec<(String,String)>,
    pub replica: Replica,
    /// Foreign keys that `DISABLE TRIGGER ALL` turned off here.
    pub silent: key_triggers::Silent,
}

/// The index of `Index` is the one marked in its `Extra`, if it still exists.
#[derive(Clone,Copy,PartialEq,Default)]
pub(super) enum Replica { #[default] Default, Full, Nothing, Index }

impl Replica {
    pub fn code(self) -> &'static str {
        match self { Replica::Default => "d", Replica::Full => "f", Replica::Nothing => "n", Replica::Index => "i" }
    }
}

/// What a column has besides its type; zero is the default of the type.
#[derive(Debug,Clone,Default,PartialEq)]
pub(crate) struct Physical {
    pub storage: u8,
    pub compression: u8,
    pub options: Vec<(String,String)>,
}

fn invalid(message: String) -> SqlError { SqlError::new("22023",message) }

fn whole(name: &str, value: &str, low: i64, high: i64) -> Result<(),SqlError> {
    let n = value.parse::<i64>().map_err(|_| invalid(format!("invalid value for integer option \"{}\": {}",name,value)))?;
    if n >= low && n <= high { return Ok(()); }
    Err(invalid(format!("value {} out of bounds for option \"{}\"",value,name))
        .with_detail(format!("Valid values are between \"{}\" and \"{}\".",low,high)))
}

fn real(name: &str, value: &str, low: f64, high: f64) -> Result<(),SqlError> {
    let n = value.parse::<f64>().map_err(|_| invalid(format!("invalid value for floating point option \"{}\": {}",name,value)))?;
    if n >= low && n <= high { return Ok(()); }
    Err(invalid(format!("value {} out of bounds for option \"{}\"",value,name))
        .with_detail(format!("Valid values are between \"{:.6}\" and \"{:.6}\".",low,high)))
}

/// A boolean as `parse_bool` reads it: any unambiguous start of a word.
fn boolean(name: &str, value: &str) -> Result<bool,SqlError> {
    let v = value.to_ascii_lowercase();
    let starts = |word: &str, least: usize| v.len() >= least && word.starts_with(&v);
    if v == "1" || starts("true",1) || starts("yes",1) || v == "on" { return Ok(true); }
    if v == "0" || starts("false",1) || starts("no",1) || starts("off",2) { return Ok(false); }
    Err(invalid(format!("invalid value for boolean option \"{}\": {}",name,value)))
}

/// A boolean storage parameter as it was accepted.
pub(super) fn enabled(value: &str) -> bool { boolean("",value) != Ok(false) }

fn unrecognized(name: &str) -> SqlError { invalid(format!("unrecognized parameter \"{}\"",name)) }

/// Check one storage parameter of a table.
fn heap_option(name: &str, value: &str, toast: bool) -> Result<(),SqlError> {
    const MAX: i64 = 2147483647;
    if toast && (matches!(name,"fillfactor" | "toast_tuple_target" | "parallel_workers" | "user_catalog_table") || name.contains("analyze")) {
        return Err(unrecognized(name));
    }
    match name {
        "fillfactor" => whole(name,value,10,100),
        "toast_tuple_target" => whole(name,value,128,8160),
        "parallel_workers" => whole(name,value,0,1024),
        "autovacuum_enabled" | "vacuum_truncate" | "user_catalog_table" => boolean(name,value).map(|_| ()),
        "vacuum_index_cleanup" => {
            let known = matches!(value.to_ascii_lowercase().as_str(),"auto" | "on" | "off" | "true" | "false" | "yes" | "no" | "1" | "0");
            if known { return Ok(()); }
            Err(invalid(format!("invalid value for enum option \"{}\": {}",name,value))
                .with_detail("Valid values are \"on\", \"off\", and \"auto\".".to_string()))
        }
        "autovacuum_vacuum_threshold" | "autovacuum_analyze_threshold" => whole(name,value,0,MAX),
        "autovacuum_vacuum_insert_threshold" | "log_autovacuum_min_duration" => whole(name,value,-1,MAX),
        "autovacuum_vacuum_cost_limit" => whole(name,value,1,10000),
        "autovacuum_freeze_min_age" | "autovacuum_multixact_freeze_min_age" => whole(name,value,0,1000000000),
        "autovacuum_freeze_max_age" => whole(name,value,100000,2000000000),
        "autovacuum_multixact_freeze_max_age" => whole(name,value,10000,2000000000),
        "autovacuum_freeze_table_age" | "autovacuum_multixact_freeze_table_age" => whole(name,value,0,2000000000),
        "autovacuum_vacuum_cost_delay" | "autovacuum_vacuum_scale_factor" | "autovacuum_vacuum_insert_scale_factor"
            | "autovacuum_analyze_scale_factor" => real(name,value,0.0,100.0),
        _ => Err(unrecognized(name)),
    }
}

/// Refuse a parameter written twice, and a namespace other than `toast`.
fn distinct(options: &[(String,String)], toast: bool) -> Result<(),SqlError> {
    for (n,(name,_)) in options.iter().enumerate() {
        if let Some((space,_)) = name.split_once('.') {
            if !toast || space != "toast" { return Err(invalid(format!("unrecognized parameter namespace \"{}\"",space))); }
        }
        if options.iter().take(n).any(|(other,_)| other == name) {
            return Err(invalid(format!("parameter \"{}\" specified more than once",name)));
        }
    }
    Ok(())
}

/// The parameters of a table that are kept. Values have no separate TOAST
/// table here, so `toast.` parameters are checked and dropped.
pub(super) fn heap(options: &[(String,String)]) -> Result<Vec<(String,String)>,SqlError> {
    distinct(options,true)?;
    let mut kept = Vec::new();
    for (name,value) in options {
        if name == access_methods::CLAUSE {
        } else if name == "oids" {
            if boolean(name,value)? { return Err(SqlError::new("0A000","tables declared WITH OIDS are not supported".to_string())); }
        } else if let Some(rest) = name.strip_prefix("toast.") { heap_option(rest,value,true)?; }
        else {
            heap_option(name,value,false)?;
            kept.push((name.clone(),value.clone()));
        }
    }
    Ok(kept)
}

/// A btree's `deduplicate_items`: the spelling that was written, and
/// whether it was written after `fillfactor`.
#[derive(Clone,Copy,PartialEq)]
pub(super) struct Deduplicate { spelling: u8, pub last: bool }

/// The spellings of a boolean that are kept as written.
const SPELLINGS: [&str; 14] = ["true","false","on","off","yes","no","1","0","t","f","y","n","tr","fa"];

impl Deduplicate {
    fn read(value: &str) -> Result<Deduplicate,SqlError> {
        let on = boolean("deduplicate_items",value)?;
        let lower = value.to_ascii_lowercase();
        let spelling = SPELLINGS.iter().position(|w| *w == lower).unwrap_or(usize::from(!on));
        Ok(Deduplicate { spelling: u8::try_from(spelling).unwrap_or(0), last: false })
    }

    /// The number that the table record keeps.
    pub(super) fn code(self) -> u32 { u32::from(self.spelling) * 2 + u32::from(self.last) }

    pub(super) fn from_code(code: u32) -> Option<Deduplicate> {
        let spelling = u8::try_from(code / 2).ok().filter(|&n| usize::from(n) < SPELLINGS.len())?;
        Some(Deduplicate { spelling, last: code % 2 == 1 })
    }
}

/// The parameters of a btree index, checked.
pub(super) fn btree(options: &[(String,String)]) -> Result<(Option<i64>,Option<Deduplicate>),SqlError> {
    distinct(options,false)?;
    let mut fillfactor = None;
    let mut deduplicate: Option<Deduplicate> = None;
    for (name,value) in options {
        match name.as_str() {
            "fillfactor" => {
                whole(name,value,10,100)?;
                fillfactor = value.parse::<i64>().ok();
                if let Some(d) = &mut deduplicate { d.last = false; }
            }
            "deduplicate_items" => {
                let mut d = Deduplicate::read(value)?;
                d.last = fillfactor.is_some();
                deduplicate = Some(d);
            }
            _ => return Err(unrecognized(name)),
        }
    }
    Ok((fillfactor,deduplicate))
}

/// The kept parameters of a btree index, in the order PostgreSQL keeps.
pub(super) fn btree_list(extra: &index::Extra) -> Vec<(String,String)> {
    let mut list: Vec<(String,String)> = extra.fillfactor.map(|n| ("fillfactor".to_string(),n.to_string())).into_iter().collect();
    if let Some(d) = extra.deduplicate {
        let word = SPELLINGS.get(usize::from(d.spelling)).map_or("true",|w| *w);
        let entry = ("deduplicate_items".to_string(),word.to_string());
        if d.last { list.push(entry); } else { list.insert(0,entry); }
    }
    list
}

/// No btree class takes parameters, so any that is written after one is
/// refused as PostgreSQL refuses it. `syscat` checks the other methods'.
pub(super) fn class_parameters(spec: &sql::Access) -> Result<(),SqlError> {
    let written = spec.parameters.iter().zip(&spec.opclasses).find(|(options,_)| !options.is_empty());
    match written {
        Some((_,class)) => Err(invalid(format!("operator class {} has no options",class.as_deref().unwrap_or_default()))),
        None => Ok(()),
    }
}

/// Check the parameters of a view, and take `check_option` out of them.
pub(super) fn view(options: &[(String,String)]) -> Result<(Vec<(String,String)>,Option<String>),SqlError> {
    distinct(options,false)?;
    let mut kept = Vec::new();
    let mut check = None;
    for (name,value) in options {
        match name.as_str() {
            "security_barrier" | "security_invoker" => { boolean(name,value)?; }
            "check_option" => {
                let word = value.to_ascii_lowercase();
                if !matches!(word.as_str(),"local" | "cascaded") {
                    return Err(invalid(format!("invalid value for enum option \"check_option\": {}",value))
                        .with_detail("Valid values are \"local\" and \"cascaded\".".to_string()));
                }
                check = Some(word.to_ascii_uppercase());
                continue;
            }
            _ => return Err(unrecognized(name)),
        }
        kept.push((name.clone(),value.clone()));
    }
    Ok((kept,check))
}

/// Whether the parameters of a view make it use its reader's rights.
pub(super) fn invoker(options: &[(String,String)]) -> bool {
    options.iter().any(|(name,value)| name == "security_invoker" && boolean(name,value).unwrap_or(false))
}

/// Replace what `new` sets; the rest keeps its place, before `new`.
fn merge(old: &mut Vec<(String,String)>, new: Vec<(String,String)>) {
    old.retain(|(name,_)| !new.iter().any(|(other,_)| other == name));
    old.extend(new);
}

/// `{name=value,...}` for `reloptions` and `attoptions`.
pub(super) fn shown(options: &[(String,String)]) -> Value {
    if options.is_empty() { return Value::Null; }
    types::arrays::strings(options.iter().map(|(k,v)| Some(format!("{}={}",k,v))).collect()).unwrap_or(Value::Null)
}

/// `pg_class.reloptions` of a table, or of one of its indexes.
pub(super) fn relation(t: &Table, index: Option<&index::Index>) -> Value {
    if let Some(x) = index {
        if let Some(a) = &x.extra.access { return shown(&a.storage_options()); }
        return shown(&btree_list(&x.extra));
    }
    let mut all = t.settings.options.clone();
    if let Some(v) = &t.view {
        // A view from before these were kept has only the flag.
        if v.invoker && !invoker(&all) { all.push(("security_invoker".to_string(),"true".to_string())); }
        if !v.check.is_empty() { all.push(("check_option".to_string(),v.check.to_ascii_lowercase())); }
    }
    shown(&all)
}

fn storage_letter(word: &str) -> Option<u8> {
    match word { "plain" => Some(b'p'), "external" => Some(b'e'), "extended" => Some(b'x'), "main" => Some(b'm'), "default" => Some(0), _ => None }
}

/// The storage of a type unless a column says otherwise.
pub(super) fn natural(ty: Type) -> u8 {
    if matches!(ty,Type::Numeric) || matches!(ty.oid(),650 | 869 | 1700) { b'm' } else if ty.size() < 0 { b'x' } else { b'p' }
}

/// Whether PostgreSQL would keep large values of the type out of line.
fn large(db: &Engine, ty: Type) -> bool {
    if let Type::Named(id) = ty {
        if let Some(named::Data::Enum(_)) = db.objects.types.get(&id).map(|t| &t.kind) { return false; }
    }
    ty.size() < 0
}

impl Engine {
    fn stored_label(&self, c: &ColumnDef) -> String {
        builtin_domains::full_label(c.domain,c.ty.element().is_some())
            .or_else(|| self.type_label(c.domain).filter(|_| c.domain != 0)).unwrap_or_else(|| self.type_name(c.ty))
    }

    fn set_storage(&self, c: &mut ColumnDef, word: &str) -> Result<(),SqlError> {
        let letter = storage_letter(&word.to_ascii_lowercase()).ok_or_else(|| invalid(format!("invalid storage type \"{}\"",word)))?;
        if !matches!(letter,0 | b'p') && !large(self,c.ty) {
            return Err(SqlError::new("0A000",format!("column data type {} can only have storage PLAIN",self.stored_label(c))));
        }
        c.physical.storage = if letter == natural(c.ty) { 0 } else { letter };
        Ok(())
    }

    fn set_compression(&self, c: &mut ColumnDef, word: &str) -> Result<(),SqlError> {
        let letter = match word.to_ascii_lowercase().as_str() {
            "default" => 0, "pglz" => b'p', "lz4" => b'l',
            _ => return Err(invalid(format!("invalid compression method \"{}\"",word))),
        };
        if letter != 0 && !large(self,c.ty) {
            return Err(SqlError::new("0A000",format!("column data type {} does not support compression",self.stored_label(c))));
        }
        c.physical.compression = letter;
        Ok(())
    }

    /// `STORAGE` and `COMPRESSION` of a column definition.
    pub(super) fn declared_storage(&self, c: &mut ColumnDef, src: &sql::ColumnDef) -> Result<(),SqlError> {
        if let Some(word) = &src.storage { self.set_storage(c,word)?; }
        if let Some(word) = &src.compression { self.set_compression(c,word)?; }
        Ok(())
    }

    /// The actions of ALTER TABLE that only change what is kept here.
    pub(super) fn alter_parameters(&mut self, t: &mut Table, action: &Alter) -> Result<(),SqlError> {
        match action {
            Alter::Set(new) => {
                if t.part.key.is_some() && !new.is_empty() { return Err(partitioned()); }
                let Some(v) = t.view.as_mut().filter(|v| !v.materialized) else {
                    merge(&mut t.settings.options,heap(new)?);
                    return Ok(());
                };
                let (kept,check) = view(new)?;
                merge(&mut t.settings.options,kept);
                v.invoker = invoker(&t.settings.options) || v.invoker && !new.iter().any(|(name,_)| name == "security_invoker");
                if let Some(check) = check { v.check = check; }
            }
            Alter::Reset(names) => {
                t.settings.options.retain(|(name,_)| !names.contains(name));
                if let Some(v) = &mut t.view {
                    if names.iter().any(|n| n == "security_invoker") { v.invoker = false; }
                    if names.iter().any(|n| n == "check_option") { v.check.clear(); }
                }
            }
            Alter::Storage(id,word) | Alter::Compression(id,word) => {
                let i = t.required_column(&id.name)?;
                let c = t.columns.get_mut(i).ok_or_else(no_transaction)?;
                if matches!(action,Alter::Storage(..)) { self.set_storage(c,word)?; } else { self.set_compression(c,word)?; }
            }
            Alter::ColumnSet(id,new) => {
                let i = t.required_column(&id.name)?;
                distinct(new,false)?;
                for (name,value) in new {
                    if !matches!(name.as_str(),"n_distinct" | "n_distinct_inherited") { return Err(unrecognized(name)); }
                    real(name,value,-1.0,f64::MAX)?;
                }
                merge(&mut t.columns.get_mut(i).ok_or_else(no_transaction)?.physical.options,new.clone());
            }
            Alter::ColumnReset(id,names) => {
                let i = t.required_column(&id.name)?;
                t.columns.get_mut(i).ok_or_else(no_transaction)?.physical.options.retain(|(name,_)| !names.contains(name));
            }
            Alter::Replica(what) => self.set_replica(t,what)?,
            _ => return Err(no_transaction()),
        }
        Ok(())
    }

    fn set_replica(&self, t: &mut Table, what: &sql::ReplicaIdentity) -> Result<(),SqlError> {
        let mut chosen = None;
        t.settings.replica = match what {
            sql::ReplicaIdentity::Default => Replica::Default,
            sql::ReplicaIdentity::Full => Replica::Full,
            sql::ReplicaIdentity::Nothing => Replica::Nothing,
            sql::ReplicaIdentity::Index(id) => {
                chosen = Some(self.replica_index(t,&id.name)?);
                Replica::Index
            }
        };
        for (n,x) in t.indexes.iter_mut().enumerate() { x.extra.replica = chosen == Some(n); }
        Ok(())
    }

    /// Where the index is that is to identify the rows of `t`.
    fn replica_index(&self, t: &Table, name: &str) -> Result<usize,SqlError> {
        let Some(n) = t.indexes.iter().position(|x| x.spec.name == name) else {
            if self.relation_exists(t.schema,name) {
                return Err(SqlError::new("42809",format!("\"{}\" is not an index for table \"{}\"",name,t.name)));
            }
            return Err(SqlError::new("42704",format!("index \"{}\" for table \"{}\" does not exist",name,t.name)));
        };
        let x = t.indexes.get(n).ok_or_else(no_transaction)?;
        let refuse = |code: &'static str, what: &str| Err(SqlError::new(code,format!("cannot use {} index \"{}\" as replica identity",what,name)));
        if !x.unique() || x.extra.options.exclude { return refuse("42809","non-unique"); }
        if x.extra.options.mode.is_some() { return refuse("0A000","non-immediate"); }
        if !x.extra.expressions.is_empty() { return refuse("0A000","expression"); }
        if x.extra.predicate.is_some() { return refuse("0A000","partial"); }
        for &i in &x.keys {
            let c = t.columns.get(i).ok_or_else(no_transaction)?;
            if !c.not_null {
                return Err(SqlError::new("42809",format!(
                    "index \"{}\" cannot be used as replica identity because column \"{}\" is nullable",name,c.name)));
            }
        }
        Ok(n)
    }

    /// `ALTER INDEX ... SET (...)` and `RESET (...)`.
    pub(super) fn alter_index_parameters(&mut self, name: &QualifiedName, action: &Alter) -> Result<Option<QueryResult>,SqlError> {
        if !matches!(action,Alter::Set(_) | Alter::Reset(_)) { return Ok(None); }
        let schema = self.resolve_schema(name);
        let found = self.tables.values().find(|t| t.schema == schema && t.indexes.iter().any(|x| x.spec.name == name.name)).cloned();
        let Some(mut t) = found else { return Ok(None); };
        self.require_owner(t.oid,"index",&name.name)?;
        for x in t.indexes.iter_mut().filter(|x| x.spec.name == name.name) {
            if x.extra.access.is_some() {
                return Err(SqlError::new("0A000","storage parameters of this index can only be set when it is created".to_string()));
            }
            match action {
                // What is set moves behind what stays.
                Alter::Set(new) => {
                    let (fillfactor,deduplicate) = btree(new)?;
                    if let Some(mut d) = deduplicate {
                        if fillfactor.is_none() { d.last = true; }
                        x.extra.deduplicate = Some(d);
                    } else if let Some(d) = &mut x.extra.deduplicate { if fillfactor.is_some() { d.last = false; } }
                    if fillfactor.is_some() { x.extra.fillfactor = fillfactor; }
                }
                Alter::Reset(names) => {
                    if names.iter().any(|n| n == "fillfactor") { x.extra.fillfactor = None; }
                    if names.iter().any(|n| n == "deduplicate_items") { x.extra.deduplicate = None; }
                }
                _ => {}
            }
        }
        t.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.insert(t.key(),t);
        Ok(Some(QueryResult::command("ALTER INDEX".to_string())))
    }
}

pub(super) fn partitioned() -> SqlError {
    let mut e = SqlError::new("42809","cannot specify storage parameters for a partitioned table".to_string());
    e.hint = Some("Specify storage parameters for its leaf partitions instead.".to_string());
    e
}
