//! Rows of pg_class, pg_attribute, pg_index, pg_constraint and the information schema, for each relation.

use super::*;

pub(crate) fn row_type(relation: u32) -> u32 {
    if relation >= 16384 { return relation; }
    for line in metadata::COMPOSITES.lines() {
        let mut f = line.split('|');
        let oid = int(f.next().unwrap_or(""));
        if int(f.nth(1).unwrap_or("")) == relation { return oid; }
    }
    0
}

/// PostgreSQL implements both sides of an FK with internal triggers.
/// psql and pg_dump use this flag to decide whether to query constraints.
pub(crate) fn has_triggers(db:&Engine,t:&Table) -> bool {
    // A partition has a copy of the row triggers above it.
    let above: Vec<u32> = db.above(t).into_iter().map(|t| t.oid).collect();
    db.objects.triggers.values().any(|(tr,_)| tr.table_oid==t.oid || tr.row && above.contains(&tr.table_oid)) ||
        t.rules.iter().any(|r| matches!(r.test,constraints::Test::Foreign(_))) ||
        std::iter::once(t).chain(db.above(t)).any(|t| !db.incoming(&t.key()).is_empty())
}

pub(crate) fn class(db: &Engine,rows: &mut Rows,t: &Table,index: Option<&Index>) {
    let (oid,name,kind,n,am) = match index {
        Some(x) => (x.oid,x.spec.name.as_str(),if t.part.key.is_some() {"I"} else {"i"},x.keys.len().saturating_add(x.extra.include.len()),
            x.extra.access.as_ref().map_or(403,|a| a.method.oid())),
        None => {
            let kind = match &t.view {
                Some(v) if v.materialized => "m",
                Some(_) => "v",
                None if t.part.key.is_some() => "p",
                None => layout(t.oid).map_or("r",|v| v.0),
            };
            let method = match kind { "r" | "m" => db.table_method(t.oid), "p" => db.named_method(t.oid), _ => 0 };
            (t.oid,t.name.as_str(),kind,t.columns.len(),method)
        }
    };
    // ANALYZE and VACUUM leave the row count; an index shares its table's count.
    let (pages,tuples) = match db.objects.statistics.relations.get(&t.oid).or_else(|| db.temporary.stats.relations.get(&t.oid)) {
        Some(s) if matches!(kind,"r"|"i"|"m") => (if kind=="i" { s.relpages.min(1) } else { s.relpages },f64::from(s.reltuples)),
        _ => (0,-1.0),
    };
    let parent = index.map_or(t.part.parent.is_some(),|x| x.extra.parent.is_some());
    let bound = match (&t.part.parent,index) { (Some((_,span)),None) => text(&partitions::span_text(db,span)), _ => N };
    rows.push(&[("oid",id(oid)),("relname",text(name)),("relnamespace",id(t.schema)),("relkind",text(kind)),
        ("relispartition",B(parent)),("relpartbound",bound),("relhassubclass",B(index.is_none() && t.part.heirs || t.part.key.is_some() && !db.partitions(t).is_empty())),
        ("reltype",id(if kind == "i" { 0 } else { row_type(oid) })),("reloftype",id(db.type_of_table(oid))),("relowner",id(db.owner_id(t.oid))),
        ("reloptions",parameters::relation(t,index)),
        ("relreplident",text(if index.is_some() || t.oid < 16384 || t.view.as_ref().map_or(false,|v| !v.materialized) { "n" } else { t.settings.replica.code() })),
        ("relacl",db.acl_value(oid,"table","").unwrap_or(N)),
        ("relrowsecurity",B(db.sec().acls.get(&oid).map_or(false,|a|a.enabled))),
        ("relforcerowsecurity",B(db.sec().acls.get(&oid).map_or(false,|a|a.force))),
        ("relam",id(am)),("relfilenode",id(oid)),("reltablespace",id(0)),("relpages",I(pages)),
        ("reltuples",Value::Float8(tuples)),("relallvisible",I(0)),("reltoastrelid",id(0)),
        ("relhasindex",B(index.is_none() && !t.indexes.is_empty())),("relpersistence",text(if t.schema == temporary::TEMP { "t" } else if t.unlogged { "u" } else { "p" })),
        ("relnatts",num(n)),("relchecks",num(if index.is_some() {0} else {t.rules.iter().filter(|r| matches!(r.test,constraints::Test::Check(_))).count()})),("relispopulated",B(t.view.as_ref().map_or(true,|v| v.populated))),("relhasrules",B(t.view.is_some() || index.is_none() && db.objects.rules.list.values().any(|r| r.rel == t.oid))),("relreplident",text(if matches!(kind,"r"|"m"|"p") {"d"} else {"n"})),
        ("relhastriggers",B(index.is_none() && oid>=16384 && has_triggers(db,t))),("relrewrite",id(0))]);
}

