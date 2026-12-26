//! SQL text of stored definitions, as pg_get_indexdef, pg_get_constraintdef and their like print it.

use super::*;

/// The keywords that PostgreSQL 17 quotes as names: all but the unreserved ones.
const KEYWORDS: &str = "all analyse analyze and any array as asc asymmetric authorization between bigint binary bit \
    boolean both case cast char character check coalesce collate collation column concurrently \
    constraint create cross current_catalog current_date current_role current_schema current_time \
    current_timestamp current_user dec decimal default deferrable desc distinct do else end except \
    exists extract false fetch float for foreign freeze from full grant greatest group grouping \
    having ilike in initially inner inout int integer intersect interval into is isnull join json \
    json_array json_arrayagg json_exists json_object json_objectagg json_query json_scalar \
    json_serialize json_table json_value lateral leading least left like limit localtime \
    localtimestamp merge_action national natural nchar none normalize not notnull null nullif \
    numeric offset on only or order out outer overlaps overlay placing position precision primary \
    real references returning right row select session_user setof similar smallint some substring \
    symmetric system_user table tablesample then time timestamp to trailing treat trim true union \
    unique user using values varchar variadic verbose when where window with xmlattributes xmlconcat \
    xmlelement xmlexists xmlforest xmlnamespaces xmlparse xmlpi xmlroot xmlserialize xmltable";

pub(crate) fn quote(s: &str) -> String {
    if s.as_bytes().first().map_or(false, |c| c.is_ascii_lowercase() || *c == b'_') &&
        s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_') &&
        !KEYWORDS.split(' ').any(|w| w == s) {
        return s.to_string();
    }
    format!("\"{}\"",s.replace('"',"\"\""))
}

pub(crate) fn index_columns(db: &Engine,t: &Table,x: &Index,order: bool,pretty: bool) -> Vec<String> {
    let mut keys = Vec::new();
    let plain = btree::Column::new(Type::Int4,false);
    for (n,&k) in x.keys.iter().enumerate() {
        let col = if x.extra.access.is_some() { &plain } else { x.spec.columns.get(n).unwrap_or(&plain) };
        let mut name = if let Some((e,_)) = x.extra.expressions.get(&n) {
            wrapped(db,t,e,pretty)
        } else { t.columns.get(k).map(|c|quote(&c.name)).unwrap_or_default() };
        // Written only where it differs from what the key would have anyway.
        let ty = x.spec.columns.get(n).map_or(Type::Int4,|c| c.ty);
        if let Some(&c) = x.extra.collations.get(&n).filter(|_| order) {
            let inherited = t.columns.get(k).map(|c| c.collation).filter(|&c| c != 0).unwrap_or(100);
            if c != inherited && ty.is_text() { name.push_str(" COLLATE "); name.push_str(&db.collation_label(c)); }
        }
        if order {
            if let Some(c) = methods::shown_class(t,x,n) { name.push(' '); name.push_str(&c); }
            if col.desc { name.push_str(" DESC"); }
            if col.nulls_first != col.desc { name.push_str(if col.nulls_first { " NULLS FIRST" } else { " NULLS LAST" }); }
        }
        keys.push(name);
    }
    keys
}

pub(crate) fn timing(mode:Option<bool>) -> &'static str {
    match mode { None=>"",Some(false)=>" DEFERRABLE",Some(true)=>" DEFERRABLE INITIALLY DEFERRED" }
}

/// The ` INCLUDE (...)` of an index's definition, or nothing.
fn included(t: &Table,x: &Index) -> String {
    if x.extra.include.is_empty() { return String::new(); }
    let columns: Vec<_> = x.extra.include.iter().filter_map(|&i| t.columns.get(i).map(|c| quote(&c.name))).collect();
    format!(" INCLUDE ({})",columns.join(", "))
}

