//! Which schema an extension is in, and what that lets a name reach.
//!
//! An extension's objects are found through `search_path` or by qualified
//! name, as any others. A stored expression or view is bound under the path it
//! was written with and stays bound when its extension moves, as it would in
//! PostgreSQL, where it holds OIDs.

use super::*;
use std::sync::Arc;

/// `public`, where an extension is unless a record says otherwise.
const PUBLIC: u32 = 2200;

/// A name that may carry its schema, as `schema\0name`.
pub(crate) fn split(name: &str) -> (Option<&str>, &str) {
    name.split_once('\0').map_or((None, name), |(s, n)| (Some(s), n))
}

/// An operator that may carry its schema, as `schema.symbol`.
pub(crate) fn operator_parts(symbol: &str) -> (Option<&str>, &str) {
    // `.` is not an operator character, so the last one ends the schema.
    symbol.rsplit_once('.').map_or((None, symbol), |(s, n)| (Some(s), n))
}

/// The type behind a built-in or extension type's oid, or unknown.
fn engine_type(oid: u32) -> Type { Type::extended(oid).or_else(|| Type::scalar(oid)).unwrap_or(Type::Unknown) }

/// The extension whose operator `symbol` is over operands of these type oids.
/// citext's comparisons and patterns and hstore's equality are bound as the
/// built-in operators, but are the extension's where a schema is written.
pub(crate) fn member_operator(symbol: &str, left: Option<u32>, right: u32) -> Option<&'static str> {
    let left = left?;
    let (citext, hstore, unknown) = (Type::Citext.oid(), Type::Hstore.oid(), Type::Unknown.oid());
    let both = |ty: u32| (left == ty || right == ty) && (left == ty || left == unknown)
        && (right == ty || right == unknown);
    let text = |t: u32| t == unknown || t == Type::Text.oid() || t == Type::Varchar.oid();
    let either = left == hstore || right == hstore;
    let ours = |t: u32| (Type::Ltree.oid()..Type::Ltree.oid().saturating_add(6)).contains(&t);
    match symbol {
        "=" | "<>" | "<" | "<=" | ">" | ">=" if both(Type::Ltree.oid()) => Some("ltree"),
        // `ltree[] || ltree` is the arrays' own operator.
        _ if (ours(left) || ours(right)) && crate::ltree_ext::OPERATORS.contains(&symbol) =>
            crate::ltree_ext::signature(symbol, engine_type(left), engine_type(right)).map(|_| "ltree"),
        "=" | "<>" if both(hstore) => Some("hstore"),
        "=" | "<>" | "<" | "<=" | ">" | ">=" if both(citext) => Some("citext"),
        "~" | "~*" | "!~" | "!~*" | "~~" | "~~*" | "!~~" | "!~~*"
            if left == citext && (right == citext || text(right)) => Some("citext"),
        "||" | "-" | "#<#" | "#<=#" | "#>#" | "#>=#" if either => Some("hstore"),
        _ if either && crate::hstore_ext::OPERATORS.contains(&symbol) => Some("hstore"),
        _ if text(left) && text(right) && crate::extensions::OPERATORS.contains(&symbol) => Some("pg_trgm"),
        _ => None,
    }
}

/// The operand and result types of an extension's operator, as stored text is
/// shown: these are not in the table of built-in signatures.
pub(crate) fn operator_types(symbol: &str, left: Option<u32>, right: u32) -> Option<(&'static str, [u32; 2], u32)> {
    let ext = member_operator(symbol, left, right)?;
    let left = left?;
    let (bool_, text) = (Type::Bool.oid(), Type::Text.oid());
    let texts = Type::Text.array().oid();
    let (args, result) = match ext {
        "ltree" => {
            match crate::ltree_ext::signature(symbol, engine_type(left), engine_type(right)) {
                Some((params, ret)) => (params.map(Type::oid), ret.oid()),
                None => ([Type::Ltree.oid(); 2], bool_),
            }
        }
        "citext" => {
            let citext = Type::Citext.oid();
            let pattern = symbol.contains('~') && right != Type::Unknown.oid();
            ([citext, if pattern { right } else { citext }], bool_)
        }
        "hstore" => {
            let h = Type::Hstore.oid();
            if left != h { return None; }
            let list = right == texts;
            match symbol {
                "->" if list => ([h, texts], texts),
                "->" => ([h, text], text),
                "?" => ([h, text], bool_),
                "?|" | "?&" => ([h, texts], bool_),
                "@>" | "<@" | "=" | "<>" => ([h, h], bool_),
                "-" if list => ([h, texts], h),
                "-" if right == text => ([h, text], h),
                "||" | "-" => ([h, h], h),
                _ => return None,
            }
        }
        _ => {
            let distance = symbol.contains("<-");
            ([text, text], if distance { Type::Float4.oid() } else { bool_ })
        }
    };
    Some((ext, args, result))
}

