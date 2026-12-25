//! Full-text search as SQL sees it: the functions and operators on `tsvector` and `tsquery`.
//!
//! The `fts` crate has the meaning; this binds calls to it. A function whose configuration isn't
//! an argument reads `default_text_search_config`, so it is only stable.

use super::*;
use fts::{Config, Query, Vector};
use types::search::reg_value;
use types::Type::{self, Bool, Float4, Int2, Int4, Json, Jsonb, Regconfig, Regdictionary, Text, TsQuery, TsVector};

/// How the binder spells a call: the prefix, `pg_proc`'s volatility and the name.
const PREFIX: &str = "#ts:";

/// One way to call a function.
struct Routine {
    args: Vec<Type>,
    ret: Type,
    volatility: &'static str,
}

fn routine(args: Vec<Type>, ret: Type, volatility: &'static str) -> Routine {
    Routine { args, ret, volatility }
}

/// A function with and without the configuration as its first argument.
fn configured(args: &[Type], ret: Type) -> Vec<Routine> {
    let mut with = vec![Regconfig];
    with.extend_from_slice(args);
    vec![routine(args.to_vec(), ret, "s"), routine(with, ret, "i")]
}

/// `real[]`, which the rank functions take their weights as.
fn weights() -> Type {
    Float4.array()
}

fn routines(name: &str) -> Vec<Routine> {
    let text_array = Text.array();
    let plain = |args: &[Type], ret: Type| routine(args.to_vec(), ret, "i");
    match name {
        "to_tsvector" => {
            let mut all = configured(&[Text], TsVector);
            all.extend(configured(&[Jsonb], TsVector));
            all.extend(configured(&[Json], TsVector));
            all
        }
        "to_tsquery" | "plainto_tsquery" | "phraseto_tsquery" | "websearch_to_tsquery" => configured(&[Text], TsQuery),
        "ts_headline" => {
            let mut all = configured(&[Text, TsQuery], Text);
            all.extend(configured(&[Text, TsQuery, Text], Text));
            for document in [Json, Jsonb] {
                all.extend(configured(&[document, TsQuery], document));
                all.extend(configured(&[document, TsQuery, Text], document));
            }
            all
        }
        "json_to_tsvector" => configured(&[Json, Jsonb], TsVector),
        "jsonb_to_tsvector" => configured(&[Jsonb, Jsonb], TsVector),
        "get_current_ts_config" => vec![routine(Vec::new(), Regconfig, "s")],
        "ts_lexize" => vec![plain(&[Regdictionary, Text], text_array)],
        "ts_rank" | "ts_rank_cd" => vec![
            plain(&[TsVector, TsQuery], Float4),
            plain(&[TsVector, TsQuery, Int4], Float4),
            plain(&[weights(), TsVector, TsQuery], Float4),
            plain(&[weights(), TsVector, TsQuery, Int4], Float4),
        ],
        "setweight" => vec![plain(&[TsVector, Text], TsVector), plain(&[TsVector, Text, text_array], TsVector)],
        "strip" => vec![plain(&[TsVector], TsVector)],
        "length" => vec![plain(&[TsVector], Int4)],
        "numnode" => vec![plain(&[TsQuery], Int4)],
        "querytree" => vec![plain(&[TsQuery], Text)],
        "ts_delete" => vec![plain(&[TsVector, Text], TsVector), plain(&[TsVector, text_array], TsVector)],
        "ts_filter" => vec![plain(&[TsVector, text_array], TsVector)],
        "array_to_tsvector" => vec![plain(&[text_array], TsVector)],
        "tsvector_to_array" => vec![plain(&[TsVector], text_array)],
        "ts_rewrite" => vec![plain(&[TsQuery, TsQuery, TsQuery], TsQuery), routine(vec![TsQuery, Text], TsQuery, "v")],
        "tsquery_phrase" => vec![plain(&[TsQuery, TsQuery], TsQuery), plain(&[TsQuery, TsQuery, Int4], TsQuery)],
        "tsvector_concat" => vec![plain(&[TsVector, TsVector], TsVector)],
        "tsquery_and" | "tsquery_or" => vec![plain(&[TsQuery, TsQuery], TsQuery)],
        "tsquery_not" => vec![plain(&[TsQuery], TsQuery)],
        "ts_match_vq" => vec![plain(&[TsVector, TsQuery], Bool)],
        "ts_match_qv" => vec![plain(&[TsQuery, TsVector], Bool)],
        "ts_match_tt" => vec![routine(vec![Text, Text], Bool, "s")],
        "ts_match_tq" => vec![routine(vec![Text, TsQuery], Bool, "s")],
        _ => Vec::new(),
    }
}

