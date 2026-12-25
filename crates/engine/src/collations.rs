//! Collations. The server compares bytes, so every collation it accepts sorts
//! as "C" does: a column, an index and an expression keep the name, for the
//! catalogs to print back. User collations are catalog records:
//! `[151, 1, schema, encoding, provider, name, collate, ctype, locale]`. The
//! owner is kept with the other objects' owners.
use super::*;
use bind::{Binder, Kind};
use functions_user::{invalid, qualified};
use plpgsql::{CollationChange, CollationCommand};
use sql::{Expr, ExprKind};

pub(super) const TAG: u8 = 151;
const VERSION: u8 = 1;
/// pg_collation's OID, the class of a collation's comment.
pub(super) const CLASS: u32 = 3456;
const DEFAULT: u32 = 100;
/// The functions whose text result sorts as their text argument does.
const PASSING: [&str; 16] = ["lower", "upper", "initcap", "coalesce", "greatest", "least", "substr", "substring",
    "btrim", "ltrim", "rtrim", "concat", "replace", "left", "right", "nullif"];
/// How deep an explicit collation is looked for in an expression.
const DEPTH: usize = 64;

/// name, OID, provider, encoding, collate, locale.
fn builtins() -> [(&'static str, u32, &'static str, i32, &'static str, &'static str); 6] { [
    ("default", DEFAULT, "d", -1, "", ""),
    ("C", 950, "c", -1, "C", ""),
    ("POSIX", 951, "c", -1, "POSIX", ""),
    ("ucs_basic", 962, "b", 6, "", "C"),
    ("pg_c_utf8", 811, "b", 6, "", "C.UTF-8"),
    ("C.utf8", 12000, "c", 6, "C.utf8", ""),
] }

#[derive(Clone)]
pub(super) struct Collation {
    pub schema: u32,
    pub name: String,
    provider: String,
    encoding: i32,
    collate: String,
    ctype: String,
    locale: String,
}

type Res<T> = Result<T, SqlError>;

fn missing(name: &str) -> SqlError {
    SqlError::new("42704", format!("collation \"{}\" for encoding \"UTF8\" does not exist", name.replace('\0', ".")))
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> Res<&'a [u8]> {
    let all: &'a [u8] = input;
    let head = all.get(..n).ok_or_else(invalid)?;
    *input = all.get(n..).ok_or_else(invalid)?;
    Ok(head)
}

fn word(input: &mut &[u8]) -> Res<u32> {
    Ok(take(input, 4)?.iter().rev().fold(0u32, |n, &b| (n << 8) | u32::from(b)))
}

fn text(input: &mut &[u8]) -> Res<String> {
    let n = usize::try_from(word(input)?).map_err(|_| invalid())?;
    String::from_utf8(take(input, n)?.to_vec()).map_err(|_| invalid())
}

