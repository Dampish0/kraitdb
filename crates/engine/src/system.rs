//! Virtual relations use the ordinary binder, joins, grouping and sorting.
//! Build only the requested relation, from the transaction's current definitions.
mod activity;
pub(crate) mod deparse;
mod query_text;
mod query_tree;
pub(super) mod relations;
mod resolve;
pub(crate) use resolve::has_operator;
mod routines;
mod search;

/// The comments on the built-in text search objects, as object, class, sub-object and text.
pub(super) fn text_search_comments() -> Vec<(u32, u32, u32, String)> {
    search::comments()
}

/// The name of a function behind a text search parser or template.
pub(super) fn text_search_function(oid: u32) -> Option<&'static str> {
    search::function_name(oid)
}

use super::*;
use index::{Index,Owner};
pub(crate) use deparse::{constraint, domain_check, domain_check_of, domain_check_oid, expression, index_columns, indexdef, part, prettier, quote, rule_sql, settled, wrapped, Place};
use deparse::*;
use relations::*;
use routines::*;
use activity::*;
pub(super) use resolve::oid as type_oid;
pub(super) use query_text::Printer;
pub(super) use query_tree::Reader;
pub(crate) use query_tree::label as type_label;
pub(super) use query_tree::{Body, Form, Node};
use Value::{Int4 as I, Bool as B, Null as N};

pub(super) use relations::{declared, declared_type};
pub(super) fn text(s: &str) -> Value { Value::Text(s.to_string()) }
pub(super) fn id(n: u32) -> Value { Value::Int8(i64::from(n)) }
pub(super) fn num(n: usize) -> Value { I(i32::try_from(n).unwrap_or(0)) }
// pg_dump compares a database's public ACL to its initial privileges.
// PostgreSQL 17 grants the database owner CREATE and everyone USAGE.
const PUBLIC_ACL: &str = "{pg_database_owner=UC/pg_database_owner,=U/pg_database_owner}";

fn yn(b: bool) -> Value { text(if b { "YES" } else { "NO" }) }
fn int(s: &str) -> u32 { s.parse().unwrap_or(0) }

pub(super) fn definitions() -> BTreeMap<String,Table> {
    let mut out = BTreeMap::new();
    for line in metadata::LAYOUT.lines() {
        let mut fields = line.split('|');
        let oid = int(fields.next().unwrap_or(""));
        let schema = int(fields.next().unwrap_or(""));
        let name = fields.next().unwrap_or("").to_string();
        fields.next();
        let mut columns = Vec::new();
        for col in fields.next().unwrap_or("").split_whitespace() {
            if let Some((name,wire)) = col.split_once(':') {
                let ty = match int(wire) {
                    24 if !matches!(name,"typinput"|"typoutput"|"amhandler"|"amproc") => Type::Int8,
                    22 => Type::Array(21),
                    30 | 1028 | 2211 => Type::Array(20),
                    1002 | 1003 | 1009 | 1034 => Type::Array(25),
                    _ => parameter_type(int(wire)).unwrap_or(Type::Text),
                };
                columns.push(ColumnDef { collation:0,physical:Default::default(), generated:None, domain:0, identity: None, small: false, dimensions: u16::from(ty.element().is_some()), name: name.to_string(),ty,max_length: None,not_null: false,default: None });
            }
        }
        let table = Table { settings:Default::default(), unlogged:false, generated:Vec::new(), view:None, rules: Vec::new(),name,oid,schema,columns,owner: "rattledb".to_string(),key_name: None,
            primary_key: Vec::new(), indexes: Vec::new(), comments: BTreeMap::new(), part: Default::default() };
        out.insert(table.key(),table);
    }
    out
}

pub(super) fn layout(oid: u32) -> Option<(&'static str,&'static str)> {
    if oid >= 16384 { return None; }
    for line in metadata::LAYOUT.lines() {
        let mut fields = line.split('|');
        if int(fields.next()?) == oid { return Some((fields.nth(2)?,fields.next()?)); }
    }
    None
}

pub(super) fn wire(oid: u32, n: i16) -> Option<(u32,i16)> {
    let (_,cols) = layout(oid)?;
    let wire = int(cols.split_whitespace().nth(usize::try_from(n).ok()?.checked_sub(1)?)?.split_once(':')?.1);
    let len = match wire { 16|18 => 1, 19 => 64, 21 => 2, 23|24|26|28|700 => 4, 20|701|1184 => 8, _ => -1 };
    Some((wire,len))
}

pub(super) struct Rows<'a> {
    pub(super) table: &'a Table,
    rows: Vec<Row>,
}

impl Rows<'_> {
    /// Unknown optional metadata is NULL. Catalog flags default to false.
    pub(super) fn push(&mut self,fields: &[(&str,Value)]) {
        self.rows.push(self.table.columns.iter().map(|c| {
            if let Some((_,v)) = fields.iter().find(|(k,_)| *k == c.name) {
                return match (c.ty,v) {
                    (Type::Int2,I(n)) => i16::try_from(*n).map_or(N,Value::Int2),
                    (Type::Float4,Value::Float8(n)) => Value::Float4(*n as f32),
                    (Type::Array(_),Value::Text(s)) => types::parse_text(c.ty,s).unwrap_or(N),
                    _ => v.clone(),
                };
            }
            match c.ty { Type::Bool => B(false), _ => N }
        }).collect());
    }
}