/// Whether a bound call gives a new answer each time.
pub(crate) fn volatile(call: &str) -> bool {
    call.strip_prefix(PREFIX).is_some_and(|f| f.starts_with('v'))
}

/// Whether a bound call may answer differently in another session.
pub(crate) fn mutable(call: &str) -> bool {
    call.strip_prefix(PREFIX).is_some_and(|f| !f.starts_with('i'))
}

/// The function or operator that a bound call stands for.
pub(crate) fn called(call: &str) -> Option<&str> {
    call.strip_prefix(PREFIX).and_then(|f| f.get(2..))
}

/// The operator of a bound call that an index can serve.
pub(crate) fn symbol(call: &str) -> Option<&'static str> {
    match called(call)? {
        "ts_match_vq" | "ts_match_qv" => Some("@@"),
        "tsquery_contains" => Some("@>"),
        "tsquery_contained" => Some("<@"),
        _ => None,
    }
}

/// The same match with its operands the other way round.
pub(crate) fn swapped(call: &str) -> Option<String> {
    let other = match called(call) {
        Some("ts_match_vq") => "ts_match_qv",
        Some("ts_match_qv") => "ts_match_vq",
        Some("tsquery_contains") => "tsquery_contained",
        Some("tsquery_contained") => "tsquery_contains",
        _ => return None,
    };
    Some(format!("{PREFIX}i:{other}"))
}

fn accepts(from: Type, to: Type) -> Option<u32> {
    if from == to { Some(4) }
    else if from == Type::Unknown { Some(1) }
    else if bind::implicit_cast(from, to) { Some(2) }
    else { None }
}

fn bound(binder: &mut Binder, name: &str, args: Vec<Bound>, chosen: Routine, at: usize) -> Result<Bound, SqlError> {
    let call = format!("{PREFIX}{}:{name}", chosen.volatility);
    scalar::bind(binder, &call, args, chosen.args, chosen.ret, at)
}

/// Binds a call of a full-text function, or `None` if none takes these arguments.
pub(crate) fn call(binder: &mut Binder, name: &str, args: &mut Vec<Bound>, at: usize) -> Result<Option<Bound>, SqlError> {
    // `length` is also a function of strings.
    if name == "length" && !args.first().is_some_and(|a| a.ty == TsVector) {
        return Ok(None);
    }
    let mut matching: Vec<(u32, Routine)> = routines(name).into_iter().filter(|f| f.args.len() == args.len())
        .filter_map(|f| {
            let score = args.iter().zip(&f.args)
                .try_fold(0u32, |sum, (a, &t)| accepts(a.ty, t).map(|s| sum.saturating_add(s)))?;
            Some((score, f))
        })
        .collect();
    if matching.is_empty() {
        return Ok(None);
    }
    // PostgreSQL's rule for literals of unknown type: a position takes a string if any candidate
    // takes one there, and a call that no candidate then fits is ambiguous.
    let strings: Vec<bool> = args.iter().enumerate()
        .map(|(i, a)| a.ty == Type::Unknown && matching.iter().any(|m| m.1.args.get(i) == Some(&Text)))
        .collect();
    let fits = |f: &Routine| f.args.iter().zip(&strings).all(|(t, wanted)| !wanted || *t == Text);
    if matching.iter().any(|m| fits(&m.1)) {
        matching.retain(|m| fits(&m.1));
    }
    let top = matching.iter().map(|m| m.0).max();
    matching.retain(|m| Some(m.0) == top);
    if matching.len() > 1 && args.iter().any(|a| a.ty == Type::Unknown) {
        let types: Vec<&str> = args.iter().map(|a| a.ty.name()).collect();
        let message = format!("function {name}({}) is not unique", types.join(", "));
        let mut error = SqlError::at("42725", message, at);
        error.hint = Some("Could not choose a best candidate function. You might need to add explicit type casts.".to_string());
        return Err(error);
    }
    let Some((_, chosen)) = matching.into_iter().next() else { return Ok(None) };
    bound(binder, name, std::mem::take(args), chosen, at).map(Some)
}

