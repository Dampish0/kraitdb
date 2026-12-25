//! Text search configurations made by `CREATE TEXT SEARCH CONFIGURATION`: their catalog entry,
//! the commands that change them, how their names are found and what depends on them.
//!
//! Stored expressions keep a configuration's name, so what finds the dependents reads for it.

use super::*;
use crate::extensions::Dependent;
use crate::system::quote;
use fts::{Chain, Config, Dictionary};
use plpgsql::{SearchChange, SearchCommand};
use std::collections::BTreeMap;
use types::search::{name_parts, reg_value};

pub(super) const TAG: u8 = 190;
const VERSION: u8 = 1;
/// pg_ts_config and pg_ts_dict.
pub(super) const CLASS: u32 = 3602;
const PARSER: u32 = 3722;
/// The functions whose first argument may name a configuration.
const TAKERS: [&str; 8] = ["to_tsvector", "to_tsquery", "plainto_tsquery", "phraseto_tsquery",
    "websearch_to_tsquery", "ts_headline", "json_to_tsvector", "jsonb_to_tsvector"];

#[derive(Clone)]
pub(super) struct TsConfig {
    pub schema: u32,
    pub name: String,
    /// The dictionaries of each mapped token type.
    pub maps: BTreeMap<u8, Vec<u32>>,
}

type Res<T> = Result<T, SqlError>;

fn invalid() -> SqlError {
    SqlError::new("XX001", "invalid text search configuration catalog entry".to_string())
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> Res<&'a [u8]> {
    let all: &'a [u8] = input;
    let head = all.get(..n).ok_or_else(invalid)?;
    *input = all.get(n..).ok_or_else(invalid)?;
    Ok(head)
}

fn byte(input: &mut &[u8]) -> Res<u8> {
    take(input, 1)?.first().copied().ok_or_else(invalid)
}

fn word(input: &mut &[u8]) -> Res<u32> {
    Ok(take(input, 4)?.iter().rev().fold(0u32, |n, &b| (n << 8) | u32::from(b)))
}

impl TsConfig {
    fn record(&self) -> Vec<u8> {
        let mut out = vec![TAG, VERSION];
        out.extend_from_slice(&self.schema.to_le_bytes());
        out.extend_from_slice(&(self.name.len() as u32).to_le_bytes());
        out.extend_from_slice(self.name.as_bytes());
        out.push(self.maps.len() as u8);
        for (&kind, dictionaries) in &self.maps {
            out.push(kind);
            out.push(dictionaries.len() as u8);
            for d in dictionaries {
                out.extend_from_slice(&d.to_le_bytes());
            }
        }
        out
    }

    fn table(&self, oid: u32) -> Config {
        let mut table = fts::config::Table::new(oid);
        for (&kind, dictionaries) in &self.maps {
            let found: Vec<Dictionary> = dictionaries.iter().filter_map(|&d| Dictionary::of_oid(d)).collect();
            table.set(kind, Chain::of(&found).unwrap_or(Chain::EMPTY));
        }
        Config::Custom(table)
    }
}

pub(super) fn load(objects: &mut functions_user::Catalog, oid: u32, bytes: &[u8]) -> Res<bool> {
    let [TAG, rest @ ..] = bytes else { return Ok(false); };
    let mut input: &[u8] = rest;
    if byte(&mut input)? != VERSION { return Err(invalid()); }
    let schema = word(&mut input)?;
    let length = usize::try_from(word(&mut input)?).map_err(|_| invalid())?;
    let name = String::from_utf8(take(&mut input, length)?.to_vec()).map_err(|_| invalid())?;
    let mut maps = BTreeMap::new();
    for _ in 0..byte(&mut input)? {
        let kind = byte(&mut input)?;
        let count = usize::from(byte(&mut input)?);
        if count > fts::config::MAX_CHAIN { return Err(invalid()); }
        let mut dictionaries = Vec::new();
        for _ in 0..count {
            let d = word(&mut input)?;
            if Dictionary::of_oid(d).is_none() { return Err(invalid()); }
            dictionaries.push(d);
        }
        maps.insert(kind, dictionaries);
    }
    if !input.is_empty() { return Err(invalid()); }
    objects.configurations.insert(oid, TsConfig { schema, name, maps });
    Ok(true)
}