/// The comparison or pattern that `symbol` writes with an extension's schema.
/// Without the database, which is how a stored expression is bound, the schema
/// was checked when the text was written.
pub(crate) fn typed_operator<'a>(db: Option<&Engine>, symbol: &'a str, left: Type, right: Type) -> Option<&'a str> {
    let (space, local) = operator_parts(symbol);
    if space.is_none() || !matches!(local, "=" | "<>" | "<" | "<=" | ">" | ">=" | "~" | "~*" | "!~" | "!~*"
        | "~~" | "~~*" | "!~~" | "!~~*") { return None; }
    match db {
        Some(db) => db.extension_type_operator(symbol, Some(left), right),
        None => member_operator(local, Some(left.oid()), right.oid()).map(|_| local),
    }
}

/// Whether `ext` has a function called `name`.
fn has_function(ext: &str, name: &str) -> bool {
    if ext == crate::tablefunc::NAME { return crate::tablefunc::is_name(name); }
    if ext == "hstore" && (crate::hstore_ext::SETS.contains(&name) || matches!(name, "hstore" | "populate_record")) {
        return true;
    }
    crate::extensions::all_routines().any(|f| f.ext == ext && f.name == name)
}

impl Engine {
    pub(crate) fn extension_schema(&self, ext: &str) -> u32 {
        if ext == "plpgsql" { return 11; }
        self.objects.statistics.placed.get(ext).map_or(PUBLIC, |p| p.1)
    }

    /// Text that was checked when it was written: a view, default or rule.
    fn stored_text(&self) -> bool { self.rebinding() || self.path_now().is_some() }

    /// Binds a stored expression again where it needs the database, so that the
    /// names in it still reach an extension that has since moved.
    pub(crate) fn as_stored<T>(&self, bind: impl FnOnce() -> T) -> T {
        if self.path_now().is_some() { return bind(); }
        let path = Some(Arc::new(self.session_path(true)));
        self.under_path(&path, bind)
    }

    /// Whether the text being bound reaches the objects of `ext`: by `space`,
    /// the schema a name was qualified with, or else through the search path.
    pub(crate) fn extension_reached(&self, ext: &str, space: Option<&str>) -> bool {
        if !self.extension_installed(ext) { return false; }
        if self.stored_text() { return true; }
        let schema = self.extension_schema(ext);
        match space {
            Some(s) => self.space_id(s) == Some(schema),
            None => self.path_ids(true).contains(&schema),
        }
    }

    /// Whether `space\0name` is an extension's function. Naming its schema
    /// needs USAGE on it.
    pub(crate) fn extension_function_in(&self, space: &str, name: &str) -> Result<bool, SqlError> {
        let mut installed = self.objects.statistics.extensions.keys();
        // A stored text still names the schema its extension has since left.
        if self.stored_text() { return Ok(installed.any(|e| has_function(e, name))); }
        let Some(schema) = self.space_id(space) else { return Ok(false) };
        let found = installed.any(|e| self.extension_schema(e) == schema && has_function(e, name));
        if found { self.require(schema, "schema", space, "usage")?; }
        Ok(found)
    }

    /// Whether a routine of the user's own has this qualified name.
    pub(crate) fn extension_shadowed(&self, space: &str, name: &str) -> bool {
        let Some(schema) = self.space_id(space) else { return false };
        self.objects.functions.values().any(|f| f.schema == schema && f.name == name)
    }