/// The function behind an operator on these types, with its signature.
fn operator_function(symbol: &str, l: Type, r: Type) -> Option<&'static str> {
    let unknown = Type::Unknown;
    let pair = |a: Type, b: Type| (l == a || l == unknown) && (r == b || r == unknown) && (l == a || r == b);
    let string = |t: Type| matches!(t, Text | Type::Varchar | Type::Bpchar);
    Some(match symbol {
        "@@" if l == TsQuery && (r == TsVector || r == unknown) => "ts_match_qv",
        "@@" if l == unknown && r == TsVector => "ts_match_qv",
        "@@" if l == TsVector && (r == TsQuery || r == unknown) => "ts_match_vq",
        "@@" if (string(l) || l == unknown) && r == TsQuery => "ts_match_tq",
        "@@" if (string(l) || l == unknown) && (string(r) || r == unknown) => "ts_match_tt",
        "||" if pair(TsVector, TsVector) => "tsvector_concat",
        "||" if pair(TsQuery, TsQuery) => "tsquery_or",
        "&&" if pair(TsQuery, TsQuery) => "tsquery_and",
        "<->" if pair(TsQuery, TsQuery) => "tsquery_phrase",
        "@>" if pair(TsQuery, TsQuery) => "tsquery_contains",
        "<@" if pair(TsQuery, TsQuery) => "tsquery_contained",
        _ => return None,
    })
}

/// Binds `@@` and the other operators of full-text search.
pub(crate) fn operator(binder: &mut Binder, symbol: &str, l: &Bound, r: &Bound, at: usize) -> Result<Option<Bound>, SqlError> {
    let Some(name) = operator_function(symbol, l.ty, r.ty) else { return Ok(None) };
    let chosen = match name {
        "tsquery_contains" | "tsquery_contained" => routine(vec![TsQuery, TsQuery], Bool, "i"),
        "tsquery_phrase" => routine(vec![TsQuery, TsQuery], TsQuery, "i"),
        _ => match routines(name).into_iter().next() {
            Some(f) => f,
            None => return Ok(None),
        },
    };
    bound(binder, name, vec![l.clone(), r.clone()], chosen, at).map(Some)
}

/// `!! tsquery`.
pub(crate) fn negation(binder: &mut Binder, operand: Bound, at: usize) -> Result<Bound, SqlError> {
    bound(binder, "tsquery_not", vec![operand], routine(vec![TsQuery], TsQuery, "i"), at)
}

fn bad() -> SqlError {
    scalar::bad()
}

/// PostgreSQL warns about a `tsquery` literal that holds no lexeme.
pub(crate) fn note_literal(db: &Engine, value: &Value, input: &str, at: usize) {
    if matches!(value, Value::TsQuery(q) if q.is_empty()) {
        let message = format!("text-search query doesn't contain lexemes: \"{input}\"");
        db.inform(SqlError::at("00000", message, at));
    }
}

/// PostgreSQL shows the configuration that a stored full-text call names as a `regconfig`.
pub(crate) fn deparse_config(db: &Engine, name: &str, args: &mut [String]) {
    let takes = matches!(name, "to_tsvector" | "to_tsquery" | "plainto_tsquery" | "phraseto_tsquery"
        | "websearch_to_tsquery" | "ts_headline" | "json_to_tsvector" | "jsonb_to_tsvector");
    if !takes || args.len() < 2 {
        return;
    }
    let Some(first) = args.first_mut() else { return };
    let Some(literal) = first.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) else { return };
    if let Ok(config) = types::search::config(literal) {
        *first = format!("'{}'::regconfig", config.name());
    } else if db.configuration_written(literal).is_ok() {
        *first = format!("'{literal}'::regconfig");
    }
}

/// The configuration that `default_text_search_config` names.
pub(crate) fn current_config(db: &Engine) -> Result<Config, SqlError> {
    let name = db.settings.value("default_text_search_config").unwrap_or("pg_catalog.english");
    db.configuration_of(db.configuration_written(name)?)
}

fn config_value(db: &Engine, value: &Value) -> Result<Config, SqlError> {
    let Value::Enum(_, oid, _) = value else { return Err(bad()) };
    db.configuration_of(*oid)
}