fn invalid_setting(input: &str) -> SqlError {
    SqlError::new("22023", format!("invalid value for parameter \"default_text_search_config\": \"{input}\""))
}

fn missing(name: &str) -> SqlError {
    SqlError::new("42704", format!("text search configuration \"{}\" does not exist", name.replace('\0', ".")))
}

/// `schema\0name`, as the command parsers keep a name.
fn parts(name: &str) -> (Option<&str>, &str) {
    match name.split_once('\0') {
        Some((schema, rest)) => (Some(schema), rest),
        None => (None, name),
    }
}

fn kind_of(name: &str) -> Res<u8> {
    fts::parser::TOKEN_TYPES.iter().find(|t| t.1 == name).map(|t| t.0)
        .ok_or_else(|| SqlError::new("22023", format!("token type \"{name}\" does not exist")))
}

fn alias(kind: u8) -> &'static str {
    fts::parser::TOKEN_TYPES.iter().find(|t| t.0 == kind).map_or("", |t| t.1)
}

/// The configurations that an expression names in a literal.
fn named_in(e: &sql::Expr) -> Vec<String> {
    let mut e = e.clone();
    let mut pending = vec![&mut e];
    let mut found = Vec::new();
    while let Some(e) = pending.pop() {
        match &e.kind {
            ExprKind::Function { name, args, .. } if TAKERS.contains(&name.as_str()) && args.len() > 1 => {
                if let Some(ExprKind::String(s)) = args.first().map(|a| &a.kind) { found.push(s.clone()); }
            }
            ExprKind::Cast { operand, type_name, .. } if type_name.name == "regconfig" => {
                if let ExprKind::String(s) = &operand.kind { found.push(s.clone()); }
            }
            _ => {}
        }
        views::children(e, &mut pending, &mut Vec::new());
    }
    found
}

/// The same for the text of a view's query.
fn written_in(text: &str) -> Vec<String> {
    use sql::lexer::{tokenize, TokenKind};
    let Ok(tokens) = tokenize(text) else { return Vec::new(); };
    let at = |n: usize| tokens.get(n).map(|t| &t.kind);
    let mut found = Vec::new();
    for (n, t) in tokens.iter().enumerate() {
        let TokenKind::String(s) = &t.kind else { continue; };
        let call = n >= 2 && matches!(at(n - 1), Some(TokenKind::LParen))
            && matches!(at(n - 2), Some(TokenKind::Word { text, .. }) if TAKERS.contains(&text.as_str()));
        let cast = matches!(at(n.saturating_add(2)), Some(TokenKind::Word { text, .. }) if text == "regconfig");
        if call || cast { found.push(s.clone()); }
    }
    found
}

impl Engine {
    /// A user configuration of this name, looked up as SQL looks up names.
    fn configuration_in(&self, schema: Option<&str>, name: &str) -> Res<Option<u32>> {
        let builtin = || Config::named(name).map(Config::oid);
        let user = |space: u32| self.objects.configurations.iter()
            .find(|(_, c)| c.schema == space && c.name == name).map(|(&oid, _)| oid);
        Ok(match schema {
            Some("pg_catalog") => builtin(),
            Some(s) => user(self.required_schema(s)?),
            None => self.path_ids(true).into_iter().filter(|&s| s != temporary::TEMP)
                .find_map(|s| if s == 11 { builtin() } else { user(s) }),
        })
    }

    /// The configuration that a command names.
    fn configuration_named(&self, name: &str) -> Res<u32> {
        let (schema, short) = parts(name);
        self.configuration_in(schema, short)?.ok_or_else(|| missing(name))
    }

    /// The configuration that a text names, as `regconfig`'s input reads it.
    pub(crate) fn configuration_written(&self, input: &str) -> Res<u32> {
        let found = match name_parts(input).as_slice() {
            [name] => self.configuration_in(None, name)?,
            [schema, name] => self.configuration_in(Some(schema), name)?,
            _ => None,
        };
        found.ok_or_else(|| missing(input))
    }