/// The type of a column as declared: a domain or an array of one, if so.
pub(crate) fn declared_type(db: &Engine,c: &ColumnDef) -> u32 { declared(db,c.ty,c.domain) }

/// The OID of a type or, if it is written as one, of the domain or its array.
pub(crate) fn declared(db: &Engine,ty: Type,domain: u32) -> u32 {
    if domain == 0 { return ty.oid(); }
    if builtin_domains::is(domain) { return builtin_domains::wire_oid(domain,ty.element().is_some()); }
    let array = ty.element().is_some() && db.domain_chain(domain).first().map_or(false,|(_,_,d)| d.ty.element().is_none());
    domain.saturating_add(u32::from(array))
}

pub(crate) fn attribute(db: &Engine,rows: &mut Rows,oid: u32,n: usize,c: &ColumnDef,index: bool,lineage: (usize,bool)) {
    let at = n.saturating_add(1);
    let (ty,len) = wire(oid,column_number(n)).unwrap_or_else(|| {
        let ty = declared_type(db,c);
        (ty,if builtin_domains::is_wire(ty) { builtin_domains::size(ty) } else { c.ty.size() })
    });
    let len = if matches!(db.objects.types.get(&ty).map(|t| &t.kind),Some(named::Data::Enum(_))) { 4 } else { len };
    let align = match len { 1 => "c", 2 => "s", 8 => "d", _ => "i" };
    let storage = match c.physical.storage {
        b'p' => "p", b'e' => "e", b'x' => "x", b'm' => "m",
        _ => if matches!(ty,650|869|1700) { "m" } else if len < 0 { "x" } else { "p" },
    };
    rows.push(&[("attrelid",id(oid)),("attacl",db.acl_value(oid,"table",&c.name).unwrap_or(N)),("attname",text(&c.name)),("atttypid",id(ty)),("attnum",num(at)),
        ("attlen",I(i32::from(len))),("attcacheoff",I(-1)),("atttypmod",I(c.typmod())),("attndims",I(i32::from(c.dimensions))),
        ("attbyval",B(matches!(len,1|2|4|8))),("attalign",text(align)),("attstorage",text(storage)),
        ("attcompression",text(match c.physical.compression { b'p' => "p", b'l' => "l", _ => "" })),("attoptions",parameters::shown(&c.physical.options)),("attnotnull",B(!index && c.not_null)),("atthasdef",B(!index && (c.default.is_some() || c.generated.is_some()) && c.identity.is_none())),
        ("attidentity",text(match (index,c.identity) { (false,Some(true))=>"a",(false,Some(false))=>"d",_=>"" })),("attgenerated",text(if !index && c.generated.is_some() {"s"} else {""})),("attislocal",B(lineage.1)),("attinhcount",num(lineage.0)),
        ("attcollation",id(if c.collation != 0 { c.collation } else if c.ty.is_text() { 100 } else { 0 }))]);
}