fn type_rows(rows: &mut Rows) {
    for line in metadata::COMPOSITES.lines() {
        let f: Vec<_> = line.split('|').collect();
        if let [oid,name,relation,array] = f.as_slice() {
            rows.push(&[("oid",id(int(oid))),("typname",text(name)),("typnamespace",id(11)),("typowner",id(10)),
                ("typlen",I(-1)),("typtype",text("c")),("typcategory",text("C")),("typisdefined",B(true)),
                ("typdelim",text(",")),("typrelid",id(int(relation))),("typelem",id(0)),("typarray",id(int(array))),
                ("typalign",text("d")),("typstorage",text("x")),("typcollation",id(0)),("typbasetype",id(0)),
                ("typtypmod",I(-1)),("typndims",I(0))]);
        }
    }
    for line in metadata::TYPES.lines() {
        let f: Vec<_> = line.split('|').collect();
        if let [oid,name,_,kind,cat,elem,array,len,byval,align,storage,coll,delim,input,output] = f.as_slice() {
            rows.push(&[("oid",id(int(oid))),("typname",text(name)),("typnamespace",id(11)),("typowner",id(10)),
                ("typlen",I(len.parse().unwrap_or(-1))),("typbyval",B(*byval=="t")),("typtype",text(kind)),
                ("typcategory",text(cat)),("typisdefined",B(true)),("typdelim",text(delim)),("typrelid",id(0)),
                ("typelem",id(int(elem))),("typarray",id(int(array))),("typalign",text(align)),
                ("typstorage",text(storage)),("typcollation",id(int(coll))),("typinput",text(input)),("typoutput",text(output)),
                ("typbasetype",id(0)),("typtypmod",I(-1)),("typndims",I(0))]);
        }
    }
}

/// int2vector and oidvector have a zero lower bound and space-delimited output.
pub(super) fn vector(ty: Type, s: &str) -> Value {
    let items: Vec<_> = s.split_whitespace().map(|n| types::parse_text(ty,n).ok()).collect();
    let n = i32::try_from(items.len()).unwrap_or(0);
    types::Array::new(if n==0 {Vec::new()} else {vec![(n,0)]},items)
        .map_or(N,|a| Value::Array(ty,Box::new(a)))
}

pub(super) fn vector_text(v: &Value) -> Option<String> {
    if let Value::Array(_,items) = v {
        return Some(items.unnest().filter_map(|x| format_text(x.as_ref()?)).collect::<Vec<_>>().join(" "));
    }
    None
}

/// The `pg_proc` line of each built-in function that the catalog lists.
pub(super) fn proc_lines() -> impl Iterator<Item = &'static str> {
    metadata::PROCS.lines().chain(builtin_objects::procs())
}

/// The line of a built-in function that the catalog lists.
pub(super) fn proc_line(oid: u32) -> Option<&'static str> {
    let key = oid.to_string();
    proc_lines().find(|line| line.split('|').next() == Some(key.as_str()))
}

fn list(values: impl Iterator<Item = Value>) -> Value {
    types::arrays::vector(Type::Text,values.collect()).unwrap_or(Value::Null)
}

fn procs(rows: &mut Rows) {
    for line in proc_lines() {
        let f: Vec<_> = line.splitn(9, '|').collect();
        if let [oid,name,args,ret,kind,vol,strict,set,src] = f.as_slice() {
            let (mut names,mut modes,mut all,mut count) = (Value::Null,Value::Null,Value::Null,0);
            if let Some((n,m,defaults,types)) = crate::builtin_names::listed(oid) {
                count = defaults;
                if !n.is_empty() { names = list(n.split(',').map(|n| text(n))); }
                if !m.is_empty() {
                    modes = list(m.chars().map(|c| text(&c.to_string())));
                    all = types::arrays::vector(Type::Int8,types.split_whitespace().map(|t| id(int(t))).collect()).unwrap_or(Value::Null);
                }
            }
            rows.push(&[("proargnames",names),("proargmodes",modes),("proallargtypes",all),("oid",id(int(oid))),("proname",text(name)),("pronamespace",id(11)),("proowner",id(10)),
                ("proargtypes",vector(Type::Int8,args)),("pronargs",num(args.split_whitespace().count())),("prorettype",id(int(ret))),
                ("prokind",text(kind)),("provolatile",text(vol)),("proisstrict",B(*strict=="t")),("proretset",B(*set=="t")),
                ("prosrc",text(src)),("prolang",id(if src.starts_with("select ") { 14 } else { 12 })),("provariadic",id(0)),("pronargdefaults",num(count))]);
        }
    }
}

