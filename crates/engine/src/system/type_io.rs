//! The functions that `pg_type` names for reading and writing the values of
//! each type, and those of the extensions' types.
use super::*;

/// The OID of the first function in `extension_functions`.
const FIRST_OID: u32 = 16280;
pub(crate) const OIDS: std::ops::Range<u32> = 16280..16300;

/// One such function of an extension.
pub(crate) struct Function {
    pub oid: u32,
    pub ext: &'static str,
    pub name: &'static str,
    pub arg: u32,
    pub result: u32,
}

/// The functions of the extensions' types: input, output, receive and send of
/// each. The place gives the OID, so more go at the end.
pub(crate) fn extension_functions() -> Vec<Function> {
    let all = [
        ("citext",Type::Citext,["citextin","citextout","citextrecv","citextsend"]),
        ("hstore",Type::Hstore,["hstore_in","hstore_out","hstore_recv","hstore_send"]),
        ("ltree",Type::Ltree,["ltree_in","ltree_out","ltree_recv","ltree_send"]),
        ("ltree",Type::Lquery,["lquery_in","lquery_out","lquery_recv","lquery_send"]),
        ("ltree",Type::Ltxtquery,["ltxtq_in","ltxtq_out","ltxtq_recv","ltxtq_send"]),
    ];
    let mut out = Vec::new();
    let mut oid = FIRST_OID;
    for (ext,ty,names) in all {
        let ty = ty.oid();
        // cstring, internal and bytea.
        for (name,(arg,result)) in names.into_iter().zip([(2275,ty),(ty,2275),(2281,ty),(ty,17)]) {
            out.push(Function { oid,ext,name,arg,result });
            oid = oid.saturating_add(1);
        }
    }
    out
}

/// What the names of the type modifier's functions start with, or nothing.
fn modifier(ty: u32) -> &'static str {
    match ty {
        1042 => "bpchar", 1043 => "varchar", 1083 => "time", 1114 => "timestamp", 1184 => "timestamptz",
        1186 => "interval", 1266 => "timetz", 1560 => "bit", 1562 => "varbit", 1700 => "numeric", _ => "",
    }
}

impl Engine {
    /// Rows of `pg_type` with the columns that name functions filled in. The
    /// input, output, receive and send function of a type have the same start.
    pub(super) fn type_functions(&self,table: &Table,mut rows: Vec<Row>) -> Vec<Row> {
        let at = |name: &str| table.columns.iter().position(|c| c.name == name);
        let (Some(oid),Some(kind),Some(category),Some(element)) = (at("oid"),at("typtype"),at("typcategory"),at("typelem")) else { return rows; };
        let mut ids: BTreeMap<&str,u32> = BTreeMap::new();
        for line in syscat::type_functions::procs() {
            let mut f = line.split('|');
            if let (Some(n),Some(name)) = (f.next(),f.next()) { ids.insert(name,int(n)); }
        }
        // What the names start with, by type.
        let mut starts: BTreeMap<u32,&str> = BTreeMap::new();
        for line in metadata::TYPES.lines() {
            let mut f = line.split('|');
            let ty = int(f.next().unwrap_or(""));
            if let Some(start) = f.nth(12).and_then(|input| input.strip_suffix("in")) { starts.insert(ty,start); }
        }
        for f in extension_functions() {
            ids.insert(f.name,f.oid);
            if let Some(start) = f.name.strip_suffix("in") { starts.insert(f.result,start); }
        }
        let number = |row: &Row,at: usize| match row.get(at) { Some(Value::Int8(n)) => u32::try_from(*n).unwrap_or(0), _ => 0 };
        let letter = |row: &Row,at: usize| match row.get(at) { Some(Value::Text(s)) => s.chars().next().unwrap_or(' '), _ => ' ' };
        for row in &rows {
            let start = match (letter(row,kind),letter(row,category)) {
                ('d',_) => continue,
                ('c',_) => "record_", ('e',_) => "enum_", ('r',_) => "range_", ('m',_) => "multirange_",
                (_,'A') => "array_",
                _ => continue,
            };
            starts.entry(number(row,oid)).or_insert(start);
        }
        for row in rows.iter_mut() {
            let ty = number(&*row,oid);
            let domain = letter(&*row,kind) == 'd';
            let base = if domain { self.under(ty).0 } else { ty };
            let start = starts.get(&base).copied().unwrap_or("");
            let reads = if domain { "domain_" } else { start };
            let sized = if domain { "" } else { modifier(if letter(&*row,category) == 'A' { number(&*row,element) } else { ty }) };
            let list = matches!(start,"array_" | "int2vector" | "oidvector");
            let analyze = match start {
                "array_" => "array_typanalyze", "range_" => "range_typanalyze", "multirange_" => "multirange_typanalyze",
                _ if base == 3614 => "ts_typanalyze",
                _ => "",
            };
            let subscript = match ty {
                _ if domain => "",
                19 | 600 | 601 | 603 | 628 => "raw_array_subscript_handler",
                3802 => "jsonb_subscript_handler",
                _ if list => "array_subscript_handler",
                _ => "",
            };
            let named = [("typinput",format!("{}in",reads)),("typoutput",format!("{}out",start)),
                ("typreceive",format!("{}recv",reads)),("typsend",format!("{}send",start)),
                ("typmodin",format!("{}typmodin",sized)),("typmodout",format!("{}typmodout",sized)),
                ("typanalyze",analyze.to_string()),("typsubscript",subscript.to_string())];
            for (column,name) in named {
                let value = id(ids.get(name.as_str()).copied().unwrap_or(0));
                let Some(n) = at(column) else { continue; };
                if let Some(slot) = row.get_mut(n) { *slot = value; }
            }
        }
        rows
    }
}