pub(crate) fn constraint(db: &Engine,t: &Table,x: &Index,pretty: bool) -> String {
    let opts = &x.extra.options;
    if !opts.exclude {
        let kind = if x.owner == Owner::Primary { "PRIMARY KEY" }
            else if opts.nulls_equal { "UNIQUE NULLS NOT DISTINCT" } else { "UNIQUE" };
        return format!("{} ({}){}{}",kind,index_columns(db,t,x,false,pretty).join(", "),included(t,x),timing(opts.mode));
    }
    let access = x.extra.access.as_deref();
    let mut keys = index_columns(db,t,x,true,pretty);
    for (n,k) in keys.iter_mut().enumerate() {
        let op = access.and_then(|a| a.operators.get(n)).map_or("=",|o| o.as_str());
        k.push_str(" WITH ");
        k.push_str(op);
    }
    let mut out = format!("EXCLUDE USING {} ({})",access.map_or("btree",|a| a.method.name()),keys.join(", "));
    out.push_str(&included(t,x));
    out.push_str(&storage(x));
    if let Some((p,_)) = x.extra.predicate.as_ref().and_then(|(e,_)| stored(db,Place::Table(t),e,pretty)) {
        out.push_str(&format!(" WHERE ({})",p));
    }
    out.push_str(timing(opts.mode));
    out
}

/// Storage parameters as pg_get_indexdef prints them.
pub(crate) fn storage(x: &Index) -> String {
    match &x.extra.access {
        Some(a) if !a.storage_options().is_empty() => methods::reloptions(&a.storage_options()),
        Some(_) => String::new(),
        None => {
            let list = parameters::btree_list(&x.extra);
            if list.is_empty() { String::new() } else { methods::reloptions(&list) }
        }
    }
}

pub(crate) fn indexdef(db: &Engine,t: &Table,x: &Index,pretty: bool) -> String {
    let table = if pretty && db.visible(t.oid) { quote(&t.name) }
        else { format!("{}.{}",quote(if t.schema==temporary::TEMP {"pg_temp"} else {db.space_name(t.schema)}),quote(&t.name)) };
    let table = if t.part.key.is_some() { format!("ONLY {}",table) } else { table };
    let method = x.extra.access.as_ref().map_or("btree",|a| a.method.name());
    let mut out = format!("CREATE {}INDEX {} ON {} USING {} ({})",if x.declared_unique() && !x.extra.options.exclude { "UNIQUE " } else { "" },
        quote(&x.spec.name),table,method,index_columns(db,t,x,true,pretty).join(", "));
    out.push_str(&included(t,x));
    if x.extra.options.nulls_equal { out.push_str(" NULLS NOT DISTINCT"); }
    out.push_str(&storage(x));
    if let Some((e,_)) = &x.extra.predicate {
        if let Some((p,_)) = stored(db,Place::Table(t),e,pretty) {
            out.push_str(" WHERE ");
            out.push_str(&p);
        }
    }
    out
}

/// An operator as SQL writes it: one that names its schema needs `OPERATOR`.
pub(super) fn written(symbol: &str) -> std::borrow::Cow<'_, str> {
    if symbol.contains('.') { format!("OPERATOR({})",symbol).into() } else { symbol.into() }
}

