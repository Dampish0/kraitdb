//! Virtual relations use the ordinary binder, joins, grouping and sorting.
//! Build only the requested relation, from the transaction's current definitions.
use super::*;
use index::{Index,Owner};
use Value::{Int4 as I, Bool as B, Null as N};

fn text(s: &str) -> Value { Value::Text(s.to_string()) }
fn id(n: u32) -> Value { Value::Int8(i64::from(n)) }
fn num(n: usize) -> Value { I(i32::try_from(n).unwrap_or(0)) }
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
                    24 if name != "typinput" && name != "typoutput" => Type::Int8,
                    1009 => Type::TextArray,
                    _ => parameter_type(int(wire)).unwrap_or(Type::Text),
                };
                columns.push(ColumnDef { name: name.to_string(),ty,max_length: None,not_null: false,default: None });
            }
        }
        let table = Table { name,oid,schema,columns,owner: "krait".to_string(),key_name: None,
            primary_key: Vec::new(), indexes: Vec::new(), comments: BTreeMap::new() };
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

struct Rows<'a> {
    table: &'a Table,
    rows: Vec<Row>,
}

impl Rows<'_> {
    /// Unknown optional metadata is NULL. Catalog flags default to false.
    fn push(&mut self,fields: &[(&str,Value)]) {
        self.rows.push(self.table.columns.iter().map(|c| {
            if let Some((_,v)) = fields.iter().find(|(k,_)| *k == c.name) { return v.clone(); }
            match c.ty { Type::Bool => B(false), _ => N }
        }).collect());
    }
}

pub(super) fn quote(s: &str) -> String {
    if s.as_bytes().first().map_or(false, |c| c.is_ascii_lowercase() || *c == b'_') &&
        s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_') &&
        !matches!(s,"user"|"table"|"select"|"from"|"where"|"order"|"group"|"index"|"constraint"|"primary"|"default"|"column"|"limit"|"null"|"check"|"unique"|"references"|"as"|"and"|"or"|"not"|"case"|"end") {
        return s.to_string();
    }
    format!("\"{}\"",s.replace('"',"\"\""))
}

pub(super) fn index_columns(t: &Table,x: &Index,order: bool) -> Vec<String> {
    x.keys.iter().zip(&x.spec.columns).filter_map(|(&k,col)| {
        let mut name = quote(&t.columns.get(k)?.name);
        if order {
            if col.desc { name.push_str(" DESC"); }
            if col.nulls_first != col.desc { name.push_str(if col.nulls_first { " NULLS FIRST" } else { " NULLS LAST" }); }
        }
        Some(name)
    }).collect()
}

pub(super) fn constraint(t: &Table,x: &Index) -> String {
    format!("{} ({})",if x.owner == Owner::Primary { "PRIMARY KEY" } else { "UNIQUE" },
        index_columns(t,x,false).join(", "))
}

pub(super) fn indexdef(db: &Engine,t: &Table,x: &Index,pretty: bool) -> String {
    let table = if pretty && db.visible(t.oid) { quote(&t.name) }
        else { format!("{}.{}",quote(db.space_name(t.schema)),quote(&t.name)) };
    format!("CREATE {}INDEX {} ON {} USING btree ({})",if x.spec.unique { "UNIQUE " } else { "" },
        quote(&x.spec.name),table,index_columns(t,x,true).join(", "))
}

/// Stored expressions have already passed the parser and catalog depth checks.
fn expression(e: &sql::Expr) -> Option<String> {
    use ExprKind::*;
    Some(match &e.kind {
        Null => "NULL".to_string(), Bool(b) => b.to_string(), Number(n) => n.clone(),
        String(s) => format!("'{}'",s.replace('\'',"''")),
        Binary {op,left,right} => format!("({} {} {})",expression(left)?,op.symbol(),expression(right)?),
        Cast {operand,type_name} => format!("{}::{}",expression(operand)?,type_name.name),
        Function {name,args,..} => {
            if name.starts_with("current_") { name.to_ascii_uppercase() }
            else {
                let args: Option<Vec<_>> = args.iter().map(expression).collect();
                format!("{}({})",name,args?.join(", "))
            }
        }
        _ => return None,
    })
}