impl Collation {
    fn record(&self) -> Vec<u8> {
        let mut out = vec![TAG, VERSION];
        out.extend_from_slice(&self.schema.to_le_bytes());
        out.extend_from_slice(&self.encoding.to_le_bytes());
        for s in [&self.provider, &self.name, &self.collate, &self.ctype, &self.locale] {
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        out
    }
}

pub(super) fn load(objects: &mut functions_user::Catalog, oid: u32, bytes: &[u8]) -> Res<bool> {
    let [TAG, rest @ ..] = bytes else { return Ok(false); };
    let mut input: &[u8] = rest;
    if take(&mut input, 1)? != [VERSION] { return Err(invalid()); }
    let schema = word(&mut input)?;
    let encoding = word(&mut input)? as i32;
    let provider = text(&mut input)?;
    let name = text(&mut input)?;
    let collate = text(&mut input)?;
    let ctype = text(&mut input)?;
    let locale = text(&mut input)?;
    if !input.is_empty() { return Err(invalid()); }
    objects.collations.insert(oid, Collation { schema, name, provider, encoding, collate, ctype, locale });
    Ok(true)
}

/// Whether text of this type has a collation.
pub(crate) fn collatable(ty: Type) -> bool {
    let ty = ty.element().unwrap_or(ty);
    ty.is_text() || ty == Type::Citext
}

pub(crate) fn unsupported_type(ty: &str, at: usize) -> SqlError {
    SqlError::at("42804", format!("collations are not supported by type {}", ty), at)
}

/// A name's schema, if written and not `pg_catalog`, and the name itself.
fn parts(name: &str) -> (Option<&str>, &str) {
    match name.split_once('\0') {
        Some((schema, rest)) => (Some(schema), rest),
        None => (None, name),
    }
}

/// The collation that `e` names, with the position of its `COLLATE`.
pub(crate) fn explicit(e: &Expr, depth: usize) -> Option<(&str, usize)> {
    let depth = depth.checked_sub(1)?;
    match &e.kind {
        ExprKind::Function { name, args, .. } if name == "#collate" => match args.get(1).map(|a| &a.kind) {
            Some(ExprKind::String(s)) => Some((s.as_str(), e.position)),
            _ => None,
        },
        ExprKind::Function { name, args, .. } if PASSING.contains(&name.as_str()) || name.starts_with(crate::rules::PATH) =>
            args.iter().find_map(|a| explicit(a, depth)),
        ExprKind::Binary { op: sql::BinaryOp::Concat, left, right } =>
            explicit(left, depth).or_else(|| explicit(right, depth)),
        ExprKind::Cast { operand, .. } => explicit(operand, depth),
        _ => None,
    }
}

/// The collation of a value made of two: the one that isn't the default, or
/// none (0) if they name two.
pub(crate) fn merged(a: u32, b: u32) -> u32 {
    if a == b || b == DEFAULT { a } else if a == DEFAULT { b } else { 0 }
}

/// 42P21 for two operands that name different collations.
pub(crate) fn conflict(left: &Expr, right: &Expr) -> Res<()> {
    let (Some((a, _)), Some((b, at))) = (explicit(left, DEPTH), explicit(right, DEPTH)) else { return Ok(()); };
    let bare = |n: &str| n.strip_prefix("pg_catalog\0").unwrap_or(n).to_string();
    if bare(a) == bare(b) { return Ok(()); }
    Err(SqlError::at("42P21", format!("collation mismatch between explicit collations \"{}\" and \"{}\"",
        parts(a).1, parts(b).1), at))
}

impl Engine {
    pub(crate) fn collation_oid(&self, name: &str) -> Res<u32> {
        let (schema, short) = parts(name);
        let builtin = || builtins().iter().find(|c| c.0 == short).map(|c| c.1);
        let user = |space: u32| self.objects.collations.iter()
            .find(|(_, c)| c.schema == space && c.name == short).map(|(&oid, _)| oid);
        match schema {
            Some("pg_catalog") => builtin(),
            Some(s) => user(self.required_schema(s)?),
            None => self.path_ids(true).into_iter().filter(|&s| s != temporary::TEMP)
                .find_map(|s| if s == 11 { builtin() } else { user(s) }),
        }.ok_or_else(|| missing(name))
    }

    /// The `COLLATE` of a column or domain of type `ty`, or 0 for none.
    pub(super) fn column_collation(&self, name: Option<&str>, ty: Type) -> Res<u32> {
        let Some(name) = name else { return Ok(0); };
        if !collatable(ty) { return Err(SqlError::new("42804", format!("collations are not supported by type {}", self.type_name(ty)))); }
        self.collation_oid(name)
    }

    /// The collation a column of this domain gets: its own or its base
    /// domain's.
    pub(super) fn domain_collation(&self, domain: u32) -> Res<u32> {
        if domain == 19 { return self.collation_oid("C"); }
        match self.domain_chain(domain).iter().find_map(|(_,_,d)| d.collation.as_ref()) {
            Some(name) => self.collation_oid(name),
            None => Ok(0),
        }
    }

    /// pg_type's typcollation of a user type.
    pub(super) fn type_collation(&self, kind: &named::Data) -> u32 {
        let named::Data::Domain(d) = kind else { return 0; };
        let own = d.collation.as_deref().and_then(|n| self.collation_oid(n).ok());
        own.or_else(|| self.domain_collation(d.parent).ok().filter(|&c| c != 0))
            .unwrap_or(if collatable(d.ty) { DEFAULT } else { 0 })
    }