    /// Whether `schema.symbol` names an operator of an extension.
    pub(crate) fn extension_operator(&self, symbol: &str) -> bool {
        let (Some(space), symbol) = operator_parts(symbol) else { return false };
        [("pg_trgm", crate::extensions::OPERATORS.as_slice()), ("hstore", crate::hstore_ext::OPERATORS.as_slice()),
            ("ltree", crate::ltree_ext::OPERATORS.as_slice())].iter()
            .any(|(ext, list)| list.contains(&symbol) && self.extension_reached(ext, Some(space)))
    }

    /// The plain operator that `schema.symbol` means over these operands,
    /// when it names an extension's by its schema.
    pub(crate) fn extension_type_operator<'a>(&self, symbol: &'a str, left: Option<Type>, right: Type)
        -> Option<&'a str> {
        let (Some(space), local) = operator_parts(symbol) else { return None };
        let ext = member_operator(local, left.map(Type::oid), right.oid())?;
        self.extension_reached(ext, Some(space)).then_some(local)
    }

    /// An operator as stored text is shown: with the schema of its extension
    /// when the session's path does not reach it.
    pub(crate) fn extension_operator_shown(&self, symbol: &str, left: Option<u32>, right: u32) -> String {
        let schema = member_operator(symbol, left, right).filter(|ext| self.extension_installed(ext))
            .map(|ext| self.extension_schema(ext));
        match schema.filter(|s| !self.session_path(true).contains(s)) {
            Some(s) => format!("OPERATOR({}.{})", crate::system::quote(self.space_name(s)), symbol),
            None => symbol.to_string(),
        }
    }

    /// `name` of an object of `ext`, qualified when the session's path does
    /// not reach it.
    pub(crate) fn extension_shown(&self, ext: &str, name: &str) -> String {
        let schema = self.extension_schema(ext);
        if self.session_path(true).contains(&schema) { crate::system::quote(name) }
        else { format!("{}.{}", crate::system::quote(self.space_name(schema)), crate::system::quote(name)) }
    }

    /// How `format_type` names citext, hstore and their arrays.
    pub(crate) fn extension_type_label(&self, oid: u32) -> Option<String> {
        [("citext", "citext", Type::Citext), ("hstore", "hstore", Type::Hstore), ("ltree", "ltree", Type::Ltree),
            ("ltree", "lquery", Type::Lquery), ("ltree", "ltxtquery", Type::Ltxtquery)].into_iter().find_map(|(ext, name, ty)| {
            let array = oid == ty.array().oid();
            if (oid != ty.oid() && !array) || !self.extension_installed(ext) { return None; }
            Some(format!("{}{}", self.extension_shown(ext, name), if array { "[]" } else { "" }))
        })
    }

    /// Whether the operator classes of extensions that `written` names are
    /// reached as they are named. The class a column takes by default is found
    /// by its type, whatever the path.
    pub(crate) fn classes_reached(&self, written: &sql::Access, resolved: &crate::methods::Access) -> Result<(), SqlError> {
        for (n, (name, &class)) in written.opclasses.iter().zip(&resolved.classes).enumerate() {
            let Some(name) = name else { continue };
            let space = written.class_schemas.get(n).and_then(|s| s.as_deref());
            let mut one = resolved.clone();
            one.classes = vec![class];
            let missed = ["btree_gin", "btree_gist", "pg_trgm", "hstore", "bloom", "ltree"].into_iter()
                .any(|ext| crate::methods::extension_class(ext, &one).is_some() && !self.extension_reached(ext, space));
            if missed {
                return Err(SqlError::new("42704", format!("operator class \"{}\" does not exist for access method \"{}\"",
                    name, written.method)));
            }
        }
        Ok(())
    }

    /// `pg_get_functiondef` of an extension's function.
    pub(crate) fn extension_source(&self, ext: &str, name: &str, result: &str, args: &str, source: &str,
        volatility: &str, parallel: bool) -> String {
        let flags = [match volatility { "i" => "IMMUTABLE ", "s" => "STABLE ", _ => "" },
            if parallel { "PARALLEL SAFE " } else { "" }, "STRICT"].concat();
        format!("CREATE OR REPLACE FUNCTION {}.{}({})\n RETURNS {}\n LANGUAGE c\n {}\nAS '$libdir/{}', $function${}$function$\n",
            crate::system::quote(self.space_name(self.extension_schema(ext))), crate::system::quote(name), args, result,
            flags, ext, source)
    }

    /// The extensions that are in `schema`, with their record ids.
    pub(crate) fn extensions_in(&self, schema: u32) -> Vec<(String, u32)> {
        self.objects.statistics.extensions.iter()
            .filter(|(name, _)| self.extension_schema(name) == schema)
            .map(|(name, e)| (name.clone(), e.0)).collect()
    }

    /// Records that `ext` is in `schema`. `public` needs no record.
    pub(crate) fn place_extension(&mut self, ext: &str, schema: u32) -> Result<(), SqlError> {
        let old = self.objects.statistics.placed.get(ext).map(|p| p.0);
        if schema == PUBLIC {
            if let Some(id) = old {
                self.tx_mut()?.catalog_delete(id)?;
                Arc::make_mut(&mut self.objects.statistics.placed).remove(ext);
            }
            return Ok(());
        }
        let id = match old { Some(id) => id, None => self.tx_mut()?.catalog_oid()? };
        let bytes = statistics::encode_placed(ext, schema)?;
        self.tx_mut()?.catalog_put(id, &bytes)?;
        Arc::make_mut(&mut self.objects.statistics.placed).insert(ext.to_string(), (id, schema));
        Ok(())
    }

    /// Where CREATE EXTENSION puts `ext`.
    pub(crate) fn extension_target(&self, ext: &str, schema: Option<&str>) -> Result<u32, SqlError> {
        let id = match schema {
            Some(s) => self.required_schema(s)?,
            None => self.path_ids(false).first().copied().ok_or_else(||
                SqlError::new("3F000", "no schema has been selected to create in".to_string()))?,
        };
        if let Some(taken) = self.tablefunc_name_taken(id).filter(|_| ext == crate::tablefunc::NAME) {
            return Err(SqlError::new("42710", format!("type \"{}\" already exists", taken)));
        }
        Ok(id)
    }

    /// ALTER EXTENSION ... SET SCHEMA and ... UPDATE.
    pub(crate) fn alter_extension(&mut self, name: &str, schema: Option<&str>, version: Option<&str>)
        -> Result<QueryResult, SqlError> {
        let result = QueryResult::command("ALTER EXTENSION".to_string());
        let installed = match name {
            "plpgsql" => Some("1.0".to_string()),
            _ => self.objects.statistics.extensions.get(name).map(|e| e.1.clone()),
        };
        let Some(installed) = installed else {
            return Err(SqlError::new("42704", format!("extension \"{}\" does not exist", name)));
        };
        // The new schema is checked before the owner, as in PostgreSQL.
        let target = match schema {
            Some(s) => {
                let id = self.required_schema(s)?;
                self.require(id, "schema", s, "create")?;
                Some((id, s))
            }
            None => None,
        };
        // Every extension belongs to the bootstrap superuser.
        if !self.superuser() {
            return Err(SqlError::new("42501", format!("must be owner of extension {}", name)));
        }
        let Some((id, space)) = target else {
            let wanted = version.unwrap_or(&installed);
            if wanted != installed {
                return Err(SqlError::new("22023", format!(
                    "extension \"{}\" has no update path from version \"{}\" to version \"{}\"", name, installed, wanted)));
            }
            return Ok(result.with_notice("NOTICE", SqlError::new("00000",
                format!("version \"{}\" of extension \"{}\" is already installed", installed, name))));
        };
        if name == "plpgsql" {
            return Err(SqlError::new("0A000", format!("extension \"{}\" does not support SET SCHEMA", name)));
        }
        if id == self.extension_schema(name) { return Ok(result); }
        if name == crate::tablefunc::NAME {
            if let Some(taken) = self.tablefunc_name_taken(id) {
                return Err(SqlError::new("42710", format!("type \"{}\" already exists in schema \"{}\"", taken, space)));
            }
            crate::tablefunc::register(&mut self.objects.types, id);
        }
        self.place_extension(name, id)?;
        self.dirty = true;
        self.invalidate();
        Ok(result)
    }
}