/// What a stored expression belongs to.
#[derive(Clone, Copy)]
pub(crate) enum Place<'a> {
    /// A key, a condition or a generated column of the table.
    Table(&'a Table),
    /// The default of the table's column.
    Default(&'a Table, usize),
    /// A policy: its table under the names that the clause knows.
    Policy(&'a Table, &'a str, &'a [String]),
    /// A trigger's condition, over OLD and NEW.
    Trigger(&'a Table),
    /// A check of a domain over the type.
    Domain(u32),
    /// The default of a domain over the type.
    Value(u32),
}

/// A stored expression as PostgreSQL prints it, and whether it looks like a
/// function call, which needs no parentheses where SQL asks for them.
pub(crate) fn stored(db: &Engine, place: Place, e: &sql::Expr, pretty: bool) -> Option<(String,bool)> {
    settled(db,place,e,&literals::Literals::default(),Vec::new(),pretty).or_else(|| {
        let text = expression(db,e)?;
        let bare = pretty && matches!(e.kind,ExprKind::Binary {..} | ExprKind::IsNull {..} | ExprKind::IsBool {..});
        let text = if bare { text.strip_prefix('(').and_then(|s| s.strip_suffix(')')).map(str::to_string).unwrap_or(text) } else { text };
        Some((text,matches!(e.kind,ExprKind::Function {..})))
    })
}

/// `stored` with what binding noted about the expression's source.
pub(crate) fn settled(db: &Engine, place: Place, e: &sql::Expr, facts: &literals::Literals, tokens: Vec<sql::lexer::Token>, pretty: bool)
    -> Option<(String,bool)> {
    let mut reader = Reader::new(db,facts,tokens,BTreeSet::new());
    let node = match place {
        Place::Table(t) => reader.stored(Some(t),&[(t.name.as_str(),t.name.as_str())],&[],None,e,None),
        Place::Default(t,n) => reader.stored(None,&[],&[],None,e,Some(query_tree::column_type(t,n,t.columns.get(n)?))),
        Place::Policy(t,name,own) => reader.stored(Some(t),&[(if name.is_empty() { &t.name } else { name },t.name.as_str())],own,None,e,Some((16,-1))),
        Place::Trigger(t) => reader.stored(Some(t),&[("old","old"),("new","new")],&[],None,e,Some((16,-1))),
        Place::Domain(ty) => reader.stored(None,&[],&[],Some(ty),e,Some((16,-1))),
        Place::Value(ty) => reader.stored(None,&[],&[],None,e,Some((ty,-1))),
    }?;
    let mut printer = Printer::new(db,pretty);
    printer.alone(&node,matches!(place,Place::Trigger(_)))?;
    let called = matches!(node.kind,query_tree::Form::Call(_) | query_tree::Form::Shaped(..) | query_tree::Form::Xml(_) | query_tree::Form::List(..) | query_tree::Form::Keyword(_));
    Some((printer.out,called))
}

/// `text` as `pg_get_expr` prints it when asked to be pretty. The catalogs
/// hold text, so find the relation's expression that reads that way.
pub(crate) fn prettier(db: &Engine, relation: u32, text: &str) -> Option<String> {
    let t = db.tables.of(relation)?;
    let found = |place: Place, e: &sql::Expr| stored(db,place,e,false).filter(|s| s.0 == text)
        .and_then(|_| stored(db,place,e,true)).map(|s| s.0);
    for (n,c) in t.columns.iter().enumerate() {
        if let Some(s) = c.generated.as_ref().and_then(|e| found(Place::Table(t),e)) { return Some(s); }
        if default_sql(db,t,n,c,false).as_deref() == Some(text) { return default_sql(db,t,n,c,true); }
    }
    for x in &t.indexes {
        let keys = |pretty: bool| x.extra.expressions.values().filter_map(|(e,_)| stored(db,Place::Table(t),e,pretty)).map(|s| s.0).collect::<Vec<_>>().join(", ");
        if !x.extra.expressions.is_empty() && keys(false) == text { return Some(keys(true)); }
        if let Some(s) = x.extra.predicate.as_ref().and_then(|(e,_)| found(Place::Table(t),e)) { return Some(s); }
    }
    for r in &t.rules {
        if let constraints::Test::Check(e) = &r.test {
            if let Some(s) = found(Place::Table(t),e) { return Some(s); }
        }
    }
    for p in db.sec().policies.values().filter(|p| p.table == relation) {
        for c in p.clauses() {
            if db.policy_text(t,c,false).as_deref() == Some(text) { return db.policy_text(t,c,true); }
        }
    }
    None
}

fn plain(db: &Engine, place: Place, e: &sql::Expr) -> Option<String> { stored(db,place,e,false).map(|s| s.0) }

/// A generated column's expression.
pub(crate) fn generated(db: &Engine, t: &Table, c: &ColumnDef) -> Option<String> { plain(db,Place::Table(t),c.generated.as_ref()?) }

/// A key or condition of the table without what surrounds it.
pub(crate) fn part(db: &Engine, t: &Table, e: &sql::Expr) -> Option<String> { plain(db,Place::Table(t),e) }

/// A key in the parentheses that SQL asks for around all but calls.
pub(crate) fn wrapped(db: &Engine, t: &Table, e: &sql::Expr, pretty: bool) -> String {
    match stored(db,Place::Table(t),e,pretty) {
        Some((text,true)) => text,
        Some((text,false)) => format!("({})",text),
        None => "()".to_string(),
    }
}

/// Stored expressions have already passed the parser and catalog depth checks.
/// The older printer, for what `settled` can't read.
pub(crate) fn expression(db: &Engine,e: &sql::Expr) -> Option<String> {
    use ExprKind::*;
    Some(match &e.kind {
        Function {name,args,..} if name == "#collate" => {
            let collation = match args.get(1).map(|a| &a.kind) { Some(String(s)) => s.as_str(),_ => "" };
            let oid = db.collation_oid(collation).ok()?;
            format!("({} COLLATE {})",expression(db,args.first()?)?,db.collation_label(oid))
        }
        Null => "NULL".to_string(), Bool(b) => b.to_string(), Number(n) => n.clone(),
        String(s) => format!("'{}'",s.replace('\'',"''")),
        // `trigger_condition` names a column of OLD or NEW this way.
        Column {name,..} => name.strip_prefix('\0').map_or_else(|| quote(name),|n| n.to_string()),
        IsNull {operand,negated} => format!("({} IS {}NULL)",expression(db,operand)?,if *negated {"NOT "} else {""}),
        Unary {op,operand} => match op {
            sql::UnaryOp::Not => format!("NOT {}",expression(db,operand)?),
            sql::UnaryOp::Minus => format!("-{}",expression(db,operand)?),
            sql::UnaryOp::Plus => format!("+{}",expression(db,operand)?),
            sql::UnaryOp::Other(op) if op.contains('.') => format!("({} {})",written(op),expression(db,operand)?),
            sql::UnaryOp::Other(op) => format!("({} {})",op,expression(db,operand)?),
        },
        Binary {op,left,right} => format!("({} {} {})",expression(db,left)?,written(op.symbol()),expression(db,right)?),
        Cast {operand,type_name} => {
            // Without a length, only the quoted name means any number of bits.
            let pinned = crate::stored_types::pin_of(&type_name.name).map(|p| {
                let suffix = if type_name.name.ends_with("[]") { "[]" } else { "" };
                format!("{}{}",db.reg_name(2206,p.oid),suffix)
            });
            let name = if type_name.name == "bit" && type_name.modifiers.is_empty() { "\"bit\"" }
                else { pinned.as_deref().unwrap_or(&type_name.name) };
            // A bit literal keeps its prefix until here; PostgreSQL prints its bits.
            let text = match &operand.kind {
                String(raw) if name == "\"bit\"" => format!("'{}'",types::Bits::parse(raw).ok()?.format()),
                _ => expression(db,operand)?,
            };
            format!("{}::{}",text,name)
        }
        IsBool {operand,value,negated} => format!("({} IS {}{})",expression(db,operand)?,
            if *negated {"NOT "} else {""},match value { Some(true)=>"TRUE",Some(false)=>"FALSE",None=>"UNKNOWN" }),
        IsDistinctFrom {left,right,negated} => format!("({} IS {}DISTINCT FROM {})",
            expression(db,left)?,if *negated {"NOT "} else {""},expression(db,right)?),
        Between {operand,low,high,negated,symmetric} => format!("({} {}BETWEEN {}{} AND {})",
            expression(db,operand)?,if *negated {"NOT "} else {""},if *symmetric {"SYMMETRIC "} else {""},expression(db,low)?,expression(db,high)?),
        InList {operand,list,negated} => {
            let items:Option<Vec<_>> = list.iter().map(|e|expression(db,e)).collect();
            format!("({} {}IN ({}))",expression(db,operand)?,if *negated {"NOT "} else {""},items?.join(", "))
        }
        Like {operand,pattern,negated,case_insensitive,escape} => {
            let mut s = format!("({} {}{}LIKE {}",expression(db,operand)?,if *negated {"NOT "} else {""},
                if *case_insensitive {"I"} else {""},expression(db,pattern)?);
            if let Some(e) = escape { s.push_str(&format!(" ESCAPE {}",expression(db,e)?)); }
            s.push(')');
            s
        }
        Case {operand,whens,else_result} => {
            let mut s = "CASE".to_string();
            if let Some(e) = operand { s.push_str(&format!(" {}",expression(db,e)?)); }
            for w in whens { s.push_str(&format!(" WHEN {} THEN {}",expression(db,&w.condition)?,expression(db,&w.result)?)); }
            if let Some(e) = else_result { s.push_str(&format!(" ELSE {}",expression(db,e)?)); }
            s.push_str(" END");
            s
        }
        Function {name,star:true,..} => format!("{}(*)",name),
        Function {name,args,..} if name=="\0variadic" => format!("VARIADIC {}",expression(db,args.first()?)?),
        Function {name,args,..} if name.starts_with("\0named:") =>
            format!("{} => {}",quote(name.get(7..)?),expression(db,args.first()?)?),
        Function {name,args,..} if name.starts_with("#json ") => crate::json_deparse::expression(db,name,args)?,
        Function {name,args,..} => {
            if name == "array" {
                let items:Option<Vec<_>> = args.iter().map(|e|expression(db,e)).collect();
                format!("ARRAY[{}]",items?.join(", "))
            } else if let Some(axes) = name.strip_prefix("#get") {
                let mut it = args.iter();
                let mut out = expression(db,it.next()?)?;
                for axis in axes.chars() {
                    out.push('[');
                    if matches!(axis,'i'|'b'|'l') { out.push_str(&expression(db,it.next()?)?); }
                    if axis!='i' { out.push(':'); }
                    if matches!(axis,'r'|'b') { out.push_str(&expression(db,it.next()?)?); }
                    out.push(']');
                }
                out
            } else if bind::now_precision(name,args).is_some() {
                format!("{}({})",name.to_ascii_uppercase(),expression(db,args.first()?)?)
            } else if name.starts_with("current_") { name.to_ascii_uppercase() }
            else {
                let mut args = args.iter().map(|e|expression(db,e)).collect::<Option<Vec<_>>>()?;
                crate::search::deparse_config(db,name,&mut args);
                let pin = literals::Pin::read(name);
                if let Some(o) = pin.as_ref().and_then(|p| db.objects.operators.get(&p.operator)) {
                    let symbol = db.operator_shown(o);
                    return Some(match args.as_slice() {
                        [left,right] => format!("({} {} {})",left,symbol,right),
                        [right] => format!("({} {})",symbol,right),
                        _ => return None,
                    });
                }
                let name = match pin {
                    Some(p) => {
                        if let Some(n) = p.pack {
                            let last = args.split_off(n.min(args.len())).join(", ");
                            args.push(format!("VARIADIC ARRAY[{}]",last));
                        }
                        db.reg_name(24,p.oid)
                    }
                    None if name == "row" => "ROW".to_string(),
                    None => name.split('\0').map(|n|if name.contains('\0') { quote(n) } else { n.to_string() }).collect::<Vec<_>>().join("."),
                };
                format!("{}({})",name,args.join(", "))
            }
        }
        _ => return None,
    })
}

/// A trigger's WHEN condition. PostgreSQL always names the row.
pub(crate) fn trigger_condition(db: &Engine,t: &Table,src: &str,pretty: bool) -> Option<String> {
    let source = format!("SELECT ({})",src);
    let mut statement = sql::parse_stored(&source).ok()?.pop();
    let Some(Statement::Select(s)) = &mut statement else { return None; };
    let Some(SelectItem::Expr {expr,..}) = s.items.first_mut() else { return None; };
    let tokens = sql::lexer::tokenize(&source).ok()?;
    if let Some((text,_)) = settled(db,Place::Trigger(t),expr,&literals::Literals::default(),tokens,pretty) { return Some(text); }
    {
        let mut pending = vec![&mut *expr];
        let mut queries = Vec::new();
        while let Some(e) = pending.pop() {
            if let ExprKind::Column {table,name} = &mut e.kind {
                let named = match table {
                    Some(t) => format!("\0{}.{}",quote(t),quote(name)),
                    None => format!("\0{}.*",quote(name)),
                };
                *name = named;
            }
            views::children(e,&mut pending,&mut queries);
        }
        if !queries.is_empty() { return None; }
    }
    expression(db,expr)
}

pub(crate) fn default_sql(db:&Engine,t: &Table,n: usize,c: &ColumnDef,pretty: bool) -> Option<String> {
    if c.identity.is_some() { return None; }
    let e = c.default.as_ref()?;
    if let ExprKind::Function {name,args,..} = &e.kind {
        if name=="nextval" {
            if let ExprKind::String(raw) = &args.first()?.kind {
                let oid = db.reg_oid("regclass",raw)?;
                return Some(format!("nextval('{}'::regclass)",db.reg_name(2205,oid).replace('\'',"''")));
            }
        }
    }
    if let Some((text,_)) = settled(db,Place::Default(t,n),e,&literals::Literals::default(),Vec::new(),pretty) { return Some(text); }
    let mut s = expression(db,e)?;
    if matches!(e.kind,ExprKind::String(_)) {
        s.push_str("::");
        match builtin_domains::full_label(c.domain,c.ty.element().is_some()) { Some(name) => s.push_str(&name), None => s.push_str(c.ty.name()) }
    }
    Some(s)
}

/// Domain CHECK constraints have no stored OID. Give each one in a range
/// that allocated OIDs do not reach (they count up from 16384): the top
/// bit set, the domain OID and the check's position. The mapping is
/// one-to-one; a domain OID of 2^23 or more, or a 256th check, gets none.
pub(crate) fn domain_check_oid(domain: u32, index: usize) -> Option<u32> {
    let index = u32::try_from(index).ok().filter(|i| *i < 256)?;
    if domain >= 1 << 23 { return None; }
    Some(0x8000_0000 | domain << 8 | index)
}

/// The domain OID and check position behind `domain_check_oid`.
pub(crate) fn domain_check_of(oid: u32) -> Option<(u32, usize)> {
    if oid & 0x8000_0000 == 0 { return None; }
    Some((oid >> 8 & 0x7f_ffff, (oid & 0xff) as usize))
}

/// A domain CHECK as pg_get_constraintdef shows it: the domain value is the
/// keyword VALUE, and parentheses follow the table CHECK rule below.
pub(crate) fn domain_check(db: &Engine,over: u32,check: &sql::Expr, pretty: bool) -> Option<String> {
    if let Some((text,_)) = settled(db,Place::Domain(over),check,&literals::Literals::default(),Vec::new(),pretty) {
        return Some(format!("CHECK ({})",text));
    }
    const MARK: &str = "\u{1}";
    let mut e = check.clone();
    let mut pending = vec![&mut e];
    let mut steps = 0usize;
    while let Some(x) = pending.pop() {
        steps = steps.checked_add(1)?;
        if steps > 100_000 { return None; }
        if matches!(&x.kind, ExprKind::Column { .. }) {
            if let ExprKind::Column { table: None, name } = &mut x.kind {
                if name.as_str() == "value" { *name = MARK.to_string(); }
            }
            continue;
        }
        let mut subqueries = Vec::new();
        views::children(x, &mut pending, &mut subqueries);
    }
    let clause = expression(db,&e)?.replace(&quote(MARK), "VALUE");
    Some(if pretty && matches!(e.kind,ExprKind::Binary {..}|ExprKind::IsNull {..}) {
        format!("CHECK {}",clause)
    } else { format!("CHECK ({})",clause) })
}

pub(crate) fn rule_sql(db:&Engine,t:&Table,r:&constraints::Rule,pretty:bool) -> Option<String> {
    let mut out = match &r.test {
        constraints::Test::Check(expr) => {
            format!("CHECK ({})",stored(db,Place::Table(t),expr,pretty)?.0)
        }
        constraints::Test::Foreign(f) => {
            let names = |cols:&[String]| cols.iter().map(|n| quote(n)).collect::<Vec<_>>().join(", ");
            let parent = db.tables.get(&f.parent)?;
            let mut def = format!("FOREIGN KEY ({}) REFERENCES {}({})",names(&f.columns),
                db.reg_name(2205,parent.oid),names(&f.keys));
            if f.full { def.push_str(" MATCH FULL"); }
            for (event,a) in [("UPDATE",&f.update),("DELETE",&f.delete)] {
                if matches!(a,sql::Action::NoAction) { continue; }
                def.push_str(&format!(" ON {} {}",event,action(a).1));
                if let sql::Action::SetNull(cols) | sql::Action::SetDefault(cols) = a {
                    if !cols.is_empty() {
                        def.push_str(&format!(" ({})",cols.iter().map(|c| quote(&c.name)).collect::<Vec<_>>().join(", ")));
                    }
                }
            }
            def.push_str(timing(f.mode));
            def
        }
    };
    if r.alone { out.push_str(" NO INHERIT"); }
    if !r.valid { out.push_str(" NOT VALID"); }
    Some(out)
}