    /// A collation as SQL names it, with its schema if it can't be found
    /// without.
    pub(super) fn collation_label(&self, oid: u32) -> String {
        let (schema, name) = match builtins().into_iter().find(|c| c.1 == oid) {
            Some(c) => ("pg_catalog", c.0.to_string()),
            None => match self.objects.collations.get(&oid) {
                Some(c) => (self.space_name(c.schema), c.name.clone()),
                None => return String::new(),
            }
        };
        if self.collation_visible(oid) == Some(true) { system::quote(&name) }
        else { format!("{}.{}", system::quote(schema), system::quote(&name)) }
    }

    /// Whether a collation's bare name means it, or None if there is none.
    pub(super) fn collation_visible(&self, oid: u32) -> Option<bool> {
        let name = match builtins().into_iter().find(|c| c.1 == oid) {
            Some(c) => c.0.to_string(),
            None => self.objects.collations.get(&oid)?.name.clone(),
        };
        Some(self.collation_oid(&name).ok() == Some(oid))
    }

    /// information_schema's name for a column's collation and the schema of
    /// it, or nothing for the default one.
    pub(super) fn collation_name(&self, oid: u32) -> Option<(String, String)> {
        if oid == 0 || oid == DEFAULT { return None; }
        if let Some(c) = builtins().iter().find(|c| c.1 == oid) { return Some(("pg_catalog".to_string(), c.0.to_string())); }
        let c = self.objects.collations.get(&oid)?;
        Some((self.space_name(c.schema).to_string(), c.name.clone()))
    }

    pub(super) fn collation_rows(&self, rows: &mut system::Rows) {
        use Value::{Bool as B, Int4 as I, Null};
        let id = |n: u32| Value::Int8(i64::from(n));
        let optional = |s: &str| if s.is_empty() { Null } else { Value::Text(s.to_string()) };
        let builtin = builtins().into_iter().map(|(name, oid, provider, encoding, collate, locale)|
            (oid, Collation { schema: 11, name: name.to_string(), provider: provider.to_string(),
                encoding, collate: collate.to_string(), ctype: collate.to_string(), locale: locale.to_string() }));
        for (oid, c) in builtin.chain(self.objects.collations.iter().map(|(&oid, c)| (oid, c.clone()))) {
            let version = if c.provider == "b" { optional("1") } else { Null };
            rows.push(&[("oid", id(oid)), ("collname", Value::Text(c.name)), ("collnamespace", id(c.schema)),
                ("collowner", id(if oid < 16384 { 10 } else { self.owner_id(oid) })), ("collprovider", Value::Text(c.provider)), ("collisdeterministic", B(true)),
                ("collencoding", I(c.encoding)), ("collcollate", optional(&c.collate)), ("collctype", optional(&c.ctype)),
                ("colllocale", optional(&c.locale)), ("collversion", version)]);
        }
    }

    fn put_collation(&mut self, oid: u32, c: Collation) -> Res<()> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_put(oid, &c.record())?;
        self.objects.collations.insert(oid, c);
        self.invalidate();
        Ok(())
    }

    fn taken(&self, schema: u32, name: &str) -> bool {
        self.objects.collations.values().any(|c| c.schema == schema && c.name == name)
    }

    /// The user collation a command changes, which its owner may.
    pub(super) fn owned_collation(&self, name: &str) -> Res<(u32, Collation)> {
        let oid = self.collation_oid(name)?;
        let short = parts(name).1;
        let Some(c) = self.objects.collations.get(&oid) else {
            return Err(SqlError::new("2BP01", format!("cannot drop collation {} because it is required by the database system",
                system::quote(short))));
        };
        self.require_owner(oid, "collation", short)?;
        Ok((oid, c.clone()))
    }

    pub(super) fn collation_command(&mut self, command: CollationCommand) -> Res<QueryResult> {
        match command {
            CollationCommand::Create { name, missing, from, options } =>
                self.create_collation(&name, missing, from.as_deref(), &options),
            CollationCommand::Drop(skip, names, cascade) => self.drop_collations(&names, skip, cascade),
            CollationCommand::Alter(name, change) => self.alter_collation(&name, change),
        }
    }