pub(super) fn default_sql(c: &ColumnDef) -> Option<String> {
    let e = c.default.as_ref()?;
    let mut s = expression(e)?;
    if matches!(e.kind,ExprKind::String(_)) { s.push_str("::"); s.push_str(c.ty.name()); }
    Some(s)
}

fn row_type(relation: u32) -> u32 {
    if relation >= 16384 { return relation; }
    for line in metadata::COMPOSITES.lines() {
        let mut f = line.split('|');
        let oid = int(f.next().unwrap_or(""));
        if int(f.nth(1).unwrap_or("")) == relation { return oid; }
    }
    0
}

fn class(rows: &mut Rows,t: &Table,index: Option<&Index>) {
    let (oid,name,kind,n,am) = match index {
        Some(x) => (x.oid,x.spec.name.as_str(),"i",x.keys.len(),403),
        None => {
            let kind = layout(t.oid).map_or("r",|v| v.0);
            (t.oid,t.name.as_str(),kind,t.columns.len(),if kind == "r" { 2 } else { 0 })
        }
    };
    rows.push(&[("oid",id(oid)),("relname",text(name)),("relnamespace",id(t.schema)),("relkind",text(kind)),
        ("reltype",id(if kind == "i" { 0 } else { row_type(oid) })),("reloftype",id(0)),("relowner",id(10)),
        ("relam",id(am)),("relfilenode",id(oid)),("reltablespace",id(0)),("relpages",I(0)),
        ("reltuples",Value::Float8(-1.0)),("relallvisible",I(0)),("reltoastrelid",id(0)),
        ("relhasindex",B(index.is_none() && !t.indexes.is_empty())),("relpersistence",text("p")),
        ("relnatts",num(n)),("relchecks",I(0)),("relispopulated",B(true)),("relreplident",text(if kind=="r" {"d"} else {"n"})),
        ("relrewrite",id(0))]);
}

fn attribute(rows: &mut Rows,oid: u32,n: usize,c: &ColumnDef,index: bool) {
    let at = n.saturating_add(1);
    let (ty,len) = wire(oid,column_number(n)).unwrap_or((c.ty.oid(),c.ty.size()));
    let align = match len { 1 => "c", 2 => "s", 8 => "d", _ => "i" };
    let storage = if ty == 1700 { "m" } else if len < 0 { "x" } else { "p" };
    rows.push(&[("attrelid",id(oid)),("attname",text(&c.name)),("atttypid",id(ty)),("attnum",num(at)),
        ("attlen",I(i32::from(len))),("attcacheoff",I(-1)),("atttypmod",I(c.typmod())),("attndims",I(0)),
        ("attbyval",B(matches!(len,1|2|4|8))),("attalign",text(align)),("attstorage",text(storage)),
        ("attcompression",text("")),("attnotnull",B(!index && c.not_null)),("atthasdef",B(!index && c.default.is_some())),
        ("attidentity",text("")),("attgenerated",text("")),("attislocal",B(true)),("attinhcount",I(0)),
        ("attcollation",id(if c.ty.is_text() { 100 } else { 0 }))]);
}