impl Engine {
    pub(super) fn system_rows(&self,table: &Table) -> Result<Vec<Row>,SqlError> {
        let mut rows = Rows { table,rows: Vec::new() };
        let name = table.name.as_str();
        let db = &self.settings.database;
        match name {
            "pg_type" => { type_rows(&mut rows); self.extension_type_rows(&mut rows); }
            "pg_ts_config" | "pg_ts_config_map" | "pg_ts_dict" | "pg_ts_parser" | "pg_ts_template" =>
                { search::rows(name,&mut rows); self.search_rows(name,&mut rows); }
            "pg_statistic" | "pg_stats" => self.statistic_rows(&mut rows)?,
            "pg_statistic_ext" | "pg_statistic_ext_data" | "pg_stats_ext" => self.statistic_ext_rows(name,&mut rows),
            "pg_proc" | "routines" | "parameters" => {
                if name=="pg_proc" { procs(&mut rows); self.extension_routine_rows(&mut rows)?; }
                self.routine_rows(&mut rows)?;
            }
            "pg_aggregate" => self.aggregate_rows(&mut rows)?,
            "pg_largeobject" | "pg_largeobject_metadata" => for row in self.large_rows(name=="pg_largeobject")? {
                rows.push(&row);
            }
            "pg_operator" => { builtin_rows::operators(&mut rows); self.operator_rows(&mut rows)?; }
            "pg_cast" => { builtin_rows::casts(&mut rows); self.cast_rows(&mut rows)?; }
            "pg_conversion" => builtin_rows::conversions(&mut rows),
            "pg_depend" => { self.depend_rows(&mut rows)?; return Ok(rows.rows); }
            "pg_rewrite" => self.rewrite_rows(&mut rows),
            "pg_event_trigger" => self.event_trigger_rows(&mut rows),
            "pg_trigger" | "triggers" => self.trigger_rows(&mut rows)?,
            "pg_language" => for (oid,lang) in [(12,"internal"),(13,"c"),(14,"sql"),(13671,"plpgsql")] {
                rows.push(&[("oid",id(oid)),("lanname",text(lang)),("lanowner",id(10)),
                    ("lanispl",B(oid==13671)),("lanpltrusted",B(oid>=14))]);
            }
            "pg_range" => for (oid,sub,multi,opc,canonical,diff) in [
                (3904,23,4451,1978,3914,3922),(3906,1700,4532,3125,0,3924),
                (3908,1114,4533,3128,0,3929),(3910,1184,4534,3127,0,3930),
                (3912,1082,4535,3122,3915,3925),(3926,20,4536,3124,3928,3923)] {
                rows.push(&[("rngtypid",id(oid)),("rngsubtype",id(sub)),("rngmultitypid",id(multi)),
                    ("rngcollation",id(0)),("rngsubopc",id(opc)),
                    ("rngcanonical",id(canonical)),("rngsubdiff",id(diff))]);
            }
            "pg_am"|"pg_opclass"|"pg_opfamily"|"pg_amop"|"pg_amproc" => {
                if name == "pg_am" { self.access_method_rows(&mut rows); }
                for row in methods::catalog(name,self.class_extensions()).unwrap_or_default() {
                    rows.push(&row);
                }
            }
            "pg_collation" => self.collation_rows(&mut rows),
            "pg_roles"|"pg_authid"|"pg_shadow"|"pg_user"|"pg_db_role_setting" => {
                let secret=matches!(name,"pg_authid"|"pg_shadow");
                if secret && !self.superuser() { return Err(roles::denied(format!("permission denied for table {}",name))); }
                for (&oid,r) in &self.sec().roles {
                    if matches!(name,"pg_shadow"|"pg_user") && !r.login { continue; }
                    if name=="pg_db_role_setting" && r.config.is_empty() { continue; }
                    let pass=if !secret { text("********") } else if r.password.is_empty() { N } else { text(&r.password) };
                    let until=if r.until.is_empty() { N } else { types::parse_in(Type::Timestamptz,&r.until,self.clock()?)? };
                    let config=if r.config.is_empty() { N } else {
                        types::arrays::strings(r.config.iter().map(|(k,v)|Some(format!("{}={}",k,v))).collect())?
                    };
                    rows.push(&[("oid",id(oid)),("rolname",text(&r.name)),("rolsuper",B(r.admin)),("rolinherit",B(r.inherit)),
                        ("rolcreatedb",B(r.createdb)),("rolcreaterole",B(r.createrole)),("rolreplication",B(r.replication)),
                        ("rolbypassrls",B(r.bypass)),("rolcanlogin",B(r.login)),("rolconnlimit",I(r.limit)),
                        ("rolpassword",pass.clone()),("rolvaliduntil",until.clone()),("rolconfig",config.clone()),
                        ("usename",text(&r.name)),("usesysid",id(oid)),("usecreatedb",B(r.createdb)),("usesuper",B(r.admin)),
                        ("userepl",B(r.replication)),("usebypassrls",B(r.bypass)),("passwd",pass),("valuntil",until),
                        ("useconfig",config.clone()),("setrole",id(oid)),("setdatabase",id(0)),("setconfig",config)]);
                }
                if name=="pg_db_role_setting" {
                    for x in self.sec().db_settings.values() {
                        let config=types::arrays::strings(x.config.iter().map(|(k,v)|Some(format!("{}={}",k,v))).collect())?;
                        rows.push(&[("setdatabase",id(x.database)),("setrole",id(x.role)),("setconfig",config)]);
                    }
                }
            }
            "pg_auth_members"|"applicable_roles" => for (&oid,m) in &self.sec().members {
                if name=="applicable_roles" && !self.sec().has(self.uid(),m.member,"member") { continue; }
                rows.push(&[("oid",id(oid)),("roleid",id(m.role)),("member",id(m.member)),("grantor",id(m.grantor)),
                    ("admin_option",B(m.admin)),("inherit_option",B(m.inherit)),("set_option",B(m.set)),
                    ("grantee",text(self.sec().name(m.member))),("role_name",text(self.sec().name(m.role))),("is_grantable",yn(m.admin))]);
            }
            "pg_default_acl" => for a in self.sec().acls.values().filter(|a|a.defaults) {
                let k=match a.kind.as_str() { "table"=>"r","schema"=>"n","sequence"=>"S","type"=>"T",_=>"f" };
                rows.push(&[("oid",id(a.id)),("defaclrole",id(a.owner)),("defaclnamespace",id(a.schema)),
                    ("defaclobjtype",text(k)),("defaclacl",self.acl_value(a.object,&a.kind,"")?)]);
            }
            "pg_policies"|"pg_policy" => for (&oid,p) in &self.sec().policies {
                let t=self.trigger_table(p.table)?;
                let cmd=match p.command.as_str() { "select"=>"r","update"=>"w","insert"=>"a","delete"=>"d",_=>"*" };
                let expr=|c:&policies::Clause| if c.is_empty() { N } else if let Some(sql)=self.policy_text(t,c,false) { Value::Text(sql) }
                    else {
                        let sql=policies::stored_expression(&c.src).ok().and_then(|e|expression(self,&e));
                        sql.map_or_else(||text(&format!("({})",c.src)),Value::Text)
                    };
                rows.push(&[("oid",id(oid)),("polrelid",id(t.oid)),("polname",text(&p.name)),("polcmd",text(cmd)),
                    ("polpermissive",B(p.permissive)),("polroles",types::arrays::vector(Type::Int8,p.roles.iter().map(|&r|id(r)).collect())?),
                    ("polqual",expr(&p.using)),("polwithcheck",expr(&p.check)),("schemaname",text(self.space_name(t.schema))),
                    ("tablename",text(&t.name)),("policyname",text(&p.name)),("cmd",text(&p.command.to_ascii_uppercase())),
                    ("permissive",text(if p.permissive {"PERMISSIVE"} else {"RESTRICTIVE"})),
                    ("roles",types::arrays::strings(p.roles.iter().map(|&r|Some(if r==0 {"public"} else {self.sec().name(r)}.to_string())).collect())?),
                    ("qual",expr(&p.using)),("with_check",expr(&p.check))]);
            }
            "pg_database" => for (&oid,d) in &self.sec().databases {
                // initdb gives the templates an explicit ACL without TEMP for PUBLIC.
                let acl = if !self.sec().db_acls.contains_key(&oid) && matches!(oid,1|4) {
                    types::arrays::strings(self.acl(oid,"database").strings(self.sec(),"").into_iter().map(Some).collect())?
                } else { self.acl_value(oid,"database","")? };
                rows.push(&[("oid",id(oid)),("datname",text(&d.name)),("datdba",id(d.owner)),
                    ("encoding",I(if d.encoding=="UTF8" {6} else {0})),("datlocprovider",text(&d.provider)),
                    ("datistemplate",B(d.template)),("datallowconn",B(d.allow)),("dathasloginevt",B(false)),
                    ("datconnlimit",I(d.limit)),("dattablespace",id(1663)),("datacl",acl),
                    ("datcollate",text(&d.collate)),("datctype",text(&d.ctype)),
                    ("datlocale",if d.locale.is_empty() {N} else {text(&d.locale)})]);
            }
            // initdb's two tablespaces; only pg_default holds databases.
            "pg_tablespace" => for (oid,name) in [(1663u32,"pg_default"),(1664,"pg_global")] {
                rows.push(&[("oid",id(oid)),("spcname",text(name)),("spcowner",id(10)),("spcacl",N),("spcoptions",N)]);
            }
            "pg_stat_io" => stat_io::rows(&mut rows),
            "pg_stat_database" => {
                let sessions = self.replication.as_ref().map_or_else(Vec::new,|n| n.sessions.list());
                let mut all = vec![(0u32,N)];
                all.extend(self.sec().databases.iter().filter(|(_,d)| d.allow).map(|(&oid,d)| (oid,text(&d.name))));
                for (oid,name) in all {
                    let backends = sessions.iter().filter(|a| a.datid==oid && oid!=0).count();
                    let mut fields = vec![("datid",id(oid)),("datname",name),("numbackends",I(i32::try_from(backends).unwrap_or(i32::MAX)))];
                    for c in ["xact_commit","xact_rollback","blks_read","blks_hit","tup_returned","tup_fetched","tup_inserted",
                        "tup_updated","tup_deleted","conflicts","temp_files","temp_bytes","deadlocks","sessions",
                        "sessions_abandoned","sessions_fatal","sessions_killed"] { fields.push((c,Value::Int8(0))); }
                    for c in ["blk_read_time","blk_write_time","session_time","active_time","idle_in_transaction_time"] {
                        fields.push((c,Value::Float8(0.0)));
                    }
                    if oid==0 { fields.retain(|(c,_)| !c.starts_with("session") && *c!="idle_in_transaction_time" && *c!="active_time"); }
                    rows.push(&fields);
                }
            }
            "pg_extension" => {
                rows.push(&[("oid",id(13667)),("extname",text("plpgsql")),("extowner",id(10)),("extnamespace",id(11)),("extrelocatable",B(false)),("extversion",text("1.0"))]);
                for (n,(oid,version)) in self.objects.statistics.extensions.iter() {
                    rows.push(&[("oid",id(*oid)),("extname",text(n)),("extowner",id(10)),("extnamespace",id(self.extension_schema(n))),("extrelocatable",B(true)),("extversion",text(version))]);
                }
            }
            "pg_available_extensions" | "pg_available_extension_versions" => self.available_extension_rows(&mut rows),
            "pg_stat_statements" | "pg_stat_statements_info" => self.statement_rows(&mut rows),
            "pg_hba_file_rules" => {
                if !self.superuser() { return Err(roles::denied(format!("permission denied for view {}",name))); }
                // The file as it is now, which the server may not have loaded.
                // Without one the server trusts everyone and there's no row.
                let file = self.replication.as_ref().and_then(|n| n.sessions.access_rules());
                if let Some(file) = file {
                    let contents = std::fs::read_to_string(&file)
                        .map_err(|e| SqlError::new("58P01",format!("could not open file \"{}\": {}",file,e)))?;
                    let names = |all: Vec<String>| types::arrays::strings(all.into_iter().map(Some).collect());
                    let mut rule = 0usize;
                    for (line,record) in auth::describe(&contents) {
                        let line = ("line_number",num(line));
                        match record {
                            Ok(r) => {
                                rule = rule.saturating_add(1);
                                rows.push(&[("rule_number",num(rule)),("file_name",text(&file)),line,("type",text(r.kind)),
                                    ("database",names(r.databases)?),("user_name",names(r.users)?),
                                    ("address",r.address.as_deref().map_or(N,text)),("netmask",r.netmask.as_deref().map_or(N,text)),
                                    ("auth_method",text(r.method))]);
                            }
                            Err(reason) => rows.push(&[("file_name",text(&file)),line,("error",text(reason))]),
                        }
                    }
                }
            }
            "pg_prepared_xacts" => for p in self.store()?.prepared() {
                let owner = self.sec().roles.get(&p.owner).map_or(N,|r| text(&r.name));
                let database = self.sec().databases.get(&p.database).map_or(N,|d| text(&d.name));
                rows.push(&[("transaction",i64::try_from(p.xid).map_or(N,Value::Int8)),("gid",text(&p.gid)),
                    ("prepared",stamp(p.at)),("owner",owner),("database",database)]);
            }
            "pg_stat_ssl" => {
                let suite = &self.settings.cipher;
                let bits = if suite.contains("AES_128") {128} else {256};
                rows.push(&[("pid",I(self.settings.pid as i32)),("ssl",B(self.settings.encrypted)),
                    ("version",if suite.is_empty() {N} else {text("TLSv1.3")}),
                    ("cipher",if suite.is_empty() {N} else {text(suite)}),
                    ("bits",if suite.is_empty() {N} else {I(bits)})]);
            }
            "pg_locks" => {
                // Every database's locks, as PostgreSQL lists them.
                for l in self.pg_locks()? {
                    let xid = l.xid.and_then(|x| i64::try_from(x).ok()).map(Value::Int8).unwrap_or(N);
                    rows.push(&[("locktype",text(l.kind)),
                        ("database",if l.rel.is_some() || l.advisory.is_some() {id(l.database)} else {N}),
                        ("classid",l.advisory.map_or(N,|a| id(a.0))),("objid",l.advisory.map_or(N,|a| id(a.1))),
                        ("objsubid",l.advisory.map_or(N,|a| I(i32::from(a.2)))),
                        ("relation",l.rel.map(id).unwrap_or(N)),("page",l.slot.map(I).unwrap_or(N)),
                        ("transactionid",xid),("pid",if locks::stands_in(l.pid) { N } else { I(l.pid as i32) }),("mode",text(locks::name(l.mode))),
                        ("granted",B(l.granted)),("fastpath",B(false))]);
                }
            }
            "pg_stat_activity" | "pg_stat_archiver" | "pg_stat_replication" | "pg_stat_wal_receiver" => {
                let waits = self.lock_waits()?;
                if let Some(node) = &self.replication { self.statistics(node, &mut rows, name, &waits)?; }
                else if name == "pg_stat_activity" {
                    for (pid,event) in &waits {
                        if *pid == self.settings.pid { continue; }
                        rows.push(&[("pid",I(*pid as i32)),("wait_event_type",text("Lock")),
                            ("wait_event",text(event)),("state",text("active"))]);
                    }
                    rows.push(&[
                    ("client_addr",types::Inet::parse(types::NetKind::Inet,&self.settings.client_addr).map(Value::Inet).unwrap_or(N)),
                    ("client_port",I(i32::from(self.settings.client_port))),("pid",I(self.settings.pid as i32)),("datid",id(self.sec().database)),("datname",text(db)),
                    ("usesysid",id(10)),("usename",text(&self.settings.user)),("state",text("active")),("backend_type",text("client backend")),
                    ("application_name",text(self.settings.application_name()))]);
                }
            }
            "pg_timezone_names" | "pg_timezone_abbrevs" => {
                let now = if self.tx_start == 0 { settings::micros()? } else { self.tx_start };
                let offset = |o: i32| datetime::make_interval(0,0,0,0,0,0,f64::from(o)).map(Value::Temporal);
                if name == "pg_timezone_names" {
                    for (zone,abbrev,o,dst) in types::zone_names(now) {
                        rows.push(&[("name",text(&zone)),("abbrev",text(&abbrev)),("utc_offset",offset(o)?),("is_dst",B(dst))]);
                    }
                } else {
                    for (abbrev,o,dst) in types::zone_abbrevs(now) {
                        rows.push(&[("abbrev",text(&abbrev)),("utc_offset",offset(o)?),("is_dst",B(dst))]);
                    }
                }
            }
            "pg_cursors" => for c in self.temporary.cursors.list() {
                rows.push(&[("name",text(&c.name)),("statement",text(&c.statement)),("is_holdable",B(c.hold)),
                    ("is_binary",B(c.binary)),("is_scrollable",B(c.scroll)),("creation_time",stamp(c.created))]);
            }
            "pg_prepared_statements" => for (statement_name,p) in self.temporary.statements.list() {
                let types = |all: &[u32]| types::arrays::vector(Type::Int8,all.iter().map(|&t| Value::Int8(i64::from(t))).collect());
                let (generic,custom) = p.plans();
                rows.push(&[("name",text(&statement_name)),("statement",text(&p.statement)),("prepare_time",stamp(p.prepared)),
                    ("parameter_types",types(&p.parameters)?),
                    ("result_types",match &p.results { Some(all) => types(all)?, None => N }),
                    ("from_sql",B(p.from_sql)),("generic_plans",Value::Int8(generic)),("custom_plans",Value::Int8(custom))]);
            }
            "pg_settings" => for (s,setting,reset,source) in self.settings.listed() {
                let some = |t: &str| if t.is_empty() { N } else { text(t) };
                let choices = if s.choices.is_empty() { N } else {
                    types::arrays::strings(s.choices.split(',').map(|c| Some(c.to_string())).collect())?
                };
                rows.push(&[("name",text(s.name)),("setting",Value::Text(setting)),("unit",some(s.unit)),("category",text(s.category)),
                    ("short_desc",text(s.about)),("extra_desc",some(s.more)),("context",text(s.context)),("vartype",text(match s.kind {
                        syscat::settings::Kind::Bool => "bool", syscat::settings::Kind::Int => "integer", syscat::settings::Kind::Real => "real",
                        syscat::settings::Kind::Text => "string", syscat::settings::Kind::Enum => "enum" })),
                    ("source",text(source)),("min_val",some(s.low)),("max_val",some(s.high)),("enumvals",choices),
                    ("boot_val",text(s.default)),("reset_val",Value::Text(reset)),("pending_restart",B(false))]);
            }
            "enabled_roles" => for (&oid,r) in &self.sec().roles {
                if self.sec().has(self.uid(),oid,"usage") { rows.push(&[("role_name",text(&r.name))]); }
            }
            "character_sets" => rows.push(&[("character_set_name",text("UTF8")),("character_repertoire",text("UCS")),
                ("form_of_use",text("UTF8")),("default_collate_catalog",text(db)),("default_collate_schema",text("pg_catalog")),
                ("default_collate_name",text("C"))]),
            "pg_init_privs" if self.spaces.contains_key(&2200) => {
                rows.push(&[("objoid",id(2200)),("classoid",id(2615)),("objsubid",I(0)),
                    ("privtype",text("i")),("initprivs",text(PUBLIC_ACL))]);
            }
            "schemata"|"pg_namespace" => for (&oid,s) in &self.spaces {
                rows.push(&[("oid",id(oid)),("nspname",text(&s.name)),
                    ("nspacl",self.acl_value(oid,"schema","")?),("nspowner",id(self.owner_id(oid))),
                    ("catalog_name",text(db)),("schema_name",text(&s.name)),("schema_owner",text(self.sec().name(self.owner_id(oid))))]);
            }
            _ => {}
        }
        if matches!(name,"pg_description"|"pg_shdescription") { self.comment_rows(&mut rows); }
        if matches!(name,"pg_type"|"pg_enum"|"domains"|"pg_class"|"pg_attribute"|"pg_constraint"|"pg_range") {
            self.named_rows(&mut rows);
        }
        if name == "pg_class" {
            for t in self.virtuals.values().filter(|t| !self.extension_hidden(&t.name)) { class(self,&mut rows,t,None); }
        } else if name == "pg_attribute" {
            for t in self.virtuals.values().filter(|t| !self.extension_hidden(&t.name)) {
                self.check_cancel()?;
                for (n,c) in t.columns.iter().enumerate() { attribute(self,&mut rows,t.oid,n,c,false,self.column_lineage(t,&c.name)); }
            }
        }
        for seq in self.objects.sequences.values() {
            sequence_rows(self,&mut rows,seq)?;
        }
        for t in self.tables.values() {
            self.check_cancel()?;
            if matches!(name,"pg_constraint"|"table_constraints"|"check_constraints"|"key_column_usage"|"referential_constraints") {
                rule_rows(self,&mut rows,t)?;
            }
            match name {
                "pg_type" => relation_types(self,&mut rows,t),
                "pg_class" => class(self,&mut rows,t,None),
                "pg_inherits" if t.part.parent.is_some() => {
                    for oid in std::iter::once(t.oid).chain(t.indexes.iter().map(|x| x.oid)) {
                        if let Some(parent) = self.up(oid) {
                            rows.push(&[("inhrelid",id(oid)),("inhparent",id(parent)),("inhseqno",I(1)),("inhdetachpending",B(false))]);
                        }
                    }
                }
                "pg_inherits" => for (n,parent) in t.part.inherits.iter().enumerate() {
                    rows.push(&[("inhrelid",id(t.oid)),("inhparent",id(*parent)),("inhseqno",num(n.saturating_add(1))),("inhdetachpending",B(false))]);
                }
                "pg_partitioned_table" => if let Some(key) = &t.part.key {
                    partitions::describe(self,&mut rows,t,key);
                }
                "pg_attribute" => for (n,c) in t.columns.iter().enumerate() { attribute(self,&mut rows,t.oid,n,c,false,self.column_lineage(t,&c.name)); }
                "pg_attrdef" => for (n,c) in t.columns.iter().enumerate() {
                    if let Some(expr) = generated(self,t,c).or_else(||default_sql(self,t,n,c,false)) {
                        let oid = default_oid(t.oid,n);
                        rows.push(&[("oid",id(oid)),("adrelid",id(t.oid)),("adnum",num(n.saturating_add(1))),("adbin",text(&expr))]);
                    }
                }
                "pg_description" => for ((oid,n),comment) in &t.comments {
                    rows.push(&[("objoid",id(*oid)),("classoid",id(1259)),("objsubid",num(*n)),("description",text(comment))]);
                }
                "pg_views" if t.kind()=="view" => rows.push(&[("schemaname",text(self.space_name(t.schema))),
                    ("viewname",text(&t.name)),("viewowner",text(self.sec().name(self.owner_id(t.oid)))),("definition",text(&self.view_sql(t,false)))]),
                "pg_rules" => for (name,definition) in self.rule_definitions(t.oid) {
                    rows.push(&[("schemaname",text(self.space_name(t.schema))),("tablename",text(&t.name)),
                        ("rulename",text(&name)),("definition",text(&definition))]);
                }
                "pg_matviews" if t.kind()=="materialized view" => rows.push(&[("schemaname",text(self.space_name(t.schema))),
                    ("matviewname",text(&t.name)),("matviewowner",text(self.sec().name(self.owner_id(t.oid)))),("definition",text(&self.view_sql(t,false))),
                    ("hasindexes",B(!t.indexes.is_empty())),("ispopulated",B(t.view.as_ref().map_or(false,|v| v.populated)))]),
                "pg_tables" if t.view.is_none() => rows.push(&[("schemaname",text(self.space_name(t.schema))),("tablename",text(&t.name)),
                    ("tableowner",text(self.sec().name(self.owner_id(t.oid)))),("rowsecurity",B(self.sec().acls.get(&t.oid).map_or(false,|a|a.enabled))),("hastriggers",B(has_triggers(self,t))),("hasindexes",B(!t.indexes.is_empty()))]),
                "pg_stat_all_tables"|"pg_stat_user_tables"|"pg_stat_sys_tables"|"pg_statio_all_tables"|"pg_statio_user_tables"|"pg_statio_sys_tables"
                    if t.view.as_ref().map_or(true,|v| v.materialized) => self.stat_table_row(&mut rows,t),
                _ if table.schema == 13317 => information(self,&mut rows,t),
                _ => {}
            }
            if matches!(name,"pg_class"|"pg_attribute"|"pg_indexes"|"pg_index"|"pg_constraint") {
                for x in &t.indexes { indexes(self,&mut rows,t,x); }
            } else if name.starts_with("pg_stat_") && name.ends_with("_indexes") || name.starts_with("pg_statio_") && name.ends_with("_indexes") {
                if t.view.as_ref().map_or(true,|v| v.materialized) {
                    for x in &t.indexes { self.stat_index_row(&mut rows,t,x); }
                }
            }
        }
        if name == "pg_constraint" { self.trigger_rows(&mut rows)?; }
        Ok(rows.rows)
    }
}