    fn create_collation(&mut self, name: &str, if_missing: bool, from: Option<&str>, options: &[(String, String)])
        -> Res<QueryResult> {
        let result = QueryResult::command("CREATE COLLATION".to_string());
        let q = qualified(name);
        let schema = self.creation_schema(&q)?;
        if self.taken(schema, &q.name) {
            let message = format!("collation \"{}\" for encoding \"UTF8\" already exists", q.name);
            if !if_missing { return Err(SqlError::new("42710", message)); }
            return Ok(result.with_notice("NOTICE", SqlError::new("42710", format!("{}, skipping", message))));
        }
        let mut c = match from {
            Some(from) => {
                let oid = self.collation_oid(from)?;
                if oid == DEFAULT { return Err(SqlError::new("0A000", "collation \"default\" cannot be copied".to_string())); }
                match builtins().iter().find(|b| b.1 == oid) {
                    Some(&(_, _, provider, encoding, collate, locale)) => Collation { schema, name: String::new(),
                        provider: provider.to_string(), encoding, collate: collate.to_string(), ctype: collate.to_string(),
                        locale: locale.to_string() },
                    None => self.objects.collations.get(&oid).ok_or_else(invalid)?.clone(),
                }
            }
            None => defined(options)?,
        };
        c.schema = schema;
        c.name = q.name;
        let oid = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_oid()?;
        let owner = self.uid();
        self.put_collation(oid, c)?;
        self.initial_acl(oid, "function", schema, owner)?;
        Ok(result)
    }

    /// Each column of a table that has one of these collations, as (table,
    /// column, collation).
    fn collated(&self, oids: &[u32]) -> Vec<(u32, String, u32)> {
        self.tables.values().filter(|t| t.view.is_none()).flat_map(|t| t.columns.iter()
            .filter(|c| oids.contains(&c.collation)).map(|c| (t.oid, c.name.clone(), c.collation))).collect()
    }

    fn drop_collations(&mut self, names: &[String], skip: bool, cascade: bool) -> Res<QueryResult> {
        let mut result = QueryResult::command("DROP COLLATION".to_string());
        let mut gone = Vec::new();
        for name in names {
            match self.owned_collation(name) {
                Ok((oid, _)) => gone.push(oid),
                Err(e) if skip && e.code == "42704" => {
                    result = result.with_notice("NOTICE", SqlError::new("00000",
                        format!("collation \"{}\" does not exist, skipping", name.replace('\0', "."))));
                }
                Err(e) => return Err(e),
            }
        }
        let columns = self.collated(&gone);
        if !columns.is_empty() {
            let mut found = views::Cascade::default();
            for (table, column, oid) in &columns {
                let t = self.tables.of(*table).map_or("", |t| t.name.as_str());
                found.add(format!("column {} of table {}", column, t), &format!("collation {}", self.collation_label(*oid)));
            }
            let what = gone.first().filter(|_| gone.len() == 1).map(|&o| format!("collation {}", self.collation_label(o)));
            found.finish(cascade, what.as_deref(), &mut result)?;
            for (table, column, _) in columns {
                let Some(t) = self.tables.of(table) else { continue; };
                let n = sql::QualifiedName { name: t.name.clone(), schema: Some(self.space_name(t.schema).to_string()), position: 0 };
                self.alter(&n, &sql::Alter::Drop(sql::Ident { name: column, position: 0 }, true))?;
            }
        }
        for oid in gone { self.delete_collation(oid)?; }
        Ok(result)
    }

    pub(super) fn delete_collation(&mut self, oid: u32) -> Res<()> {
        if self.objects.collations.remove(&oid).is_none() { return Ok(()); }
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(oid)?;
        self.remove_acl(oid)?;
        self.set_comment((CLASS, oid, 0), "")?;
        self.invalidate();
        Ok(())
    }

    fn alter_collation(&mut self, name: &str, change: CollationChange) -> Res<QueryResult> {
        let result = QueryResult::command("ALTER COLLATION".to_string());
        let (oid, mut c) = self.owned_collation(name)?;
        let exists = |c: &Collation, engine: &Engine| SqlError::new("42710", format!(
            "collation \"{}\" already exists in schema \"{}\"", c.name, engine.space_name(c.schema)));
        match change {
            CollationChange::Refresh => return Ok(result.with_notice("NOTICE",
                SqlError::new("00000", "version has not changed".to_string()))),
            CollationChange::Rename(new) => {
                c.name = new;
                if self.taken(c.schema, &c.name) { return Err(exists(&c, self)); }
            }
            CollationChange::Owner(role) => {
                self.change_owner(oid, "collation", &c.name, &role, c.schema)?;
                self.invalidate();
                return Ok(result);
            }
            CollationChange::Schema(schema) => {
                let target = self.required_schema(&schema)?;
                if target == c.schema { return Ok(result); }
                namespace::allow(target)?;
                self.require(target, "schema", &schema, "create")?;
                c.schema = target;
                if self.taken(c.schema, &c.name) { return Err(exists(&c, self)); }
            }
        }
        self.put_collation(oid, c)?;
        Ok(result)
    }
}