/// Sends the notices of a full-text function to the client.
pub(crate) fn report(db: &Engine, notices: Vec<fts::Notice>) {
    for notice in notices {
        let code = if notice.message == "word is too long to be indexed" { "54000" } else { "00000" };
        let mut error = SqlError::new(code, notice.message);
        error.detail = notice.detail;
        db.inform(error);
    }
}

fn vector(value: Vector) -> Value {
    Value::TsVector(Box::new(value))
}

fn query(value: Query) -> Value {
    Value::TsQuery(Box::new(value))
}

/// The elements of a `text[]` argument.
fn items(value: &Value) -> Result<Vec<Option<String>>, SqlError> {
    let Value::Array(_, a) = value else { return Err(bad()) };
    Ok(a.unnest().map(|v| v.as_ref().and_then(types::format_text)).collect())
}

/// The lexemes of a `text[]` argument, which has no NULL.
fn lexemes(value: &Value) -> Result<Vec<String>, SqlError> {
    items(value)?.into_iter()
        .map(|v| v.ok_or_else(|| SqlError::new("22004", "lexeme array may not contain nulls".to_string())))
        .collect()
}

fn strings(list: Vec<String>) -> Result<Value, SqlError> {
    Ok(types::arrays::strings(list.into_iter().map(Some).collect())?)
}

fn weight(letter: &str) -> Result<u8, SqlError> {
    let mut chars = letter.chars();
    let first = chars.next();
    first.and_then(fts::vector::weight_letter).ok_or_else(|| {
        SqlError::new("22023", format!("unrecognized weight: \"{}\"", first.map_or(String::new(), String::from)))
    })
}

fn rank_weights(value: &Value) -> Result<[f32; 4], SqlError> {
    let Value::Array(_, a) = value else { return Err(bad()) };
    if a.shape().len() > 1 {
        return Err(SqlError::new("2202E", "array of weight must be one-dimensional".to_string()));
    }
    let list: Vec<Option<&Value>> = a.unnest().map(Option::as_ref).collect();
    if list.len() < 4 {
        return Err(SqlError::new("2202E", "array of weight is too short".to_string()));
    }
    if list.iter().any(Option::is_none) {
        return Err(SqlError::new("22004", "array of weight must not contain nulls".to_string()));
    }
    let mut out = fts::rank::DEFAULT_WEIGHTS;
    for (slot, v) in out.iter_mut().zip(list) {
        let Some(Value::Float4(w)) = v else { return Err(bad()) };
        if *w >= 0.0 {
            *slot = *w;
        }
        if *slot > 1.0 {
            return Err(SqlError::new("22023", "weight out of range".to_string()));
        }
    }
    Ok(out)
}

/// `to_tsvector` of a string or of the strings of a JSON document.
pub(crate) fn document(db: &Engine, config: Config, value: &Value) -> Result<Vector, SqlError> {
    search_documents::vector(db, config, value, search_documents::STRINGS)
}

/// The functions whose first argument may be a configuration.
fn with_config(db: &Engine, name: &str, a: &[Value]) -> Result<Value, SqlError> {
    use Value::Text as T;
    let explicit = matches!(a.first(), Some(Value::Enum(..)));
    let (config, rest) = match a.split_first() {
        Some((first, rest)) if explicit => (config_value(db, first)?, rest),
        _ => (current_config(db)?, a),
    };
    let mut notices = Vec::new();
    let value = match (name, rest) {
        ("to_tsvector", [text]) => vector(document(db, config, text)?),
        ("to_tsquery", [T(text)]) => query(fts::tsq::to_tsquery(config, text, &mut notices)?),
        ("plainto_tsquery", [T(text)]) => query(fts::tsq::plain(config, text, &mut notices)),
        ("phraseto_tsquery", [T(text)]) => query(fts::tsq::phrase(config, text, &mut notices)),
        ("websearch_to_tsquery", [T(text)]) => query(fts::tsq::web(config, text, &mut notices)),
        ("json_to_tsvector" | "jsonb_to_tsvector", [doc, filter]) => {
            vector(search_documents::filtered(db, config, doc, filter)?)
        }
        ("ts_headline", [doc, Value::TsQuery(q), options @ ..]) => {
            let options = match options {
                [T(options)] => fts::headline::Options::parse(options)?,
                _ => fts::headline::Options::default(),
            };
            match doc {
                T(text) => T(fts::headline::headline(config, text, q, &options, &mut notices)),
                _ => search_documents::headline(db, config, doc, q, &options)?,
            }
        }
        _ => return Err(bad()),
    };
    report(db, notices);
    Ok(value)
}