/// PostgreSQL 17 default B-tree operator classes, including the shared
/// array, range and multirange classes rather than one per concrete type.
pub(crate) fn opclass(ty:Type) -> u32 {
    if ty.element().is_some() { return 10000; }
    if ty.multi() { return 10080; }
    if ty.family().is_some() { return 10076; }
    match ty.oid() {
        16=>10003,17=>10006,20=>3124,21=>1979,23=>1978,25|1043=>3126,
        700=>10012,701=>3123,774=>10026,829=>10024,650|869=>10015,
        1042=>10004,1082=>3122,1083=>10038,1114=>3128,1184=>3127,
        1186=>10022,1266=>10041,1700=>3125,2950=>10065,3802=>10088,
        _=>0,
    }
}

/// indcollation of an index's `n`th key: the one written for the key, else
/// that of its column.
pub(crate) fn key_collation(t: &Table,x: &Index,n: usize,ty: Type) -> u32 {
    let own = x.extra.collations.get(&n).copied()
        .or_else(|| x.keys.get(n).and_then(|&i| t.columns.get(i)).map(|c| c.collation).filter(|&c| c != 0));
    own.unwrap_or(if ty.is_text() { 100 } else { 0 })
}

pub(crate) fn indexes(db: &Engine,rows: &mut Rows,t: &Table,x: &Index) {
    let name = text(&x.spec.name);
    let keys: Vec<_> = x.keys.iter().chain(&x.extra.include).map(|&i| if i==index::EXPR {"0".to_string()} else {i.saturating_add(1).to_string()}).collect();
    let opts = &x.extra.options;
    match rows.table.name.as_str() {
        "pg_class" => class(db,rows,t,Some(x)),
        "pg_attribute" => for ((n,&k),name) in x.keys.iter().chain(&x.extra.include).enumerate()
                .zip(db.key_names(t,&x.keys,&x.extra)) {
            let mut column = match (t.columns.get(k),x.extra.expressions.get(&n)) {
                (Some(c),_) => c.clone(),
                (None,Some((_,b))) => ColumnDef {collation:0,physical:Default::default(),generated:None,identity:None,small:false,domain:0,name:String::new(),ty:b.ty,
                    dimensions:0,max_length:None,not_null:false,default:None},
                _ => continue,
            };
            column.name = name;
            attribute(db,rows,x.oid,n,&column,true,(0,true));
        }
        "pg_indexes" => rows.push(&[("schemaname",text(db.space_name(t.schema))),("tablename",text(&t.name)),
            ("indexname",name),("indexdef",text(&indexdef(db,t,x,false)))]),
        "pg_index" => {
            let exprs:Vec<_> = x.extra.expressions.values().filter_map(|(e,_)|part(db,t,e)).collect();
            let (opts,classes,collations): (Vec<_>,Vec<_>,Vec<_>) = match &x.extra.access {
                Some(a) => (x.keys.iter().map(|_| "0".to_string()).collect(),a.classes.iter().map(u32::to_string).collect(),
                    methods::types(t,x).iter().enumerate().map(|(n,ty)| key_collation(t,x,n,*ty).to_string()).collect()),
                None => (x.spec.columns.iter().map(|c| (u8::from(c.desc)+2*u8::from(c.nulls_first)).to_string()).collect(),
                    x.spec.columns.iter().enumerate()
                        .map(|(n,c)| x.extra.classes.get(&n).copied().unwrap_or_else(|| opclass(c.ty)).to_string()).collect(),
                    x.spec.columns.iter().enumerate().map(|(n,c)| key_collation(t,x,n,c.ty).to_string()).collect()),
            };
            rows.push(&[("indexrelid",id(x.oid)),("indrelid",id(t.oid)),("indnatts",num(keys.len())),
                ("indnkeyatts",num(x.keys.len())),("indisunique",B(x.declared_unique() && !x.extra.options.exclude)),
                ("indexprs",if exprs.is_empty() {N} else {text(&exprs.join(", "))}),
                ("indpred",x.extra.predicate.as_ref().and_then(|(e,_)|part(db,t,e)).map_or(N,Value::Text)),
                ("indnullsnotdistinct",B(x.extra.options.nulls_equal)),("indisclustered",B(x.extra.clustered)),("indisreplident",B(x.extra.replica)),("indisexclusion",B(x.extra.options.exclude)),("indisprimary",B(x.owner==Owner::Primary)),
                ("indimmediate",B(x.extra.options.mode.is_none())),("indisvalid",B(!x.extra.invalid && db.index_whole(t,x))),("indisready",B(!x.extra.invalid)),("indislive",B(true)),
                ("indkey",vector(Type::Int2,&keys.join(" "))),("indoption",vector(Type::Int2,&opts.join(" "))),
                ("indclass",vector(Type::Int8,&classes.join(" "))),
                ("indcollation",vector(Type::Int8,&collations.join(" ")))]);
        }
        "pg_constraint" if x.owner != Owner::None => rows.push(&[("oid",id(x.oid)),("conname",name),
            ("connamespace",id(t.schema)),("contype",text(if opts.exclude {"x"} else if x.owner==Owner::Primary { "p" } else { "u" })),
            ("condeferrable",B(opts.mode.is_some())),("condeferred",B(opts.mode==Some(true))),
            ("convalidated",B(true)),("conrelid",id(t.oid)),("contypid",id(0)),("conindid",id(x.oid)),
            ("conparentid",id(db.up(x.oid).unwrap_or(0))),("confrelid",id(0)),("conislocal",B(x.extra.parent.is_none())),("coninhcount",I(i32::from(x.extra.parent.is_some()))),
            ("confupdtype",text(" ")),("confdeltype",text(" ")),("confmatchtype",text(" ")),
            ("connoinherit",B(x.extra.parent.is_none())),("conkey",text(&format!("{{{}}}",keys.get(..x.keys.len()).unwrap_or(&keys).join(",")))),
            ("conexclop",if opts.exclude { text(&methods::exclusion_operators(t,x)) } else { N })]),
        _ => {}
    }
}