/// What a result's expression reads by its place.
pub(crate) struct Read<'a> {
    pub columns: &'a [join::Slot],
    pub aggregates: &'a [bind::AggSpec],
    pub windows: &'a [window::Call],
}

impl Engine {
    /// The collation of `bound`, which reads `read` and was written as
    /// `expr`: 0 for a type without one.
    pub(crate) fn derived_collation(&self, expr: Option<&Expr>, bound: &Bound, read: &Read) -> u32 {
        if !collatable(bound.ty) { return 0; }
        if let Some(found) = expr.and_then(|e| explicit(e, DEPTH)).and_then(|(name, _)| self.collation_oid(name).ok()) {
            return found;
        }
        self.implicit_collation(bound, read, DEPTH).unwrap_or(DEFAULT)
    }

    /// The collation that `b` takes from what it reads, or `None` if it reads
    /// nothing that has one.
    fn implicit_collation(&self, b: &Bound, read: &Read, depth: usize) -> Option<u32> {
        let depth = depth.checked_sub(1)?;
        // A `name` sorts by "C" unless something says otherwise.
        let own = || if b.wire().or_else(|| builtin::wire(b).map(|w| w.0)) == Some(19) { 950 } else { DEFAULT };
        match &b.kind {
            Kind::Column(i) | Kind::WireColumn(i, _) => {
                let slot = read.columns.get(*i).filter(|s| collatable(s.ty))?;
                let declared = slot.origin.and_then(|(table, number)| self.tables.of(table)?
                    .columns.get(usize::try_from(number).ok()?.checked_sub(1)?)).map(|c| c.collation).filter(|&c| c != 0);
                Some(declared.unwrap_or_else(|| if slot.wire == Some(19) { 950 } else { own() }))
            }
            Kind::Agg(i) => self.implicit_collation(read.aggregates.get(*i)?.arg.as_ref()?, read, depth),
            Kind::Extra(slot) => self.implicit_collation(read.windows.iter().find_map(|w| w.value_of(*slot))?, read, depth),
            Kind::Scalar(plan) | Kind::ArrayQuery(plan) =>
                plan.targets.first().map(|t| t.collation).filter(|&c| c != 0),
            _ => {
                let parts: Vec<&Bound> = match &b.kind {
                    // The conditions of CASE say nothing of its results.
                    Kind::Case { whens, else_result } => whens.iter().map(|w| &w.1).chain(else_result.as_deref()).collect(),
                    _ => b.children(),
                };
                let found = parts.into_iter().filter_map(|p| self.implicit_collation(p, read, depth)).reduce(merged);
                match found {
                    Some(c) if c != DEFAULT => Some(c),
                    _ if collatable(b.ty) && own() != DEFAULT => Some(own()),
                    found => found,
                }
            }
        }
    }
}