pub(crate) fn apply(db: &Engine, name: &str, a: &[Value]) -> Result<Value, SqlError> {
    use Value::{Array, Bool as B, Enum, Float4 as F, Int4 as I, Text as T, TsQuery as Q, TsVector as V};
    if a.iter().any(Value::is_null) {
        return Ok(Value::Null);
    }
    Ok(match (name, a) {
        ("to_tsvector" | "to_tsquery" | "plainto_tsquery" | "phraseto_tsquery" | "websearch_to_tsquery"
            | "ts_headline" | "json_to_tsvector" | "jsonb_to_tsvector", _) => with_config(db, name, a)?,
        ("get_current_ts_config", []) => db.regconfig(current_config(db)?.oid()),
        ("ts_lexize", [Enum(_, oid, _), T(word)]) => {
            let dictionary = fts::Dictionary::of_oid(*oid).ok_or_else(|| {
                SqlError::new("42704", format!("text search dictionary with OID {oid} does not exist"))
            })?;
            match dictionary {
                // A word that the filter leaves alone isn't recognized.
                fts::Dictionary::Unaccent => match fts::config::unaccented(word) {
                    Some(changed) => strings(vec![changed])?,
                    None => Value::Null,
                },
                _ => strings(dictionary.lexize(word).into_iter().collect())?,
            }
        }
        ("ts_rank" | "ts_rank_cd", _) => {
            let (weights, rest) = match a {
                [first @ Array(..), rest @ ..] => (rank_weights(first)?, rest),
                _ => (fts::rank::DEFAULT_WEIGHTS, a),
            };
            let (v, q, method) = match rest {
                [V(v), Q(q)] => (v, q, 0),
                [V(v), Q(q), I(method)] => (v, q, *method),
                _ => return Err(bad()),
            };
            if name == "ts_rank" {
                F(fts::rank::rank(&weights, v, q, method))
            } else {
                F(fts::rank::rank_cd(&weights, v, q, method))
            }
        }
        ("setweight", [V(v), T(letter)]) => vector(v.set_weight(weight(letter)?, None)),
        ("setweight", [V(v), T(letter), list]) => {
            let only: Vec<String> = items(list)?.into_iter().flatten().collect();
            vector(v.set_weight(weight(letter)?, Some(&only)))
        }
        ("strip", [V(v)]) => vector(v.strip()),
        ("length", [V(v)]) => I(v.words.len() as i32),
        ("numnode", [Q(q)]) => I(q.items.len() as i32),
        ("querytree", [Q(q)]) => T(q.querytree()),
        ("ts_delete", [V(v), T(word)]) => vector(v.delete(std::slice::from_ref(word))),
        ("ts_delete", [V(v), list]) => vector(v.delete(&items(list)?.into_iter().flatten().collect::<Vec<_>>())),
        ("ts_filter", [V(v), list]) => {
            let mut mask = 0u8;
            for letter in items(list)? {
                let letter = letter
                    .ok_or_else(|| SqlError::new("22004", "weight array may not contain nulls".to_string()))?;
                mask |= 1u8 << weight(&letter)?;
            }
            vector(v.filter(mask))
        }
        ("array_to_tsvector", [list]) => {
            let mut builder = fts::vector::Builder::default();
            for word in lexemes(list)? {
                if word.is_empty() {
                    let message = "lexeme array may not contain empty strings".to_string();
                    return Err(SqlError::new("22023", message));
                }
                builder.add(word, None);
            }
            vector(builder.finish())
        }
        ("tsvector_to_array", [V(v)]) => strings(v.words.iter().map(|w| w.text.clone()).collect())?,
        ("ts_rewrite", [Q(q), Q(target), Q(substitute)]) => query(q.rewrite(target, substitute)?),
        ("ts_rewrite", [Q(q), T(text)]) => query(search_documents::rewrite(db, q, text)?),
        ("tsquery_phrase", [Q(x), Q(y), rest @ ..]) => {
            let distance = match rest { [I(n)] => *n, _ => 1 };
            let distance = u16::try_from(distance).ok().filter(|d| *d <= fts::query::MAX_DISTANCE).ok_or_else(|| {
                SqlError::new("22023", "distance in phrase operator must be an integer value between zero and 16384 inclusive".to_string())
            })?;
            query(x.combine(y, fts::Item::Phrase(distance)))
        }
        ("tsvector_concat", [V(x), V(y)]) => vector(x.concat(y)),
        ("tsquery_and", [Q(x), Q(y)]) => query(x.combine(y, fts::Item::And)),
        ("tsquery_or", [Q(x), Q(y)]) => query(x.combine(y, fts::Item::Or)),
        ("tsquery_not", [Q(x)]) => query(x.not()),
        ("regconfig_in", [T(text)]) => db.search_object(Regconfig, text)?,
        ("tsquery_contains", [Q(x), Q(y)]) => B(x.contains(y)),
        ("tsquery_contained", [Q(x), Q(y)]) => B(y.contains(x)),
        ("ts_match_vq", [V(v), Q(q)]) | ("ts_match_qv", [Q(q), V(v)]) => B(q.matches(v)),
        ("ts_match_tq", [text, Q(q)]) => B(q.matches(&document(db, current_config(db)?, text)?)),
        ("ts_match_tt", [text, T(words)]) => {
            let config = current_config(db)?;
            let mut notices = Vec::new();
            let q = fts::tsq::plain(config, words, &mut notices);
            report(db, notices);
            B(q.matches(&document(db, config, text)?))
        }
        _ => return Err(bad()),
    })
}