/// Whether an extension adds the type.
fn added(ty: Type) -> bool { matches!(ty,Type::Citext | Type::Hstore) || crate::ltree_ext::owns(ty) }

/// The schema and name of the user's type that `information_schema` reports
/// for a column: an enum's, a composite's or a range's, also under a domain,
/// and for an array the element's.
fn own_type(db: &Engine,c: &ColumnDef) -> Option<(String,String)> {
    let oid = declared_type(db,c);
    let array = c.ty.element().is_some();
    let mut found = if array { db.objects.types.get(&types::element_oid(oid)).or_else(|| db.objects.types.get(&oid)) }
        else { db.objects.types.get(&oid) }?;
    // A domain reports its base type, an array of domains the domain.
    if let (false,named::Data::Domain(d)) = (array,&found.kind) {
        let Type::Named(base) = d.ty else { return None; };
        found = db.objects.types.get(&base)?;
    }
    Some((db.space_name(found.schema).to_string(),found.name.clone()))
}

pub(crate) fn columns(db:&Engine,rows: &mut Rows,t: &Table,base: &[(&str,Value)]) {
    let updatable = t.view.as_ref().map(|_| db.updatable(t,false,16).1);
    for (n,c) in t.columns.iter().enumerate() {
        let (precision,scale,radix) = match c.ty {
            Type::Int2 => (I(16),I(0),I(2)), Type::Float4 => (I(24),N,I(2)),
            Type::Int4 => (I(32),I(0),I(2)), Type::Int8 => (I(64),I(0),I(2)),
            Type::Float8 => (I(53),N,I(2)),
            Type::Numeric => match c.max_length {
                Some(raw) => { let (p,s) = bind::precision(raw); (I(p),I(s),I(10)) }
                None => (N,N,I(10)),
            }
            _ => (N,N,N),
        };
        let typmod = c.typmod();
        let (seconds,interval_type) = match c.ty {
            t if bind::timed(t) => (I(if typmod < 0 { 6 } else { typmod }),N),
            Type::Interval => {
                let p = if typmod < 0 { types::INTERVAL_ANY_PRECISION } else { typmod & types::INTERVAL_ANY_PRECISION };
                let mut words = if typmod < 0 { String::new() } else { types::interval_fields(typmod).to_ascii_uppercase() };
                if !words.is_empty() && p != types::INTERVAL_ANY_PRECISION { words = format!("{}({})",words,p); }
                (I(if p == types::INTERVAL_ANY_PRECISION { 6 } else { p }), if words.is_empty() { N } else { text(&words) })
            }
            Type::Date => (I(0),N),
            _ => (N,N),
        };
        let own = own_type(db,c);
        let len = if c.ty.is_text() || c.ty.is_bits() { c.max_length } else { None };
        let mut fields = base.to_vec();
        if let Some(always) = c.identity {
            fields.push(("identity_generation",text(if always {"ALWAYS"} else {"BY DEFAULT"})));
            if let Some(s) = db.owned_sequences(&t.key(),Some(&c.name)).first() {
                fields.extend([("identity_start",text(&s.start.to_string())),("identity_increment",text(&s.step.to_string())),
                    ("identity_maximum",text(&s.max.to_string())),("identity_minimum",text(&s.min.to_string())),("identity_cycle",yn(s.cycle))]);
            }
        }
        if let Some((space,name)) = db.collation_name(c.collation) {
            fields.extend([("collation_catalog",text(&db.settings.database)),("collation_schema",text(&space)),("collation_name",text(&name))]);
        }
        fields.extend([
            ("column_name",text(&c.name)),("ordinal_position",num(n.saturating_add(1))),
            ("column_default",default_sql(db,t,n,c,false).map(Value::Text).unwrap_or(N)),("is_nullable",yn(!c.not_null)),
            ("data_type",text(if c.ty.element().is_some() {"ARRAY"} else if added(c.ty) || own.is_some() {"USER-DEFINED"}
                else {builtin_domains::label(c.domain).unwrap_or_else(|| c.ty.name())})),
            ("udt_name",text(&own.as_ref().map(|u| u.1.clone()).or_else(|| builtin_domains::label(c.domain).map(str::to_string))
                .map_or_else(|| c.ty.internal_name().to_string(),|n| if c.ty.element().is_some() { format!("_{}",n) } else { n }))),
            ("udt_schema",text(own.as_ref().map_or(if added(c.ty.element().unwrap_or(c.ty)) {"public"} else {"pg_catalog"},|u| u.0.as_str()))),
            ("datetime_precision",seconds),("interval_type",interval_type),
            ("character_maximum_length",len.map(num).unwrap_or(N)),
            ("character_octet_length",len.filter(|_| c.ty.is_text()).and_then(|n| n.checked_mul(4)).map(num).unwrap_or(N)),
            ("numeric_precision",precision),("numeric_scale",scale),("numeric_precision_radix",radix),
            ("is_identity",yn(c.identity.is_some())),("is_generated",text(if c.generated.is_some() {"ALWAYS"} else {"NEVER"})),
            ("generation_expression",generated(db,t,c).map_or(N,Value::Text)),("is_updatable",yn(updatable.as_ref().map_or(true,|u| u.contains(&n)))),
            ("is_self_referencing",yn(false)),("dtd_identifier",text(&n.saturating_add(1).to_string()))]);
        rows.push(&fields);
    }
}