    pub(crate) fn configuration_of(&self, oid: u32) -> Res<Config> {
        Config::of_oid(oid).or_else(|| self.objects.configurations.get(&oid).map(|c| c.table(oid)))
            .ok_or_else(|| SqlError::new("42704", format!("text search configuration with OID {oid} does not exist")))
    }

    /// Whether a configuration's bare name means it, or None if there is none.
    pub(super) fn configuration_visible(&self, oid: u32) -> Option<bool> {
        if Config::of_oid(oid).is_some() { return Some(true); }
        let c = self.objects.configurations.get(&oid)?;
        Some(self.configuration_in(None, &c.name).ok().flatten() == Some(oid))
    }

    /// A configuration as `regconfig` prints it.
    pub(super) fn configuration_label(&self, oid: u32) -> String {
        match (Config::of_oid(oid), self.objects.configurations.get(&oid)) {
            (Some(c), _) => c.name().to_string(),
            (None, Some(c)) if self.configuration_visible(oid) == Some(true) => quote(&c.name),
            (None, Some(c)) => format!("{}.{}", quote(self.space_name(c.schema)), quote(&c.name)),
            (None, None) if oid == 0 => "-".to_string(),
            (None, None) => oid.to_string(),
        }
    }

    /// A `regconfig` of this database: the objects of each database are numbered by itself.
    pub(super) fn regconfig(&self, oid: u32) -> Value {
        Value::Enum(Type::Regconfig.oid(), oid, self.configuration_label(oid))
    }

    /// Name the configurations in a row that was just read, whose columns at `at` hold them.
    /// What a row stores can be an earlier name, or only the number.
    pub(super) fn name_configurations(&self, at: &[usize], row: &mut [Value]) {
        for &n in at {
            match row.get_mut(n) {
                Some(Value::Enum(_, oid, label)) => *label = self.configuration_label(*oid),
                Some(Value::Array(element, array)) => {
                    let named = types::arrays::map(array, *element, |v| Ok(match v {
                        Value::Enum(_, oid, _) => self.regconfig(*oid),
                        other => other.clone(),
                    }));
                    if let (Ok(Value::Array(_, named)), Some(place)) = (named, row.get_mut(n)) {
                        if let Value::Array(_, array) = place { *array = named; }
                    }
                }
                _ => {}
            }
        }
    }

    /// The configuration that `default_text_search_config` names under the search path of
    /// `settings`, as `schema.name`.
    pub(super) fn configuration_setting(&self, settings: &crate::Settings, written: &str) -> Option<String> {
        let oid = match name_parts(written).as_slice() {
            [schema, name] => self.configuration_in(Some(schema), name).ok()??,
            [name] => settings.path_names().iter().find_map(|text| {
                let schema = if text == "$user" { &settings.user } else { text };
                self.configuration_in(Some(schema), name).ok().flatten()
            })?,
            _ => return None,
        };
        match self.objects.configurations.get(&oid) {
            Some(c) => Some(format!("{}.{}", types::search::quoted(self.space_name(c.schema)),
                types::search::quoted(&c.name))),
            None => types::search::config_setting(written),
        }
    }

    /// `SET default_text_search_config`, which takes only a configuration that this database has.
    pub(super) fn set_configuration(&self, settings: &mut crate::Settings, input: &str)
        -> Res<QueryResult> {
        const NAME: &str = "default_text_search_config";
        if name_parts(input).len() > 2 {
            return Err(SqlError::new("0A000",
                format!("cross-database references are not implemented: {input}")));
        }
        let done = settings.run("set", NAME, Some(input))?;
        match settings.value(NAME).map(str::to_string) {
            Some(written) if !written.starts_with("pg_catalog.") => {
                let found = self.configuration_setting(settings, &written).ok_or_else(|| invalid_setting(input))?;
                settings.run("set", NAME, Some(&found))
            }
            _ => Ok(done),
        }
    }

    /// Check the configuration that a login's settings name, now that the database is known.
    /// An error leaves the setting as it was, which names nothing here.
    pub(super) fn login_configuration(&self, settings: &mut crate::Settings) -> Res<()> {
        const NAME: &str = "default_text_search_config";
        let Some(written) = settings.value(NAME).map(str::to_string) else { return Ok(()); };
        if written.starts_with("pg_catalog.") { return Ok(()); }
        let found = self.configuration_setting(settings, &written).ok_or_else(|| invalid_setting(&written))?;
        if found != written { settings.set_default(NAME, &found, true)?; }
        Ok(())
    }