/// The `pg_attrdef` OID of a column's default.
pub(super) fn default_oid(table: u32,column: usize) -> u32 {
    table.wrapping_mul(1601).wrapping_add(u32::try_from(column).unwrap_or(0))
}

/// The array type of a relation's row type. Table oids are dense, so it is in
/// a range of its own. No value has that type.
pub(super) fn row_array(table: u32) -> u32 { table | 0x4000_0000 }

/// A relation's row type and its array type.
fn relation_types(db: &Engine,rows: &mut Rows,t: &Table) {
    let array = row_array(t.oid);
    let owner = id(db.owner_id(t.oid));
    rows.push(&[("oid",id(t.oid)),("typname",text(&t.name)),("typnamespace",id(t.schema)),
        ("typowner",owner.clone()),("typlen",I(-1)),("typtype",text("c")),("typcategory",text("C")),
        ("typisdefined",B(true)),("typdelim",text(",")),("typrelid",id(t.oid)),("typelem",id(0)),
        ("typarray",id(array)),("typalign",text("d")),("typstorage",text("x")),("typcollation",id(0)),
        ("typbasetype",id(0)),("typtypmod",I(-1)),("typndims",I(0))]);
    rows.push(&[("oid",id(array)),("typname",text(&format!("_{}",t.name))),("typnamespace",id(t.schema)),
        ("typowner",owner),("typlen",I(-1)),("typtype",text("b")),("typcategory",text("A")),("typisdefined",B(true)),
        ("typdelim",text(",")),("typrelid",id(0)),("typelem",id(t.oid)),("typarray",id(0)),("typalign",text("d")),
        ("typstorage",text("x")),("typcollation",id(0)),("typbasetype",id(0)),("typtypmod",I(-1)),("typndims",I(0))]);
}