/// The set-returning functions of full-text search.
pub(crate) fn supported(name: &str) -> bool {
    matches!(name, "ts_parse" | "ts_token_type" | "ts_debug" | "ts_stat")
}

/// The arguments and result columns of a set-returning function, or `None` if it isn't one here.
pub(crate) fn table(name: &str, args: &[Type]) -> Option<(Vec<Type>, Vec<(&'static str, Type)>)> {
    let first = args.first().copied();
    Some(match (name, args.len()) {
        ("unnest", 1) if first == Some(TsVector) => (
            vec![TsVector],
            vec![("lexeme", Text), ("positions", Int2.array()), ("weights", Text.array())],
        ),
        ("ts_parse", 2) => (vec![Text, Text], vec![("tokid", Int4), ("token", Text)]),
        // psql's `\dF+` and `\dFp+` name the parser by its OID.
        ("ts_token_type", 1) => (vec![if first == Some(Type::Int8) { Type::Int8 } else { Text }], vec![("tokid", Int4), ("alias", Text), ("description", Text)]),
        ("ts_debug", 1 | 2) => {
            let params = if args.len() == 1 { vec![Text] } else { vec![Regconfig, Text] };
            let columns = vec![
                ("alias", Text), ("description", Text), ("token", Text),
                ("dictionaries", Regdictionary.array()), ("dictionary", Regdictionary), ("lexemes", Text.array()),
            ];
            (params, columns)
        }
        ("ts_stat", 1 | 2) => (vec![Text; args.len()], vec![("word", Text), ("ndoc", Int4), ("nentry", Int4)]),
        _ => return None,
    })
}

fn parser(name: &str) -> Result<(), SqlError> {
    if matches!(name, "default" | "pg_catalog.default") {
        return Ok(());
    }
    Err(SqlError::new("42704", format!("text search parser \"{name}\" does not exist")))
}

fn token_types() -> Vec<Row> {
    fts::parser::TOKEN_TYPES.iter()
        .map(|(id, alias, about)| vec![Value::Int4(i32::from(*id)), Value::Text(alias.to_string()), Value::Text(about.to_string())])
        .collect()
}

/// `ts_stat`: how often each lexeme occurs in the vectors that a query returns.
fn statistics(db: &Engine, text: &str, mask: u8) -> Result<Vec<Row>, SqlError> {
    let wrong = || SqlError::new("22023", "ts_stat query must return one tsvector column".to_string());
    let mut statements = sql::parse(text)?;
    let (Some(sql::Statement::Select(select)), true) = (statements.pop(), statements.is_empty()) else {
        return Err(wrong());
    };
    let plan = db.plan(&select, None, None)?;
    if db.result_columns(&plan).len() != 1 {
        return Err(wrong());
    }
    let mut counts = std::collections::BTreeMap::<String, (i32, i32)>::new();
    for row in &plan.execute(&Execution::new(db), &[])? {
        db.check_cancel()?;
        let vector = match row.first() {
            Some(Value::TsVector(v)) => v,
            Some(Value::Null) => continue,
            _ => return Err(wrong()),
        };
        for word in &vector.words {
            let entries = if mask == 0 {
                word.positions.len().max(1)
            } else {
                word.positions.iter().filter(|p| mask & (1u8 << fts::vector::weight_of(**p)) != 0).count()
            };
            if entries == 0 {
                continue;
            }
            let count = counts.entry(word.text.clone()).or_default();
            count.0 = count.0.saturating_add(1);
            count.1 = count.1.saturating_add(i32::try_from(entries).unwrap_or(i32::MAX));
        }
    }
    Ok(counts.into_iter().map(|(word, (documents, entries))| {
        vec![Value::Text(word), Value::Int4(documents), Value::Int4(entries)]
    }).collect())
}

/// The rows of a set-returning function.
pub(crate) fn rows(db: &Engine, name: &str, a: &[Value]) -> Result<Vec<Row>, SqlError> {
    use Value::{Null, Text as T};
    Ok(match (name, a) {
        ("unnest", [Value::TsVector(v)]) => {
            let mut out = Vec::new();
            for word in &v.words {
                let (mut positions, mut letters) = (Null, Null);
                if !word.positions.is_empty() {
                    let places = word.positions.iter().map(|p| Value::Int2(fts::vector::place_of(*p) as i16)).collect();
                    positions = types::arrays::vector(Int2, places)?;
                    let weights = word.positions.iter().map(|p| {
                        ["D", "C", "B", "A"].get(usize::from(fts::vector::weight_of(*p))).map(|w| w.to_string())
                    });
                    letters = types::arrays::strings(weights.collect())?;
                }
                out.push(vec![T(word.text.clone()), positions, letters]);
            }
            out
        }
        ("ts_parse", [T(name), T(text)]) => {
            parser(name)?;
            fts::parser::parse(text).into_iter().map(|t| vec![Value::Int4(i32::from(t.kind)), T(t.text)]).collect()
        }
        ("ts_token_type", [T(name)]) => {
            parser(name)?;
            token_types()
        }
        ("ts_token_type", [Value::Int8(oid)]) => {
            if *oid != 3722 {
                return Err(SqlError::new("XX000", format!("cache lookup failed for text search parser {oid}")));
            }
            token_types()
        }
        ("ts_debug", _) => {
            let (config, text) = match a {
                [T(text)] => (current_config(db)?, text),
                [config, T(text)] => (config_value(db, config)?, text),
                _ => return Err(bad()),
            };
            let mut notices = Vec::new();
            let lexed = fts::config::lex(config, text, 0, &mut notices);
            report(db, notices);
            let mut out = Vec::new();
            for entry in lexed {
                let Some((_, alias, about)) = fts::parser::TOKEN_TYPES.iter().find(|t| t.0 == entry.token.kind)
                else { continue };
                let chain = config.chain(entry.token.kind);
                let list = chain.dictionaries().map(|d| reg_value(Regdictionary, d.oid())).collect();
                let list = types::arrays::vector(Regdictionary, list)?;
                // As PostgreSQL shows it: the first of them that knows the token, so a
                // filter that changes a word is the one named.
                let known = chain.dictionaries().find_map(|d| match d {
                    fts::Dictionary::Unaccent => fts::config::unaccented(&entry.token.text).map(|w| (d, vec![w])),
                    _ => Some((d, d.lexize(&entry.token.text).into_iter().collect())),
                });
                let (dictionary, lexemes) = match known {
                    Some((d, lexemes)) => (Some(reg_value(Regdictionary, d.oid())), strings(lexemes)?),
                    None => (None, Null),
                };
                out.push(vec![
                    T(alias.to_string()), T(about.to_string()), T(entry.token.text),
                    list, dictionary.unwrap_or(Null), lexemes,
                ]);
            }
            out
        }
        ("ts_stat", [T(text)]) => statistics(db, text, 0)?,
        ("ts_stat", [T(text), T(letters)]) => {
            let mask = letters.chars().filter_map(fts::vector::weight_letter).fold(0u8, |m, w| m | (1u8 << w));
            statistics(db, text, mask)?
        }
        _ => return Err(bad()),
    })
}