    /// The value of `'input'::regconfig` or `'input'::regdictionary`.
    pub(crate) fn search_object(&self, ty: Type, input: &str) -> Res<Value> {
        let text = input.trim();
        if ty == Type::Regconfig {
            let oid = match text.parse::<u32>() {
                Ok(oid) => oid,
                Err(_) if text == "-" => 0,
                Err(_) => self.configuration_written(input)?,
            };
            return Ok(self.regconfig(oid));
        }
        if text == "-" || text.parse::<u32>().is_ok() {
            return Ok(types::search::reg_parse(ty, text)?);
        }
        Ok(reg_value(ty, self.dictionary_named(input)?.oid()))
    }

    /// The dictionary of a written name; `unaccent` needs its extension.
    pub(crate) fn dictionary_named(&self, input: &str) -> Res<Dictionary> {
        let parts = name_parts(input);
        let found = match parts.as_slice() {
            [name] if name == "unaccent" => self.extension_installed("unaccent").then_some(Dictionary::Unaccent),
            [schema, name] if schema == "public" && name == "unaccent" =>
                self.extension_installed("unaccent").then_some(Dictionary::Unaccent),
            [name] => Dictionary::named(name),
            [schema, name] if schema == "pg_catalog" => Dictionary::named(name),
            _ => None,
        };
        found.ok_or_else(|| SqlError::new("42704", format!("text search dictionary \"{}\" does not exist",
            input.replace('\0', "."))))
    }

    fn command_dictionary(&self, name: &str) -> Res<u32> {
        Ok(self.dictionary_named(&name.split('\0').map(quote).collect::<Vec<_>>().join("."))?.oid())
    }