fn indexes(db: &Engine,rows: &mut Rows,t: &Table,x: &Index) {
    let name = text(&x.spec.name);
    let keys: Vec<_> = x.keys.iter().map(|i| i.saturating_add(1).to_string()).collect();
    match rows.table.name.as_str() {
        "pg_class" => class(rows,t,Some(x)),
        "pg_attribute" => for (n,&k) in x.keys.iter().enumerate() {
            if let Some(c) = t.columns.get(k) { attribute(rows,x.oid,n,c,true); }
        }
        "pg_indexes" => rows.push(&[("schemaname",text(db.space_name(t.schema))),("tablename",text(&t.name)),
            ("indexname",name),("indexdef",text(&indexdef(db,t,x,false)))]),
        "pg_index" => {
            let opts: Vec<_> = x.spec.columns.iter().map(|c| (u8::from(c.desc)+2*u8::from(c.nulls_first)).to_string()).collect();
            rows.push(&[("indexrelid",id(x.oid)),("indrelid",id(t.oid)),("indnatts",num(keys.len())),
                ("indnkeyatts",num(keys.len())),("indisunique",B(x.spec.unique)),("indisprimary",B(x.owner==Owner::Primary)),
                ("indimmediate",B(true)),("indisvalid",B(true)),("indisready",B(true)),("indislive",B(true)),
                ("indkey",text(&keys.join(" "))),("indoption",text(&opts.join(" ")))]);
        }
        "pg_constraint" if x.owner != Owner::None => rows.push(&[("oid",id(x.oid)),("conname",name),
            ("connamespace",id(t.schema)),("contype",text(if x.owner==Owner::Primary { "p" } else { "u" })),
            ("convalidated",B(true)),("conrelid",id(t.oid)),("contypid",id(0)),("conindid",id(x.oid)),
            ("conparentid",id(0)),("confrelid",id(0)),("conislocal",B(true)),("coninhcount",I(0)),
            ("connoinherit",B(true)),("conkey",text(&format!("{{{}}}",keys.join(","))))]),
        _ => {}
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

fn procs(rows: &mut Rows) {
    for line in metadata::PROCS.lines() {
        let f: Vec<_> = line.split('|').collect();
        if let [oid,name,args,ret,kind,vol,strict,set,src] = f.as_slice() {
            rows.push(&[("oid",id(int(oid))),("proname",text(name)),("pronamespace",id(11)),("proowner",id(10)),
                ("proargtypes",text(args)),("pronargs",num(args.split_whitespace().count())),("prorettype",id(int(ret))),
                ("prokind",text(kind)),("provolatile",text(vol)),("proisstrict",B(*strict=="t")),("proretset",B(*set=="t")),
                ("prosrc",text(src)),("prolang",id(12)),("provariadic",id(0)),("pronargdefaults",I(0))]);
        }
    }
}

fn columns(rows: &mut Rows,t: &Table,base: &[(&str,Value)]) {
    for (n,c) in t.columns.iter().enumerate() {
        let (precision,scale,radix) = match c.ty {
            Type::Int4 => (I(32),I(0),I(2)), Type::Int8 => (I(64),I(0),I(2)),
            Type::Float8 => (I(53),N,I(2)),
            Type::Numeric => match c.max_length {
                Some(raw) => { let (p,s) = bind::precision(raw); (I(p),I(s),I(10)) }
                None => (N,N,I(10)),
            }
            _ => (N,N,N),
        };
        let len = if c.ty.is_text() { c.max_length } else { None };
        let mut fields = base.to_vec();
        fields.extend([
            ("column_name",text(&c.name)),("ordinal_position",num(n.saturating_add(1))),
            ("column_default",default_sql(c).map(Value::Text).unwrap_or(N)),("is_nullable",yn(!c.not_null)),
            ("data_type",text(c.ty.name())),("udt_name",text(c.ty.internal_name())),("udt_schema",text("pg_catalog")),
            ("character_maximum_length",len.map(num).unwrap_or(N)),
            ("character_octet_length",len.and_then(|n| n.checked_mul(4)).map(num).unwrap_or(N)),
            ("numeric_precision",precision),("numeric_scale",scale),("numeric_precision_radix",radix),
            ("is_identity",yn(false)),("is_generated",text("NEVER")),("is_updatable",yn(true)),
            ("is_self_referencing",yn(false)),("dtd_identifier",text(&n.saturating_add(1).to_string()))]);
        rows.push(&fields);
    }
}

fn information(db: &Engine,rows: &mut Rows,t: &Table) {
    let schema = db.space_name(t.schema);
    let database = &db.settings.database;
    let base = [("table_catalog",text(database)),("table_schema",text(schema)),("table_name",text(&t.name)),
        ("udt_catalog",text(database)),("constraint_catalog",text(database)),("constraint_schema",text(schema)),
        ("is_deferrable",yn(false)),("initially_deferred",yn(false)),("enforced",yn(true))];
    let name = rows.table.name.as_str();
    match name {
        "tables" => {
            let mut fields = base.to_vec();
            fields.extend([("table_type",text("BASE TABLE")),("is_insertable_into",yn(true)),("is_typed",yn(false))]);
            rows.push(&fields);
        }
        "columns" => columns(rows,t,&base),
        "role_table_grants"|"column_privileges" => {
            for privilege in ["SELECT","INSERT","UPDATE","REFERENCES","DELETE","TRIGGER","TRUNCATE"] {
                let mut fields = base.to_vec();
                fields.extend([("grantee",text(&t.owner)),("grantor",text(&t.owner)),("privilege_type",text(privilege)),("is_grantable",yn(true))]);
                if name == "role_table_grants" { rows.push(&fields); }
                else if matches!(privilege,"SELECT"|"INSERT"|"UPDATE"|"REFERENCES") {
                    for c in &t.columns {
                        fields.push(("column_name",text(&c.name)));
                        rows.push(&fields);
                        fields.pop();
                    }
                }
            }
        }
        "table_constraints"|"key_column_usage"|"constraint_column_usage"|"constraint_table_usage" => {
            if name == "table_constraints" {
                for (i,c) in t.columns.iter().enumerate() {
                    if c.not_null {
                        let mut fields = base.to_vec();
                        fields.push(("constraint_type",text("CHECK")));
                        fields.push(("constraint_name",text(&format!("{}_{}_{}_not_null",t.schema,t.oid,i.saturating_add(1)))));
                        rows.push(&fields);
                    }
                }
            }
            for x in t.indexes.iter().filter(|x| x.owner != Owner::None) {
                let mut fields = base.to_vec();
                fields.push(("constraint_name",text(&x.spec.name)));
                fields.push(("constraint_type",text(if x.owner == Owner::Primary { "PRIMARY KEY" } else { "UNIQUE" })));
                if matches!(name,"table_constraints"|"constraint_table_usage") { rows.push(&fields); }
                else {
                    for (n,&i) in x.keys.iter().enumerate() {
                        if let Some(c) = t.columns.get(i) {
                            let mut f = fields.clone();
                            f.push(("column_name",text(&c.name)));
                            f.push(("ordinal_position",num(n.saturating_add(1))));
                            rows.push(&f);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

impl Engine {
    pub(super) fn system_rows(&self,table: &Table) -> Result<Vec<Row>,SqlError> {
        let mut rows = Rows { table,rows: Vec::new() };
        let name = table.name.as_str();
        let db = &self.settings.database;
        let user = &self.settings.user;
        match name {
            "pg_type" => type_rows(&mut rows),
            "pg_proc" => procs(&mut rows),
            "pg_am" => for (oid,am,kind) in [(2,"heap","t"),(403,"btree","i")] {
                rows.push(&[("oid",id(oid)),("amname",text(am)),("amtype",text(kind))]);
            }
            "pg_collation" => for (oid,coll) in [(100,"default"),(950,"C")] {
                rows.push(&[("oid",id(oid)),("collname",text(coll)),("collnamespace",id(11)),("collowner",id(10)),
                    ("collprovider",text(if oid==100 {"d"} else {"c"})),("collisdeterministic",B(true)),("collencoding",I(-1))]);
            }
            "pg_roles"|"pg_authid" => {
                rows.push(&[("oid",id(6171)),("rolname",text("pg_database_owner")),("rolinherit",B(true)),
                    ("rolcanlogin",B(false)),("rolconnlimit",I(-1))]);
                let admin = B(self.admin);
                rows.push(&[("oid",id(10)),("rolname",text(user)),("rolsuper",admin.clone()),("rolinherit",B(true)),
                    ("rolcreatedb",admin.clone()),("rolcreaterole",admin.clone()),("rolreplication",admin.clone()),
                    ("rolbypassrls",admin),("rolcanlogin",B(true)),("rolconnlimit",I(-1))]);
            }
            "pg_database" => rows.push(&[("oid",id(16384)),("datname",text(db)),("datdba",id(10)),("encoding",I(6)),
                ("datlocprovider",text("c")),("datallowconn",B(true)),("datconnlimit",I(-1)),("dattablespace",id(1663)),
                ("datcollate",text("C")),("datctype",text("C"))]),
            "pg_stat_activity" => rows.push(&[("pid",I(self.settings.pid as i32)),("datid",id(16384)),("datname",text(db)),
                ("usesysid",id(10)),("usename",text(user)),("state",text("active")),("backend_type",text("client backend")),
                ("application_name",self.settings.values.get("application_name").cloned().map(Value::Text).unwrap_or(N))]),
            "pg_settings" => for (k,v) in self.settings.values.iter() {
                rows.push(&[("name",text(k)),("setting",text(v)),("context",text("user")),("vartype",text("string"))]);
            }
            "enabled_roles" => rows.push(&[("role_name",text(user))]),
            "character_sets" => rows.push(&[("character_set_name",text("UTF8")),("character_repertoire",text("UCS")),
                ("form_of_use",text("UTF8")),("default_collate_catalog",text(db)),("default_collate_schema",text("pg_catalog")),
                ("default_collate_name",text("C"))]),
            "pg_init_privs" if self.spaces.contains_key(&2200) => {
                rows.push(&[("objoid",id(2200)),("classoid",id(2615)),("objsubid",I(0)),
                    ("privtype",text("i")),("initprivs",text(PUBLIC_ACL))]);
            }
            "schemata"|"pg_namespace" => for (&oid,s) in &self.spaces {
                rows.push(&[("oid",id(oid)),("nspname",text(&s.name)),
                    ("nspacl",if oid==2200 { text(PUBLIC_ACL) } else { N }),("nspowner",id(if s.owner=="pg_database_owner" {6171} else {10})),
                    ("catalog_name",text(db)),("schema_name",text(&s.name)),("schema_owner",text(&s.owner))]);
            }
            _ => {}
        }
        if name == "pg_description" {
            for (&oid,s) in &self.spaces {
                if !s.comment.is_empty() {
                    rows.push(&[("objoid",id(oid)),("classoid",id(2615)),("objsubid",I(0)),("description",text(&s.comment))]);
                }
            }
        }
        if name == "pg_class" {
            for t in self.virtuals.values() { class(&mut rows,t,None); }
        } else if name == "pg_attribute" {
            for t in self.virtuals.values() {
                self.check_cancel()?;
                for (n,c) in t.columns.iter().enumerate() { attribute(&mut rows,t.oid,n,c,false); }
            }
        }
        for t in self.tables.values() {
            self.check_cancel()?;
            match name {
                "pg_class" => class(&mut rows,t,None),
                "pg_attribute" => for (n,c) in t.columns.iter().enumerate() { attribute(&mut rows,t.oid,n,c,false); }
                "pg_attrdef" => for (n,c) in t.columns.iter().enumerate() {
                    if let Some(expr) = default_sql(c) {
                        let oid = t.oid.wrapping_mul(1601).wrapping_add(n as u32);
                        rows.push(&[("oid",id(oid)),("adrelid",id(t.oid)),("adnum",num(n.saturating_add(1))),("adbin",text(&expr))]);
                    }
                }
                "pg_description" => for ((oid,n),comment) in &t.comments {
                    rows.push(&[("objoid",id(*oid)),("classoid",id(1259)),("objsubid",num(*n)),("description",text(comment))]);
                }
                "pg_tables" => rows.push(&[("schemaname",text(self.space_name(t.schema))),("tablename",text(&t.name)),
                    ("tableowner",text(&t.owner)),("hasindexes",B(!t.indexes.is_empty()))]),
                _ if table.schema == 13317 => information(self,&mut rows,t),
                _ => {}
            }
            if matches!(name,"pg_class"|"pg_attribute"|"pg_indexes"|"pg_index"|"pg_constraint") {
                for x in &t.indexes { indexes(self,&mut rows,t,x); }
            }
        }
        Ok(rows.rows)
    }
}