impl Binder<'_> {
    /// `x COLLATE "name"`: `x` itself, once the name is known to sort as the
    /// server does.
    pub(super) fn collate(&mut self, args: &[Expr], at: usize) -> Res<Bound> {
        let [operand, Expr { kind: ExprKind::String(name), .. }] = args else { return Err(crate::scalar::bad()); };
        let bound = self.bind(operand)?;
        if bound.ty != Type::Unknown && !collatable(bound.ty) {
            let ty = self.engine.map_or_else(|| bound.ty.name().to_string(), |e| e.type_name(bound.ty));
            return Err(unsupported_type(&ty, at));
        }
        if let Some(engine) = self.engine { engine.collation_oid(name).map_err(|e| e.or_at(at))?; }
        Ok(bound)
    }

    /// `collation for (x)`: the name of the collation `x` sorts by.
    pub(super) fn collation_for(&mut self, args: &[Expr], pos: usize) -> Res<Bound> {
        let [operand] = args else { return Err(crate::scalar::bad()); };
        let bound = self.bind(operand)?;
        let engine = self.engine.ok_or_else(crate::scalar::bad)?;
        let oid = match explicit(operand, DEPTH) {
            Some((name, _)) => Some(engine.collation_oid(name)?),
            None if bound.ty == Type::Unknown => None,
            None if !collatable(bound.ty) => return Err(SqlError::new("42804",
                format!("collations are not supported by type {}", engine.type_name(bound.ty)))),
            None => {
                let origin = match (bound.kind.column_slot(), self.scope) {
                    (Some(i), Some(scope)) => scope.columns.get(i).and_then(|s| s.origin),
                    _ => None,
                };
                let column = origin.and_then(|(table, number)| engine.tables.of(table)?
                    .columns.get(usize::try_from(number).ok()?.checked_sub(1)?));
                Some(column.map(|c| c.collation).filter(|&c| c != 0).unwrap_or(DEFAULT))
            }
        };
        let value = oid.map_or(Value::Null, |o| Value::Text(engine.collation_label(o)));
        Ok(Bound::new(Kind::Const(value), Type::Text, pos))
    }
}

/// The collation `CREATE COLLATION`'s options ask for. Only those that sort
/// by bytes are accepted.
fn defined(options: &[(String, String)]) -> Res<Collation> {
    let [mut locale, mut collate, mut ctype, mut provider]: [Option<&str>; 4] = [None; 4];
    let syntax = |m: String| SqlError::new("42601", m);
    let mut deterministic = true;
    for (key, value) in options {
        let slot = match key.as_str() {
            "locale" => &mut locale,
            "lc_collate" => &mut collate,
            "lc_ctype" => &mut ctype,
            "provider" => &mut provider,
            "deterministic" => {
                deterministic = !matches!(value.to_ascii_lowercase().as_str(), "false" | "off" | "0");
                continue;
            }
            "version" => continue,
            _ => return Err(syntax(format!("collation attribute \"{}\" not recognized", key))),
        };
        if slot.replace(value).is_some() { return Err(syntax("conflicting or redundant options".to_string())); }
    }
    if locale.is_some() && (collate.is_some() || ctype.is_some()) {
        return Err(syntax("conflicting or redundant options".to_string())
            .with_detail("LOCALE cannot be specified together with LC_COLLATE or LC_CTYPE.".to_string()));
    }
    let provider = provider.map_or("libc".to_string(), str::to_ascii_lowercase);
    let need = |v: Option<&str>, name: &str| v.map(str::to_string).ok_or_else(||
        SqlError::new("42P17", format!("parameter \"{}\" must be specified", name)));
    let unsupported = |what: &str, name: &str| SqlError::new("0A000",
        format!("{} \"{}\" is not supported: rattleDB compares bytes, as \"C\" does", what, name));
    let c = |provider: &str, encoding, collate: String, ctype: String, locale: String| Collation {
        schema: 0, name: String::new(), provider: provider.to_string(), encoding, collate, ctype, locale };
    let plain = |s: &str| matches!(s, "C" | "POSIX" | "C.UTF-8" | "C.utf8");
    let made = match provider.as_str() {
        "builtin" => {
            let l = need(locale, "locale")?;
            if !matches!(l.as_str(), "C" | "C.UTF-8" | "C.UTF8") {
                return Err(SqlError::new("42809", format!("invalid locale name \"{}\" for builtin provider", l)));
            }
            c("b", if l == "C" { -1 } else { 6 }, String::new(), String::new(), l.replace("C.UTF8", "C.UTF-8"))
        }
        "libc" => {
            let lc = need(locale.or(collate), if ctype.is_some() { "lc_collate" } else { "locale" })?;
            let lt = need(locale.or(ctype), "lc_ctype")?;
            if let Some(bad) = [&lc, &lt].into_iter().find(|l| !plain(l)) { return Err(unsupported("locale", bad)); }
            c("c", 6, lc, lt, String::new())
        }
        "icu" => return Err(unsupported("collation provider", "icu")),
        other => return Err(SqlError::new("42P17", format!("unrecognized collation provider: {}", other))),
    };
    if !deterministic {
        return Err(SqlError::new("0A000", "nondeterministic collations not supported with this provider".to_string()));
    }
    Ok(made)
}