    fn put_configuration(&mut self, oid: u32, c: TsConfig) -> Res<()> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_put(oid, &c.record())?;
        self.objects.configurations.insert(oid, c);
        self.invalidate();
        Ok(())
    }

    fn name_taken(&self, schema: u32, name: &str) -> bool {
        self.objects.configurations.values().any(|c| c.schema == schema && c.name == name)
    }

    /// The configuration that a command changes, which its owner may.
    pub(super) fn owned_configuration(&self, name: &str) -> Res<(u32, TsConfig)> {
        let oid = self.configuration_named(name)?;
        let Some(c) = self.objects.configurations.get(&oid) else {
            return Err(SqlError::new("0A000",
                format!("changing the built-in text search configuration \"{}\" is not supported", parts(name).1)));
        };
        self.require_owner(oid, "text search configuration", &c.name)?;
        Ok((oid, c.clone()))
    }

    pub(super) fn search_command(&mut self, command: SearchCommand) -> Res<QueryResult> {
        match command {
            SearchCommand::Create(name, options) => self.create_configuration(&name, &options),
            SearchCommand::Drop(skip, name, cascade) => self.drop_configuration(&name, skip, cascade),
            SearchCommand::Alter(name, change) => self.alter_configuration(&name, change),
        }
    }

    fn create_configuration(&mut self, name: &str, options: &[(String, String)]) -> Res<QueryResult> {
        let q = functions_user::qualified(name);
        let schema = self.creation_schema(&q)?;
        let (mut parser, mut copy) = (None, None);
        for (key, value) in options {
            match key.as_str() {
                "parser" => parser = Some(value.as_str()),
                "copy" => copy = Some(value.as_str()),
                _ => return Err(SqlError::new("42601",
                    format!("text search configuration parameter \"{key}\" not recognized"))),
            }
        }
        let maps = match (parser, copy) {
            (Some(_), Some(_)) =>
                return Err(SqlError::new("42601", "cannot specify both PARSER and COPY options".to_string())),
            (None, None) => return Err(SqlError::new("42P17", "text search parser is required".to_string())),
            (Some(parser), None) => {
                if !matches!(parser, "default" | "pg_catalog\0default") {
                    return Err(SqlError::new("42704",
                        format!("text search parser \"{}\" does not exist", parser.replace('\0', "."))));
                }
                BTreeMap::new()
            }
            (None, Some(copy)) => {
                let from = self.configuration_named(copy)?;
                match self.objects.configurations.get(&from) {
                    Some(c) => c.maps.clone(),
                    None => {
                        let config = self.configuration_of(from)?;
                        fts::parser::TOKEN_TYPES.iter().filter_map(|&(kind, _, _)| {
                            let chain: Vec<u32> = config.chain(kind).dictionaries().map(Dictionary::oid).collect();
                            (!chain.is_empty()).then_some((kind, chain))
                        }).collect()
                    }
                }
            }
        };
        if self.name_taken(schema, &q.name) {
            return Err(SqlError::new("23505",
                "duplicate key value violates unique constraint \"pg_ts_config_cfgname_index\"".to_string())
                .with_detail(format!("Key (cfgname, cfgnamespace)=({}, {schema}) already exists.", q.name)));
        }
        let oid = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_oid()?;
        let owner = self.uid();
        self.put_configuration(oid, TsConfig { schema, name: q.name, maps })?;
        self.initial_acl(oid, "function", schema, owner)?;
        Ok(QueryResult::command("CREATE TEXT SEARCH CONFIGURATION".to_string()))
    }

    fn chain_of(&self, names: &[String]) -> Res<Vec<u32>> {
        if names.len() > fts::config::MAX_CHAIN {
            let message = format!("a token type takes at most {} dictionaries", fts::config::MAX_CHAIN);
            return Err(SqlError::new("54000", message));
        }
        names.iter().map(|n| self.command_dictionary(n)).collect()
    }

    fn alter_configuration(&mut self, name: &str, change: SearchChange) -> Res<QueryResult> {
        let mut result = QueryResult::command("ALTER TEXT SEARCH CONFIGURATION".to_string());
        let (oid, mut c) = self.owned_configuration(name)?;
        match change {
            SearchChange::Map(add, tokens, dictionaries) => {
                let kinds = tokens.iter().map(|t| kind_of(t)).collect::<Res<Vec<u8>>>()?;
                let chain = self.chain_of(&dictionaries)?;
                for kind in kinds {
                    if add && c.maps.contains_key(&kind) {
                        return Err(SqlError::new("23505",
                            "duplicate key value violates unique constraint \"pg_ts_config_map_index\"".to_string())
                            .with_detail(format!("Key (mapcfg, maptokentype, mapseqno)=({oid}, {kind}, 1) already exists.")));
                    }
                    c.maps.insert(kind, chain.clone());
                }
            }
            SearchChange::Replace(tokens, old, new) => {
                let kinds = tokens.iter().map(|t| kind_of(t)).collect::<Res<Vec<u8>>>()?;
                let (old, new) = (self.command_dictionary(&old)?, self.command_dictionary(&new)?);
                for (kind, chain) in c.maps.iter_mut() {
                    if kinds.is_empty() || kinds.contains(kind) {
                        for d in chain.iter_mut().filter(|d| **d == old) { *d = new; }
                    }
                }
            }
            SearchChange::Unmap(skip, tokens) => {
                for kind in tokens.iter().map(|t| kind_of(t)).collect::<Res<Vec<u8>>>()? {
                    if c.maps.remove(&kind).is_some() { continue; }
                    let message = format!("mapping for token type \"{}\" does not exist", alias(kind));
                    if !skip { return Err(SqlError::new("42704", message)); }
                    result = result.with_notice("NOTICE", SqlError::new("00000", format!("{message}, skipping")));
                }
            }
            SearchChange::Owner(role) => {
                self.change_owner(oid, "function", &c.name, &role, c.schema)?;
                self.invalidate();
                return Ok(result);
            }
            SearchChange::Rename(new) => {
                self.refuse_moving(oid)?;
                c.name = new;
                if self.name_taken(c.schema, &c.name) { return Err(self.name_exists(&c)); }
            }
            SearchChange::Schema(schema) => {
                let target = self.required_schema(&schema)?;
                if target == c.schema { return Ok(result); }
                namespace::allow(target)?;
                self.require(target, "schema", &schema, "create")?;
                self.refuse_moving(oid)?;
                c.schema = target;
                if self.name_taken(c.schema, &c.name) { return Err(self.name_exists(&c)); }
            }
        }
        self.put_configuration(oid, c)?;
        Ok(result)
    }

    fn name_exists(&self, c: &TsConfig) -> SqlError {
        SqlError::new("42710", format!("text search configuration \"{}\" already exists in schema \"{}\"",
            c.name, self.space_name(c.schema)))
    }

    /// Stored expressions keep the name, which therefore can't change under them.
    fn refuse_moving(&self, oid: u32) -> Res<()> {
        if self.configuration_dependents(oid).is_empty() { return Ok(()); }
        Err(SqlError::new("0A000", "cannot rename or move a text search configuration that stored expressions name".to_string()))
    }

    /// The stored objects that name a configuration, oldest first.
    pub(super) fn configuration_dependents(&self, oid: u32) -> Vec<Dependent> {
        let mut out: Vec<(u32, Dependent)> = Vec::new();
        let on = format!("text search configuration {}", self.configuration_label(oid));
        let names = |list: Vec<String>| list.iter().any(|n| self.configuration_written(n).ok() == Some(oid));
        let uses = |e: &sql::Expr| names(named_in(e));
        let qualified = |schema: u32, name: &str| format!("{}.{}", quote(self.space_name(schema)), quote(name));
        let found = |line: String, drop: String, rank: u8| Dependent { line: format!("{line} depends on {on}"), drop, routine: None, rank };
        for t in self.tables.values().filter(|t| t.oid >= 16384) {
            let table = qualified(t.schema, &t.name);
            let shown = self.reg_name(2205, t.oid);
            if let Some(view) = &t.view {
                if names(written_in(&view.source)) {
                    let kind = if view.materialized { "MATERIALIZED VIEW" } else { "VIEW" };
                    let drop = format!("DROP {kind} IF EXISTS {table} CASCADE");
                    out.push((t.oid, found(format!("{} {shown}", t.kind()), drop, 0)));
                }
                if !view.materialized { continue; }
            }
            for c in &t.columns {
                let column = quote(&c.name);
                if c.default.as_ref().is_some_and(uses) {
                    let drop = format!("ALTER TABLE IF EXISTS {table} ALTER COLUMN {column} DROP DEFAULT");
                    out.push((t.oid, found(format!("default value for column {} of table {shown}", c.name), drop, 2)));
                }
                if c.generated.as_ref().is_some_and(uses) {
                    let drop = format!("ALTER TABLE IF EXISTS {table} DROP COLUMN IF EXISTS {column} CASCADE");
                    out.push((t.oid, found(format!("column {} of table {shown}", c.name), drop, 3)));
                }
            }
            for rule in &t.rules {
                if matches!(&rule.test, constraints::Test::Check(e) if uses(e)) {
                    let drop = format!("ALTER TABLE IF EXISTS {table} DROP CONSTRAINT IF EXISTS {} CASCADE", quote(&rule.name));
                    out.push((rule.oid, found(format!("constraint {} on table {shown}", rule.name), drop, 1)));
                }
            }
            for x in &t.indexes {
                if x.extra.expressions.values().chain(&x.extra.predicate).any(|(e, _)| uses(e)) {
                    let drop = format!("DROP INDEX IF EXISTS {} CASCADE", qualified(t.schema, &x.spec.name));
                    out.push((x.oid, found(format!("index {}", self.reg_name(2205, x.oid)), drop, 1)));
                }
            }
        }
        out.sort_by_key(|d| d.0);
        out.into_iter().map(|d| d.1).collect()
    }

    /// The configurations that use `unaccent`, and what uses those, for `DROP EXTENSION`.
    pub(super) fn unaccent_dependents(&self) -> Vec<Dependent> {
        let mut out = Vec::new();
        for (&oid, c) in &self.objects.configurations {
            if !c.maps.values().any(|chain| chain.contains(&fts::config::UNACCENT_OID)) { continue; }
            let name = format!("{}.{}", quote(self.space_name(c.schema)), quote(&c.name));
            out.push(Dependent {
                line: format!("text search configuration {} depends on text search dictionary unaccent",
                    self.configuration_label(oid)),
                drop: format!("DROP TEXT SEARCH CONFIGURATION IF EXISTS {name} CASCADE"),
                routine: None,
                rank: 5,
            });
            out.extend(self.configuration_dependents(oid));
        }
        out
    }

    fn drop_configuration(&mut self, name: &str, skip: bool, cascade: bool) -> Res<QueryResult> {
        let mut result = QueryResult::command("DROP TEXT SEARCH CONFIGURATION".to_string());
        let oid = match self.owned_configuration(name) {
            Ok((oid, _)) => oid,
            Err(e) if skip && (e.code == "42704" || e.code == "3F000") => {
                let what = match self.schema_skipped(&functions_user::qualified(name)) {
                    Some(schema) => schema,
                    None => SqlError::new("00000", format!("{}, skipping", missing(name).message)),
                };
                return Ok(result.with_notice("NOTICE", what));
            }
            Err(e) => return Err(e),
        };
        let uses = self.configuration_dependents(oid);
        if !uses.is_empty() {
            let label = self.configuration_label(oid);
            let mut found = views::Cascade::default();
            for d in &uses {
                if let Some((object, on)) = d.line.split_once(" depends on ") {
                    found.add(object.to_string(), on);
                }
            }
            found.finish(cascade, Some(&format!("text search configuration {label}")), &mut result)?;
            self.drop_named(uses)?;
        }
        self.delete_configuration(oid)?;
        Ok(result)
    }

    fn drop_named(&mut self, mut uses: Vec<Dependent>) -> Res<()> {
        uses.sort_by_key(|d| d.rank);
        for d in &uses {
            let Some(statement) = sql::parse(&d.drop)?.pop() else { continue };
            self.run(&statement)?;
        }
        Ok(())
    }

    /// Removes a configuration and whatever still names it, as `DROP SCHEMA` does.
    pub(super) fn discard_configuration(&mut self, oid: u32) -> Res<()> {
        let uses = self.configuration_dependents(oid);
        self.drop_named(uses)?;
        self.delete_configuration(oid)
    }

    fn delete_configuration(&mut self, oid: u32) -> Res<()> {
        if self.objects.configurations.remove(&oid).is_none() { return Ok(()); }
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)?.catalog_delete(oid)?;
        self.remove_acl(oid)?;
        self.set_comment((CLASS, oid, 0), "")?;
        self.invalidate();
        Ok(())
    }

    /// The rows of the text search catalogs that are not built in.
    pub(super) fn search_rows(&self, name: &str, rows: &mut system::Rows) {
        let id = |n: u32| Value::Int8(i64::from(n));
        let text = |s: &str| Value::Text(s.to_string());
        let unaccent = self.extension_installed("unaccent");
        match name {
            "pg_ts_config" => for (&oid, c) in &self.objects.configurations {
                rows.push(&[("oid", id(oid)), ("cfgname", text(&c.name)), ("cfgnamespace", id(c.schema)),
                    ("cfgowner", id(self.owner_id(oid))), ("cfgparser", id(PARSER))]);
            },
            "pg_ts_config_map" => for (&oid, c) in &self.objects.configurations {
                for (&kind, chain) in &c.maps {
                    for (n, &dictionary) in (1i32..).zip(chain) {
                        rows.push(&[("mapcfg", id(oid)), ("maptokentype", Value::Int4(i32::from(kind))),
                            ("mapseqno", Value::Int4(n)), ("mapdict", id(dictionary))]);
                    }
                }
            },
            "pg_ts_dict" if unaccent => rows.push(&[("oid", id(fts::config::UNACCENT_OID)),
                ("dictname", text("unaccent")), ("dictnamespace", id(2200)), ("dictowner", id(10)),
                ("dicttemplate", id(16301)), ("dictinitoption", text("rules = 'unaccent'"))]),
            "pg_ts_template" if unaccent => rows.push(&[("oid", id(16301)), ("tmplname", text("unaccent")),
                ("tmplnamespace", id(2200)), ("tmplinit", id(16302)), ("tmpllexize", id(16303))]),
            _ => {}
        }
    }
}