pub(crate) fn information(db: &Engine,rows: &mut Rows,t: &Table) {
    let schema = db.space_name(t.schema);
    let database = &db.settings.database;
    let base = [("table_catalog",text(database)),("table_schema",text(schema)),("table_name",text(&t.name)),
        ("udt_catalog",text(database)),("constraint_catalog",text(database)),("constraint_schema",text(schema)),
        ("is_deferrable",yn(false)),("initially_deferred",yn(false)),("enforced",yn(true))];
    let name = rows.table.name.as_str();
    match name {
        "views" if t.kind() == "view" => {
            if let Some(v) = &t.view {
                let mut fields = base.to_vec();
                let events = db.updatable(t,false,16).0;
                let triggered = |op: &str| yn(db.objects.triggers.values().any(|(tr,_)| tr.table_oid==t.oid && tr.instead && tr.events.iter().any(|e| e == op)));
                fields.extend([("view_definition",text(&db.view_sql(t,false))),("check_option",text(if v.check.is_empty() { "NONE" } else { &v.check })),
                    ("is_updatable",yn(events & 20 == 20)),("is_insertable_into",yn(events & 8 == 8)),("is_trigger_insertable_into",triggered("INSERT")),
                    ("is_trigger_updatable",triggered("UPDATE")),("is_trigger_deletable",triggered("DELETE"))]);
                rows.push(&fields);
            }
        }
        "tables" if t.kind() != "materialized view" => {
            let mut fields = base.to_vec();
            fields.extend([("table_type",text(if t.view.is_some() { "VIEW" } else if t.schema == temporary::TEMP { "LOCAL TEMPORARY" } else { "BASE TABLE" })),("is_insertable_into",yn(t.view.is_none() || db.updatable(t,false,16).0 & 8 == 8)),("is_typed",yn(false))]);
            rows.push(&fields);
        }
        "columns" if t.kind() != "materialized view" => columns(db,rows,t,&base),
        "role_table_grants"|"column_privileges"|"table_privileges" if t.kind() != "materialized view" => {
            let a=db.acl(t.oid,"table");
            let mut seen=BTreeSet::new();
            for g in &a.items {
                if name=="role_table_grants" && g.to==0 { continue; }
                if g.to!=0 && !db.sec().has(db.uid(),g.to,"usage") && !db.sec().has(db.uid(),g.by,"usage") { continue; }
                if g.right=="maintain" { continue; }
                let mut fields=base.to_vec();
                fields.extend([("grantor",text(db.sec().name(g.by))),("grantee",text(db.sec().name(g.to))),
                    ("privilege_type",text(&g.right.to_ascii_uppercase())),("with_hierarchy",yn(g.right=="select")),
                    ("is_grantable",yn(g.option || db.sec().has(g.to,a.owner,"usage")))]);
                if name!="column_privileges" {
                    if g.column.is_empty() { rows.push(&fields); }
                } else if grants::rights("column").contains(&g.right.as_str()) {
                    for c in &t.columns {
                        if !g.column.is_empty() && c.name!=g.column { continue; }
                        if !seen.insert((g.by,g.to,g.right.clone(),c.name.clone())) { continue; }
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
            for x in t.indexes.iter().filter(|x| x.owner != Owner::None && !x.extra.options.exclude) {
                let mut fields = base.to_vec();
                fields.retain(|(n,_)| !matches!(*n,"is_deferrable"|"initially_deferred"));
                fields.push(("is_deferrable",yn(x.extra.options.mode.is_some())));
                fields.push(("initially_deferred",yn(x.extra.options.mode==Some(true))));
                if x.owner==Owner::Unique { fields.push(("nulls_distinct",yn(!x.extra.options.nulls_equal))); }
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

/// Sequence counters are separate from transactional table rows. Read the
/// durable reservation only when a view actually displays its value.
pub(crate) fn sequence_rows(db:&Engine, rows:&mut Rows, s:&sequence::Sequence) -> Result<(),SqlError> {
    use Value::Int8 as L;
    let schema = db.space_name(s.schema);
    let ty = match s.width { 2=>Type::Int2,4=>Type::Int4,_=>Type::Int8 };
    let owner = s.owner.as_ref().and_then(|(key,col)| {
        let t = db.tables.get(key)?;
        let i = t.column_index(col)?;
        Some((t,i,t.columns.get(i)?.identity.is_some()))
    });
    match rows.table.name.as_str() {
        "pg_class" => rows.push(&[("oid",id(s.id)),("relname",text(&s.name)),("relnamespace",id(s.schema)),
            ("relkind",text("S")),("reltype",id(0)),("reloftype",id(0)),("relowner",id(db.owner_id(s.id))),("relacl",db.acl_value(s.id,"sequence","")?),("relam",id(0)),
            ("relfilenode",id(s.heap)),("reltablespace",id(0)),("relpages",I(1)),("reltuples",Value::Float8(1.0)),
            ("relallvisible",I(0)),("reltoastrelid",id(0)),("relpersistence",text(if s.schema==temporary::TEMP {"t"} else if owner.map_or(false,|(t,..)| t.unlogged) {"u"} else {"p"})),("relnatts",I(3)),
            ("relchecks",I(0)),("relispopulated",B(true)),("relreplident",text("n")),("relrewrite",id(0))]),
        "pg_sequence" => rows.push(&[("seqrelid",id(s.id)),("seqtypid",id(ty.oid())),("seqstart",L(s.start)),
            ("seqincrement",L(s.step)),("seqmax",L(s.max)),("seqmin",L(s.min)),("seqcache",L(s.cache)),("seqcycle",B(s.cycle))]),
        "pg_sequences" => {
            let (last,called) = s.state(&db.tx()?)?;
            rows.push(&[("schemaname",text(schema)),("sequencename",text(&s.name)),("sequenceowner",text(db.sec().name(db.owner_id(s.id)))),
                ("data_type",id(ty.oid())),("start_value",L(s.start)),("min_value",L(s.min)),("max_value",L(s.max)),
                ("increment_by",L(s.step)),("cycle",B(s.cycle)),("cache_size",L(s.cache)),("last_value",if called && (db.allowed(db.uid(),s.id,"sequence","select","",false) || db.allowed(db.uid(),s.id,"sequence","usage","",false)) {L(last)} else {N})]);
        }
        "sequences" if !matches!(owner,Some((_,_,true))) && grants::rights("sequence").iter().any(|r|db.allowed(db.uid(),s.id,"sequence",r,"",false)) => {
            rows.push(&[("sequence_catalog",text(&db.settings.database)),("sequence_schema",text(schema)),("sequence_name",text(&s.name)),
                ("data_type",text(ty.name())),("numeric_precision",I(s.width.saturating_mul(8))),("numeric_precision_radix",I(2)),
                ("numeric_scale",I(0)),("start_value",text(&s.start.to_string())),("minimum_value",text(&s.min.to_string())),
                ("maximum_value",text(&s.max.to_string())),("increment",text(&s.step.to_string())),("cycle_option",yn(s.cycle))]);
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn action(a:&sql::Action) -> (&'static str,&'static str) {
    match a {
        sql::Action::NoAction=>("a","NO ACTION"),sql::Action::Restrict=>("r","RESTRICT"),
        sql::Action::Cascade=>("c","CASCADE"),sql::Action::SetNull(_)=>("n","SET NULL"),
        sql::Action::SetDefault(_)=>("d","SET DEFAULT"),
    }
}

pub(crate) fn ordinals(keys:&[usize]) -> Value {
    if keys.is_empty() { return N; }
    text(&format!("{{{}}}",keys.iter().map(|n| n.saturating_add(1).to_string()).collect::<Vec<_>>().join(",")))
}

/// pg_constraint and the information schema use the same ordinal mapping.
pub(crate) fn rule_rows(db:&Engine, rows:&mut Rows, t:&Table) -> Result<(),SqlError> {
    let view = rows.table.name.as_str();
    let schema = db.space_name(t.schema);
    let database = &db.settings.database;
    let base = [("constraint_catalog",text(database)),("constraint_schema",text(schema)),
        ("table_catalog",text(database)),("table_schema",text(schema)),("table_name",text(&t.name))];
    if view=="check_constraints" {
        for (i,c) in t.columns.iter().enumerate().filter(|(_,c)| c.not_null) {
            let mut fields = base.to_vec();
            fields.push(("constraint_name",text(&format!("{}_{}_{}_not_null",t.schema,t.oid,i.saturating_add(1)))));
            fields.push(("check_clause",text(&format!("{} IS NOT NULL",quote(&c.name)))));
            rows.push(&fields);
        }
    }
    for r in &t.rules {
        let mut fields = base.to_vec();
        let fk = matches!(r.test,constraints::Test::Foreign(_));
        let mode = match &r.test { constraints::Test::Foreign(f)=>f.mode,_=>None };
        fields.extend([("constraint_name",text(&r.name)),("constraint_type",text(if fk {"FOREIGN KEY"} else {"CHECK"})),
            ("condeferrable",B(mode.is_some())),("condeferred",B(mode==Some(true))),
            ("is_deferrable",yn(mode.is_some())),("initially_deferred",yn(mode==Some(true))),("enforced",yn(true))]);
        if view=="table_constraints" { rows.push(&fields); continue; }
        let above = db.parent(t).and_then(|p| db.model(p,r)).map(|p| p.oid);
        let (count,own) = if t.part.inherits.is_empty() { (usize::from(above.is_some()),above.is_none()) }
            else if fk { (0,true) } else { db.rule_lineage(t,&r.name) };
        fields.extend([("oid",id(r.oid)),("conname",text(&r.name)),("connamespace",id(t.schema)),
            ("contype",text(if fk {"f"} else {"c"})),("convalidated",B(r.valid)),("conrelid",id(t.oid)),
            ("contypid",id(0)),("conparentid",id(above.filter(|_| fk).unwrap_or(0))),("conislocal",B(own)),("coninhcount",num(count)),
            ("connoinherit",B(r.alone || fk && above.is_none() && t.part.key.is_none()))]);
        match &r.test {
            constraints::Test::Check(expr) => {
                if !matches!(view,"pg_constraint"|"check_constraints") { continue; }
                let keys:Vec<_> = constraints::references(&db.bound_check(t,expr)?).into_iter().collect();
                let clause = part(db,t,expr).map_or(N,Value::Text);
                fields.extend([("conkey",ordinals(&keys)),("conbin",clause.clone()),("check_clause",clause),
                    ("conindid",id(0)),("confrelid",id(0)),("confupdtype",text(" ")),("confdeltype",text(" ")),("confmatchtype",text(" "))]);
                rows.push(&fields);
            }
            constraints::Test::Foreign(f) => {
                let p = db.tables.get(&f.parent).ok_or_else(no_transaction)?;
                let keys:Vec<_> = f.columns.iter().filter_map(|n| t.column_index(n)).collect();
                let refs:Vec<_> = f.keys.iter().filter_map(|n| p.column_index(n)).collect();
                let ix = p.indexes.iter().find(|x| x.spec.unique && x.eligible() && x.keys.len()==refs.len() && x.keys.iter().all(|i| refs.contains(i)));
                let (u,update) = action(&f.update);
                let (d,delete) = action(&f.delete);
                match view {
                    "pg_constraint" => {
                        fields.extend([("conindid",id(ix.map_or(0,|x| x.oid))),("confrelid",id(p.oid)),("conkey",ordinals(&keys)),
                            ("confkey",ordinals(&refs)),("confupdtype",text(u)),("confdeltype",text(d)),("confmatchtype",text(if f.full {"f"} else {"s"}))]);
                        rows.push(&fields);
                    }
                    "referential_constraints" => {
                        fields.extend([("unique_constraint_catalog",text(database)),("unique_constraint_schema",text(db.space_name(p.schema))),
                            ("unique_constraint_name",ix.map_or(N,|x| text(&x.spec.name))),("match_option",text(if f.full {"FULL"} else {"NONE"})),
                            ("update_rule",text(update)),("delete_rule",text(delete))]);
                        rows.push(&fields);
                    }
                    "key_column_usage" => for (n,(col,key)) in f.columns.iter().zip(&refs).enumerate() {
                        let mut row = fields.clone();
                        let position = ix.and_then(|x| x.keys.iter().position(|k| k==key)).map_or(N,|i| num(i.saturating_add(1)));
                        row.extend([("column_name",text(col)),("ordinal_position",num(n.saturating_add(1))),("position_in_unique_constraint",position)]);
                        rows.push(&row);
                    }
                    _=>{}
                }
            }
        }
    }
    Ok(())
}