impl Engine {
    fn named_rows(&self,rows: &mut Rows) {
        use named::Data;
        let name = rows.table.name.as_str();
        for (&oid,t) in &self.objects.types {
            let (kind,category,base,len,required,default) = match &t.kind {
                Data::Composite(fields) => {
                    if name == "pg_class" {
                        rows.push(&[("oid",id(oid)),("relname",text(&t.name)),("relnamespace",id(t.schema)),("relowner",id(self.owner_id(oid))),
                            ("relkind",text("c")),("reltype",id(oid)),("relam",id(0)),("relnatts",num(fields.len())),("relpersistence",text("p"))]);
                    }
                    if name == "pg_attribute" {
                        for (i,(field,ty)) in fields.iter().enumerate() {
                            attribute(self,rows,oid,i,&ColumnDef { collation:0,physical:Default::default(),generated:None, identity:None,small:false,domain:t.domains.get(i).copied().unwrap_or(0),name:field.clone(),ty:*ty,max_length:t.modifiers.get(i).copied().flatten(),
                                dimensions:u16::from(ty.element().is_some()),not_null:false,default:None },false,(0,true));
                        }
                    }
                    ("c","C",0,-1,false,N)
                }
                Data::Enum(labels) => {
                    if name == "pg_enum" {
                        for (i,label) in labels.iter().enumerate() {
                            rows.push(&[("oid",id(oid.wrapping_mul(65536).wrapping_add(i as u32))),("enumtypid",id(oid)),
                                ("enumsortorder",Value::Float4(i as f32 + 1.0)),("enumlabel",text(label))]);
                        }
                    }
                    ("e","E",0,4,false,N)
                }
                Data::Range(r) => {
                    if name == "pg_range" {
                        let [sub,multi,collation,class,canonical,diff] = self.range_row(oid,r);
                        rows.push(&[("rngtypid",id(oid)),("rngsubtype",id(sub)),("rngmultitypid",id(multi)),
                            ("rngcollation",id(collation)),("rngsubopc",id(class)),
                            ("rngcanonical",id(canonical)),("rngsubdiff",id(diff))]);
                    }
                    ("r","R",0,-1,false,N)
                }
                Data::Multirange(_) => ("m","R",0,-1,false,N),
                Data::Domain(d) => {
                    let over = if d.parent != 0 { d.parent } else { d.ty.oid() };
                    let default = d.default.as_ref().and_then(|e|stored(self,Place::Value(over),e,false)).map_or(N,|s|Value::Text(s.0));
                    if name == "domains" {
                        rows.push(&[("domain_catalog",text(&self.settings.database)),("domain_schema",text(self.space_name(t.schema))),
                            ("domain_name",text(&t.name)),("data_type",text(if matches!(d.ty,Type::Named(_)) {"USER-DEFINED"} else {d.ty.name()})),
                            ("domain_default",default.clone()),("udt_catalog",text(&self.settings.database)),("udt_schema",text("pg_catalog")),
                            ("udt_name",text(d.ty.internal_name())),("dtd_identifier",text("1"))]);
                    }
                    if name == "pg_constraint" {
                        for (i,(key,e)) in d.checks.iter().enumerate() {
                            rows.push(&[("oid",id(domain_check_oid(oid,i).unwrap_or(0))),("conname",text(key)),
                                ("connamespace",id(t.schema)),("contype",text("c")),("convalidated",B(true)),("conrelid",id(0)),
                                ("contypid",id(oid)),("conindid",id(0)),("conbin",stored(self,Place::Domain(over),e,false).map_or(N,|s|Value::Text(s.0)))]);
                        }
                    }
                    let base = over;
                    ("d",if d.ty.is_numeric() { "N" } else { "S" },base,i32::from(d.ty.size()),d.required,default)
                }
            };
            if name != "pg_type" { continue; }
            rows.push(&[("oid",id(oid)),("typname",text(&t.name)),("typnamespace",id(t.schema)),("typowner",id(self.owner_id(oid))),
                ("typacl",self.acl_value(oid,"type","").unwrap_or(N)),("typlen",I(len)),("typbyval",B(len==4)),("typtype",text(kind)),("typcategory",text(category)),("typisdefined",B(true)),
                ("typdelim",text(",")),("typrelid",id(if kind=="c" { oid } else { 0 })),("typelem",id(0)),
                ("typarray",id(oid.saturating_add(1))),("typalign",text("i")),("typstorage",text(if len>0 {"p"} else {"x"})),
                ("typcollation",id(self.type_collation(&t.kind))),("typbasetype",id(base)),("typnotnull",B(required)),("typdefault",default),
                ("typtypmod",I(-1)),("typndims",I(0))]);
            rows.push(&[("oid",id(oid.saturating_add(1))),("typname",text(&format!("_{}",t.name))),("typnamespace",id(t.schema)),
                ("typowner",id(self.owner_id(oid))),("typlen",I(-1)),("typtype",text("b")),("typcategory",text("A")),("typisdefined",B(true)),
                ("typdelim",text(",")),("typrelid",id(0)),("typelem",id(oid)),("typarray",id(0)),("typalign",text("i")),
                ("typstorage",text("x")),("typcollation",id(0)),("typbasetype",id(0)),("typtypmod",I(-1)),("typndims",I(0))]);
        }
    }
}
