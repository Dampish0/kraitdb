//! What installed extensions provide: their functions (bound here, so they
//! don't exist until `CREATE EXTENSION`), what depends on them, and their
//! rows in the catalogs.
use super::*;
use system::quote;
use builtins::{aes, crypt, dmetaphone, fuzzy, hash, trgm, unaccent};
use builtins::uuid::{Entropy, Urandom, Uuid};
use sql::ExprKind;
use types::Type::{self, Bool, Bytea, Citext, Hstore, Int4, Json, Jsonb, Text, Uuid as Id};

/// One function of an extension. Its place in `ROUTINES` is its OID, so
/// new entries go at the end.
pub(crate) struct Routine {
    pub ext: &'static str,
    pub name: &'static str,
    pub args: &'static [Type],
    pub ret: Type,
    /// pg_proc's `provolatile`.
    pub volatility: &'static str,
}

/// A struct literal, not a `const fn`, which would need constant evaluation.
macro_rules! r {
    ($ext:expr, $name:expr, $args:expr, $ret:expr, $volatility:expr) => {
        Routine { ext: $ext, name: $name, args: $args, ret: $ret, volatility: $volatility }
    };
}

/// The longest string a function builds, as elsewhere in the server.
const MAX_STRING: usize = 1 << 29;

const UUID: &str = "uuid-ossp";
const CRYPTO: &str = "pgcrypto";
const CITEXT: &str = "citext";
const UNACCENT: &str = "unaccent";
const FUZZY: &str = "fuzzystrmatch";
const TRGM: &str = "pg_trgm";
const HSTORE: &str = "hstore";

/// pg_trgm's operators: the similarity tests, then the distances. Each
/// depends on a threshold setting or is a distance.
pub(crate) const OPERATORS: [&str; 10] = ["%", "<%", "%>", "<<%", "%>>", "<->", "<<->", "<->>", "<<<->", "<->>>"];
pub(crate) const FIRST_OID: u32 = 15520;
/// Every OID an extension object can have.
pub(crate) const OIDS: std::ops::Range<u32> = 15500..15600;

/// Built per use: a constant table of names would need constant evaluation
/// in this crate.
pub(crate) fn routines() -> [Routine; 68] {[
    r!(UUID, "uuid_generate_v1", &[], Id, "v"),
    r!(UUID, "uuid_generate_v1mc", &[], Id, "v"),
    r!(UUID, "uuid_generate_v3", &[Id, Text], Id, "i"),
    r!(UUID, "uuid_generate_v4", &[], Id, "v"),
    r!(UUID, "uuid_generate_v5", &[Id, Text], Id, "i"),
    r!(UUID, "uuid_nil", &[], Id, "i"),
    r!(UUID, "uuid_ns_dns", &[], Id, "i"),
    r!(UUID, "uuid_ns_oid", &[], Id, "i"),
    r!(UUID, "uuid_ns_url", &[], Id, "i"),
    r!(UUID, "uuid_ns_x500", &[], Id, "i"),
    r!(CRYPTO, "digest", &[Text, Text], Bytea, "i"),
    r!(CRYPTO, "digest", &[Bytea, Text], Bytea, "i"),
    r!(CRYPTO, "hmac", &[Text, Text, Text], Bytea, "i"),
    r!(CRYPTO, "hmac", &[Bytea, Bytea, Text], Bytea, "i"),
    r!(CRYPTO, "gen_random_bytes", &[Int4], Bytea, "v"),
    r!(CRYPTO, "crypt", &[Text, Text], Text, "i"),
    r!(CRYPTO, "gen_salt", &[Text], Text, "v"),
    r!(CRYPTO, "gen_salt", &[Text, Int4], Text, "v"),
    r!(CRYPTO, "encrypt", &[Bytea, Bytea, Text], Bytea, "i"),
    r!(CRYPTO, "decrypt", &[Bytea, Bytea, Text], Bytea, "i"),
    r!(CRYPTO, "encrypt_iv", &[Bytea, Bytea, Bytea, Text], Bytea, "i"),
    r!(CRYPTO, "decrypt_iv", &[Bytea, Bytea, Bytea, Text], Bytea, "i"),
    // citext's case-insensitive forms of the string functions.
    r!(CITEXT, "replace", &[Citext, Citext, Citext], Text, "i"),
    r!(CITEXT, "split_part", &[Citext, Citext, Int4], Text, "i"),
    r!(CITEXT, "strpos", &[Citext, Citext], Int4, "i"),
    r!(CITEXT, "translate", &[Citext, Citext, Text], Text, "i"),
    r!(UNACCENT, "unaccent", &[Text], Text, "s"),
    // The first argument is a regdictionary in PostgreSQL.
    r!(UNACCENT, "unaccent", &[Text, Text], Text, "s"),
    r!(FUZZY, "difference", &[Text, Text], Int4, "i"),
    r!(FUZZY, "dmetaphone", &[Text], Text, "i"),
    r!(FUZZY, "dmetaphone_alt", &[Text], Text, "i"),
    r!(FUZZY, "levenshtein", &[Text, Text], Int4, "i"),
    r!(FUZZY, "levenshtein", &[Text, Text, Int4, Int4, Int4], Int4, "i"),
    r!(FUZZY, "levenshtein_less_equal", &[Text, Text, Int4], Int4, "i"),
    r!(FUZZY, "levenshtein_less_equal", &[Text, Text, Int4, Int4, Int4, Int4], Int4, "i"),
    r!(FUZZY, "metaphone", &[Text, Int4], Text, "i"),
    r!(FUZZY, "soundex", &[Text], Text, "i"),
    r!(FUZZY, "text_soundex", &[Text], Text, "i"),
    r!(TRGM, "set_limit", &[Type::Float4], Type::Float4, "v"),
    r!(TRGM, "show_limit", &[], Type::Float4, "s"),
    r!(TRGM, "show_trgm", &[Text], Type::Array(25), "i"),
    r!(TRGM, "similarity", &[Text, Text], Type::Float4, "i"),
    r!(TRGM, "strict_word_similarity", &[Text, Text], Type::Float4, "i"),
    r!(TRGM, "word_similarity", &[Text, Text], Type::Float4, "i"),
    r!(HSTORE, "hstore", &[Type::Array(25)], Hstore, "i"),
    r!(HSTORE, "hstore", &[Type::Array(25), Type::Array(25)], Hstore, "i"),
    r!(HSTORE, "hstore", &[Text, Text], Hstore, "i"),
    r!(HSTORE, "fetchval", &[Hstore, Text], Text, "i"),
    r!(HSTORE, "slice", &[Hstore, Type::Array(25)], Hstore, "i"),
    r!(HSTORE, "slice_array", &[Hstore, Type::Array(25)], Type::Array(25), "i"),
    r!(HSTORE, "exist", &[Hstore, Text], Bool, "i"),
    r!(HSTORE, "defined", &[Hstore, Text], Bool, "i"),
    r!(HSTORE, "exists_any", &[Hstore, Type::Array(25)], Bool, "i"),
    r!(HSTORE, "exists_all", &[Hstore, Type::Array(25)], Bool, "i"),
    r!(HSTORE, "delete", &[Hstore, Text], Hstore, "i"),
    r!(HSTORE, "delete", &[Hstore, Type::Array(25)], Hstore, "i"),
    r!(HSTORE, "delete", &[Hstore, Hstore], Hstore, "i"),
    r!(HSTORE, "hs_concat", &[Hstore, Hstore], Hstore, "i"),
    r!(HSTORE, "hs_contains", &[Hstore, Hstore], Bool, "i"),
    r!(HSTORE, "hs_contained", &[Hstore, Hstore], Bool, "i"),
    r!(HSTORE, "akeys", &[Hstore], Type::Array(25), "i"),
    r!(HSTORE, "avals", &[Hstore], Type::Array(25), "i"),
    r!(HSTORE, "hstore_to_array", &[Hstore], Type::Array(25), "i"),
    r!(HSTORE, "hstore_to_matrix", &[Hstore], Type::Array(25), "i"),
    r!(HSTORE, "hstore_to_json", &[Hstore], Json, "i"),
    r!(HSTORE, "hstore_to_jsonb", &[Hstore], Jsonb, "i"),
    r!(HSTORE, "hstore_to_json_loose", &[Hstore], Json, "i"),
    r!(HSTORE, "hstore_to_jsonb_loose", &[Hstore], Jsonb, "i"),
]}

/// pgcrypto's OpenPGP functions, which exist only to say so.
const PGP: [&str; 9] = ["armor", "dearmor", "pgp_key_id", "pgp_sym_encrypt", "pgp_sym_decrypt",
    "pgp_sym_encrypt_bytea", "pgp_sym_decrypt_bytea", "pgp_pub_encrypt", "pgp_pub_decrypt"];

/// How the binder spells a call of an extension function.
pub(crate) const PREFIX: &str = "#x:";

fn routine(name: &str) -> Option<Routine> { all_routines().find(|f| f.name == name) }

/// The routines of every table here but tablefunc's.
pub(crate) fn all_routines() -> impl Iterator<Item = Routine> {
    routines().into_iter().chain(crate::ltree_ext::routines())
}

/// The same with their OIDs.
fn numbered() -> impl Iterator<Item = (u32, Routine)> {
    (FIRST_OID..).zip(routines()).chain((crate::ltree_ext::FIRST_OID..).zip(crate::ltree_ext::routines()))
}

/// Whether a bound call gives a new answer each time.
pub(crate) fn volatile(call: &str) -> bool {
    call.strip_prefix(PREFIX).and_then(routine).map_or(false, |f| f.volatility == "v")
}

/// Whether a bound call may answer differently in another session.
pub(crate) fn mutable(call: &str) -> bool {
    // pg_trgm's tests read a threshold setting.
    call.strip_prefix(PREFIX).is_some_and(|n| OPERATORS.contains(&n)) || call.strip_prefix(PREFIX).and_then(routine).map_or(false, |f| f.volatility != "i")
}

fn accepts(from: Type, to: Type) -> Option<u32> {
    if from == to { Some(3) }
    // An unknown literal goes to the string overload.
    else if from == Type::Unknown { Some(if to == Text { 2 } else { 1 }) }
    else if bind::implicit_cast(from, to) { Some(1) }
    else { None }
}

/// Binds a call of an installed extension's function, or `None` if no such
/// function takes these arguments. A stored expression that is rebound
/// without a session was checked when it was written.
pub(crate) fn call(binder: &mut Binder, name: &str, args: &mut Vec<Bound>, at: usize) -> Result<Option<Bound>, SqlError> {
    let (space, name) = crate::extension_schemas::split(name);
    if let (Some(s), Some(db)) = (space, binder.engine) {
        if !db.extension_function_in(s, name).map_err(|e| e.or_at(at))? { return Ok(None); }
    }
    if binder.engine.map_or(true, |db| db.extension_reached(HSTORE, space)) {
        if let Some(found) = crate::hstore_ext::record_call(binder, name, args, at)? { return Ok(Some(found)); }
    }
    let installed = |ext: &str| binder.engine.map_or(true, |db| db.extension_reached(ext, space));
    if PGP.contains(&name) && installed(CRYPTO) {
        return Err(SqlError::at("0A000", format!("function {} is not supported: rattleDB has no OpenPGP", name), at));
    }
    // PostgreSQL resolves the dictionary's name while it parses the call.
    if let Some(a) = args.first().filter(|_| name == "unaccent" && args.len() == 2 && installed(UNACCENT)) {
        if let Kind::Const(Value::Text(d)) = &a.kind { dictionary(d).map_err(|e| SqlError::at("42704", e.message, a.pos))?; }
    }
    let citext = args.first().is_some_and(|a| a.ty == Type::Citext);
    if citext { fold_patterns(name, args); }
    let mut best: Option<(u32, Routine)> = None;
    for f in all_routines().filter(|f| f.name == name && f.args.len() == args.len()) {
        // Unknown literals alone must keep meaning the built-in functions.
        if !installed(f.ext) || f.ext == CITEXT && !citext { continue; }
        let score = args.iter().zip(f.args).try_fold(0u32, |sum, (a, &t)| accepts(a.ty, t).map(|s| sum.saturating_add(s)));
        if let Some(score) = score {
            if best.as_ref().map_or(true, |b| score > b.0) { best = Some((score, f)); }
        }
    }
    let Some((_, f)) = best else { return Ok(None) };
    let args = std::mem::take(args);
    scalar::bind(binder, &format!("{}{}", PREFIX, f.name), args, f.args.to_vec(), f.ret, at).map(Some)
}

/// citext matches its regular expressions without regard to case.
fn fold_patterns(name: &str, args: &mut Vec<Bound>) {
    let flags = match name {
        "regexp_match" | "regexp_split_to_array" => 2,
        "regexp_replace" => 3,
        _ => return,
    };
    let Some(at) = args.first().map(|a| a.pos) else { return };
    let fold = Bound::new(Kind::Const(Value::Text("i".to_string())), Type::Text, at);
    match args.len().checked_sub(flags) {
        Some(0) => args.push(fold),
        Some(1) => {
            if let Some(given) = args.pop() {
                let pos = given.pos;
                args.push(Bound::new(Kind::Concat(Box::new(fold), Box::new(given)), Type::Text, pos));
            }
        }
        _ => {}
    }
}

/// Where `needle` first occurs in `text`, ignoring case, as a byte offset.
/// Folding keeps lengths, so the offset is good for the original.
fn find_folded(text: &str, needle: &str) -> Option<usize> {
    text.to_ascii_lowercase().find(&needle.to_ascii_lowercase())
}

fn replace(text: &str, from: &str, to: &str, db: &Engine) -> Result<String, SqlError> {
    if from.is_empty() { return Ok(text.to_string()); }
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = find_folded(rest, from) {
        db.check_cancel()?;
        out.push_str(rest.get(..at).unwrap_or(""));
        out.push_str(to);
        rest = rest.get(at.saturating_add(from.len())..).unwrap_or("");
        if out.len() > MAX_STRING { return Err(SqlError::new("54000", "requested length too large".to_string())); }
    }
    out.push_str(rest);
    Ok(out)
}

fn split_part(text: &str, on: &str, field: i32) -> Result<String, SqlError> {
    if field == 0 { return Err(SqlError::new("22023", "field position must not be zero".to_string())); }
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some(at) = find_folded(rest, on).filter(|_| !on.is_empty()) {
        parts.push(rest.get(..at).unwrap_or(""));
        rest = rest.get(at.saturating_add(on.len())..).unwrap_or("");
    }
    parts.push(rest);
    let at = match usize::try_from(field) {
        Ok(n) => n.checked_sub(1),
        Err(_) => usize::try_from(field.unsigned_abs()).ok().and_then(|n| parts.len().checked_sub(n)),
    };
    Ok(at.and_then(|i| parts.get(i)).copied().unwrap_or("").to_string())
}

fn translate(text: &str, from: &str, to: &str) -> String {
    let from: Vec<char> = from.chars().map(|c| c.to_ascii_lowercase()).collect();
    let to: Vec<char> = to.chars().collect();
    text.chars().filter_map(|c| match from.iter().position(|&f| f == c.to_ascii_lowercase()) {
        Some(i) => to.get(i).copied(),
        None => Some(c),
    }).collect()
}

/// The only text search dictionary there is.
fn dictionary(name: &str) -> Result<(), SqlError> {
    if matches!(name, "unaccent" | "public.unaccent") { return Ok(()); }
    Err(SqlError::new("42704", format!("text search dictionary \"{}\" does not exist", name)))
}

/// `text` with the unaccent extension's default rules applied.
fn unaccented(db: &Engine, text: &str) -> Result<String, SqlError> {
    let mut out = String::new();
    for (n, c) in text.chars().enumerate() {
        if n % 4096 == 0 { db.check_cancel()?; }
        match unaccent::replacement(c) {
            Some(to) => out.push_str(to),
            None => out.push(c),
        }
        if out.len() > MAX_STRING { return Err(SqlError::new("54000", "requested length too large".to_string())); }
    }
    Ok(out)
}

fn random(count: usize) -> Result<Vec<u8>, SqlError> {
    let mut out = vec![0; count];
    Urandom.fill(&mut out)?;
    Ok(out)
}

/// A name-based UUID (RFC 9562 versions 3 and 5).
fn named(digest: Vec<u8>, version: u8) -> Result<Uuid, SqlError> {
    let mut b: Vec<u8> = digest.into_iter().take(16).collect();
    if let Some(v) = b.get_mut(6) { *v = (*v & 15) | (version << 4); }
    if let Some(v) = b.get_mut(8) { *v = (*v & 63) | 0x80; }
    Uuid::recv(&b)
}

/// A time-based UUID: 100 ns ticks since 1582-10-15, a random clock
/// sequence and a random node with the multicast bit, which no network card
/// has. rattleDB reads no MAC address, so `v1` is `v1mc` with a clock
/// sequence of its own.
fn timed(multicast_local: bool) -> Result<Uuid, SqlError> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| SqlError::new("XX000", "system clock is before 1970".to_string()))?;
    let ticks = u64::try_from(now.as_nanos() / 100).unwrap_or(0).wrapping_add(0x01b2_1dd2_1381_4000);
    let tail = random(8)?;
    let mut b = Vec::new();
    b.extend_from_slice(&(ticks as u32).to_be_bytes());
    b.extend_from_slice(&((ticks >> 32) as u16).to_be_bytes());
    b.extend_from_slice(&((((ticks >> 48) as u16) & 0x0fff) | 0x1000).to_be_bytes());
    b.extend_from_slice(&tail);
    if let Some(v) = b.get_mut(8) { *v = (*v & 63) | 0x80; }
    if let Some(v) = b.get_mut(10) { *v |= if multicast_local { 3 } else { 1 }; }
    Uuid::recv(&b)
}

fn namespace(last: u8) -> Result<Uuid, SqlError> {
    Uuid::recv(&[0x6b, 0xa7, 0xb8, last, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8])
}

type Digest = (fn(&[u8]) -> Vec<u8>, usize);

fn algorithm(name: &str) -> Result<Digest, SqlError> {
    Ok(match name.to_ascii_lowercase().as_str() {
        "md5" => (hash::md5_bytes, 64),
        "sha1" => (hash::sha1, 64),
        "sha224" => (hash::sha224, 64),
        "sha256" => (hash::sha256, 64),
        "sha384" => (hash::sha384, 128),
        "sha512" => (hash::sha512, 128),
        _ => return Err(SqlError::new("22023", format!("Cannot use \"{}\": No such hash algorithm", name))),
    })
}

/// `aes`, `aes-cbc` or `aes-ecb`, then optionally `/pad:pkcs` or `/pad:none`.
fn cipher(name: &str) -> Result<aes::Mode, SqlError> {
    let lower = name.to_ascii_lowercase();
    let (kind, pad) = lower.split_once('/').unwrap_or((&lower, "pad:pkcs"));
    let cbc = match kind {
        "aes" | "aes-cbc" | "rijndael" | "rijndael-cbc" => Some(true),
        "aes-ecb" | "rijndael-ecb" => Some(false),
        "bf" | "bf-cbc" | "bf-ecb" | "blowfish" | "des" | "des-cbc" | "des-ecb" | "3des" | "3des-cbc" | "3des-ecb" |
        "cast5" | "cast5-cbc" | "cast5-ecb" =>
            return Err(SqlError::new("0A000", format!("cipher \"{}\" is not supported: use aes", name))),
        _ => None,
    };
    let pkcs = match pad { "pad:pkcs" => Some(true), "pad:none" => Some(false), _ => None };
    match (cbc, pkcs) {
        (Some(cbc), Some(pkcs)) => Ok(aes::Mode { cbc, pkcs }),
        _ => Err(SqlError::new("22023", format!("Cannot use \"{}\": No such cipher algorithm", name))),
    }
}

/// Binds a pg_trgm operator on two strings, or `None` if it isn't one here.
pub(crate) fn operator(binder: &mut Binder, symbol: &str, l: &Bound, r: &Bound, at: usize) -> Result<Option<Bound>, SqlError> {
    let (space, symbol) = crate::extension_schemas::operator_parts(symbol);
    let Some(position) = OPERATORS.iter().position(|&o| o == symbol) else { return Ok(None) };
    if !l.ty.is_text() || !r.ty.is_text() || !binder.engine.map_or(true, |db| db.extension_reached(TRGM, space)) {
        return Ok(None);
    }
    let ret = if position < 5 { Type::Bool } else { Type::Float4 };
    scalar::bind(binder, &format!("{}{}", PREFIX, symbol), vec![l.clone(), r.clone()], vec![Text, Text], ret, at).map(Some)
}

/// The operator a bound call's name stands for, if it is one of pg_trgm's.
pub(crate) fn symbol(call: &str) -> Option<&'static str> {
    let name = call.strip_prefix(PREFIX)?;
    OPERATORS.into_iter().chain(crate::hstore_ext::OPERATORS).chain(crate::ltree_ext::OPERATORS).find(|&o| o == name)
}

fn threshold(db: &Engine, name: &str) -> f64 {
    db.settings.value(name).and_then(|v| v.parse().ok()).unwrap_or(1.0)
}

/// `%` and its relatives, and the distances.
fn trigram_operator(db: &Engine, symbol: &str, a: &str, b: &str) -> Result<Value, SqlError> {
    let cancel = || db.check_cancel();
    let words = |a: &str, b: &str, strict: bool| trgm::word_similarity(a, b, strict, &cancel);
    let score = match symbol {
        "%" | "<->" => trgm::similarity(a, b),
        "<%" | "<<->" => words(a, b, false)?,
        "%>" | "<->>" => words(b, a, false)?,
        "<<%" | "<<<->" => words(a, b, true)?,
        _ => words(b, a, true)?,
    };
    let limit = match symbol {
        "%" => "pg_trgm.similarity_threshold",
        "<%" | "%>" => "pg_trgm.word_similarity_threshold",
        "<<%" | "%>>" => "pg_trgm.strict_word_similarity_threshold",
        _ => return Ok(Value::Float4(1.0 - score)),
    };
    Ok(Value::Bool(f64::from(score) >= threshold(db, limit)))
}

/// Runs a bound extension function. All of them are strict.
pub(super) fn apply(db: &Engine, name: &str, a: &[Value]) -> Result<Value, SqlError> {
    use Value::{Bytea as B, Int4 as I, Null, Text as T};
    if let Some(done) = crate::ltree_ext::apply(db, name, a) { return done; }
    if let Some(done) = crate::hstore_ext::apply(db, name, a) { return done; }
    if a.iter().any(Value::is_null) { return Ok(Null); }
    let cancel = || db.check_cancel();
    Ok(match (name, a) {
        ("uuid_generate_v4", []) => Value::Uuid(builtins::uuid::gen_random_uuid()?),
        ("uuid_generate_v1", []) => Value::Uuid(timed(false)?),
        ("uuid_generate_v1mc", []) => Value::Uuid(timed(true)?),
        ("uuid_generate_v3" | "uuid_generate_v5", [Value::Uuid(space), T(text)]) => {
            let mut data = space.send().to_vec();
            data.extend_from_slice(text.as_bytes());
            let v3 = name == "uuid_generate_v3";
            Value::Uuid(named(if v3 { hash::md5_bytes(&data) } else { hash::sha1(&data) }, if v3 { 3 } else { 5 })?)
        }
        ("replace", [Value::Citext(text), Value::Citext(from), Value::Citext(to)]) => T(replace(text, from, to, db)?),
        ("split_part", [Value::Citext(text), Value::Citext(on), I(n)]) => T(split_part(text, on, *n)?),
        ("strpos", [Value::Citext(text), Value::Citext(needle)]) => I(match find_folded(text, needle) {
            Some(at) => i32::try_from(text.get(..at).map_or(0, |s| s.chars().count()).saturating_add(1)).unwrap_or(0),
            None => 0,
        }),
        ("translate", [Value::Citext(text), Value::Citext(from), T(to)]) => T(translate(text, from, to)),
        ("unaccent", [T(text)]) => T(unaccented(db, text)?),
        ("unaccent", [T(name), T(text)]) => {
            dictionary(name)?;
            T(unaccented(db, text)?)
        }
        ("difference", [T(x), T(y)]) => I(fuzzy::difference(x, y)),
        ("soundex" | "text_soundex", [T(x)]) => T(fuzzy::soundex(x)),
        ("metaphone", [T(x), I(n)]) => T(fuzzy::metaphone(x, *n)?),
        ("dmetaphone", [T(x)]) => T(dmetaphone::codes(x).0),
        ("dmetaphone_alt", [T(x)]) => T(dmetaphone::codes(x).1),
        ("levenshtein", [T(x), T(y)]) => I(fuzzy::levenshtein(x, y, 1, 1, 1, None)?),
        ("levenshtein", [T(x), T(y), I(i), I(d), I(s)]) => I(fuzzy::levenshtein(x, y, *i, *d, *s, None)?),
        ("levenshtein_less_equal", [T(x), T(y), I(max)]) => I(fuzzy::levenshtein(x, y, 1, 1, 1, Some(*max))?),
        ("levenshtein_less_equal", [T(x), T(y), I(i), I(d), I(s), I(max)]) =>
            I(fuzzy::levenshtein(x, y, *i, *d, *s, Some(*max))?),
        ("similarity", [T(x), T(y)]) => Value::Float4(trgm::similarity(x, y)),
        ("word_similarity", [T(x), T(y)]) => Value::Float4(trgm::word_similarity(x, y, false, &cancel)?),
        ("strict_word_similarity", [T(x), T(y)]) => Value::Float4(trgm::word_similarity(x, y, true, &cancel)?),
        ("show_trgm", [T(x)]) => {
            let items: Vec<_> = trgm::set(x).into_iter()
                .map(|t| Some(T(String::from_utf8_lossy(&t).into_owned()))).collect();
            let n = i32::try_from(items.len()).map_err(|_| SqlError::new("54000", "array size exceeds the maximum allowed".to_string()))?;
            Value::Array(Type::Text, Box::new(types::Array::new(if n == 0 { Vec::new() } else { vec![(n, 1)] }, items)?))
        }
        ("show_limit", []) => Value::Float4(threshold(db, "pg_trgm.similarity_threshold") as f32),
        ("set_limit", [Value::Float4(limit)]) => {
            db.set_config(&[T("pg_trgm.similarity_threshold".to_string()), T(limit.to_string()), Value::Bool(false)])?;
            Value::Float4(*limit)
        }
        (symbol, [T(x), T(y)]) if OPERATORS.contains(&symbol) => trigram_operator(db, symbol, x, y)?,
        ("uuid_nil", []) => Value::Uuid(Uuid::recv(&[0; 16])?),
        ("uuid_ns_dns", []) => Value::Uuid(namespace(0x10)?),
        ("uuid_ns_url", []) => Value::Uuid(namespace(0x11)?),
        ("uuid_ns_oid", []) => Value::Uuid(namespace(0x12)?),
        ("uuid_ns_x500", []) => Value::Uuid(namespace(0x14)?),
        ("digest", [T(data), T(kind)]) => B(algorithm(kind)?.0(data.as_bytes())),
        ("digest", [B(data), T(kind)]) => B(algorithm(kind)?.0(data)),
        ("hmac", [T(data), T(key), T(kind)]) => {
            let (f, block) = algorithm(kind)?;
            B(hash::hmac(f, block, key.as_bytes(), data.as_bytes()))
        }
        ("hmac", [B(data), B(key), T(kind)]) => {
            let (f, block) = algorithm(kind)?;
            B(hash::hmac(f, block, key, data))
        }
        ("gen_random_bytes", [I(n)]) => {
            let n = usize::try_from(*n).ok().filter(|n| (1..=1024).contains(n))
                .ok_or_else(|| SqlError::new("39000", "Length not in range".to_string()))?;
            B(random(n)?)
        }
        ("crypt", [T(password), T(salt)]) => T(crypt::crypt(password, salt, &cancel)?),
        ("gen_salt", [T(kind)]) => T(crypt::gen_salt(kind, 0, &random(16)?)?),
        ("gen_salt", [T(kind), I(rounds)]) => T(crypt::gen_salt(kind, *rounds, &random(16)?)?),
        ("encrypt", [B(data), B(key), T(kind)]) => B(aes::encrypt(data, key, &[], cipher(kind)?)?),
        ("decrypt", [B(data), B(key), T(kind)]) => B(aes::decrypt(data, key, &[], cipher(kind)?)?),
        ("encrypt_iv", [B(data), B(key), B(iv), T(kind)]) => B(aes::encrypt(data, key, iv, cipher(kind)?)?),
        ("decrypt_iv", [B(data), B(key), B(iv), T(kind)]) => B(aes::decrypt(data, key, iv, cipher(kind)?)?),
        _ => return Err(scalar::bad()),
    })
}

/// `name(type,type)`, as dependency reports print a function.
fn signature(f: &Routine) -> String {
    format!("function {}({})", f.name, f.args.iter().map(|t| t.name()).collect::<Vec<_>>().join(","))
}

/// The type an extension adds, with arrays of it.
fn provides(ext: &str, ty: Type) -> bool {
    let oid = ty.element().unwrap_or(ty).oid();
    ext == "citext" && oid == 15500 || ext == HSTORE && oid == 15502
        || ext == crate::ltree_ext::NAME && crate::ltree_ext::owns(ty)
        || ext == crate::tablefunc::NAME && crate::tablefunc::provides(ty)
}

/// Whether an object with this OID can be an extension's function.
pub(crate) fn member(oid: u32) -> bool {
    OIDS.contains(&oid) || crate::ltree_ext::OIDS.contains(&oid) || system::type_io::OIDS.contains(&oid) || crate::tablefunc::OIDS.contains(&oid)
}

/// An object that holds back `DROP EXTENSION`.
pub(super) struct Dependent {
    /// PostgreSQL's DETAIL line: the object, "depends on", what it uses.
    pub(super) line: String,
    /// The statement by which `CASCADE` drops the object; empty for a
    /// routine, and for what goes with another object.
    pub(super) drop: String,
    /// A routine is dropped by its OID, as its signature may name any type.
    pub(super) routine: Option<u32>,
    /// `CASCADE` drops in this order: views, then what hangs on a table,
    /// its columns, routines and types.
    pub(super) rank: u8,
}

/// The names of the types that `ext` adds.
fn type_names(ext: &str) -> &'static [&'static str] {
    match ext {
        "citext" => &["citext"],
        "hstore" => &["hstore"],
        "ltree" => &crate::ltree_ext::TYPE_NAMES,
        _ => &[],
    }
}

/// The first thing from `ext` that a stored expression uses.
fn used(ext: &str, e: &sql::Expr) -> Option<String> {
    let mut e = e.clone();
    let mut pending = vec![&mut e];
    while let Some(e) = pending.pop() {
        match &e.kind {
            ExprKind::Function { name, args, .. } => {
                let name = crate::extension_schemas::split(name).1;
                // The names of citext's functions are also those of built-in ones.
                let found = all_routines().filter(|f| f.ext == ext && ext != CITEXT && f.name == name)
                    .max_by_key(|f| f.args.len() == args.len());
                if let Some(f) = found { return Some(signature(&f)); }
            }
            ExprKind::Cast { type_name, .. } if type_name.name.trim_end_matches("[]").rsplit('.').next()
                .is_some_and(|w| type_names(ext).contains(&w)) => return Some(format!("type {}", ext)),
            ExprKind::Binary { op, left, right } if ext == TRGM => {
                // `%` is also modulo: only beside a string literal is it surely ours.
                let literal = matches!(left.kind, ExprKind::String(_)) || matches!(right.kind, ExprKind::String(_));
                let symbol = op.symbol();
                if OPERATORS.contains(&symbol) && (symbol != "%" || literal) {
                    return Some(format!("operator {}(text,text)", symbol));
                }
            }
            _ => {}
        }
        views::children(e, &mut pending, &mut Vec::new());
    }
    None
}

/// The same for SQL text: a view's query or a routine's body.
fn mentioned(ext: &str, text: &str) -> Option<String> {
    use sql::lexer::{tokenize, TokenKind};
    let tokens = tokenize(text).ok()?;
    let mut previous: Option<&str> = None;
    for (n, t) in tokens.iter().enumerate() {
        if let TokenKind::Op(symbol) = &t.kind {
            let literal = matches!(tokens.get(n.saturating_add(1)).map(|t| &t.kind), Some(TokenKind::String(_)));
            if ext == TRGM && OPERATORS.contains(&symbol.as_str()) && (symbol != "%" || literal) {
                return Some(format!("operator {}(text,text)", symbol));
            }
        }
        match &t.kind {
            TokenKind::Word { text: w, .. } => {
                if type_names(ext).contains(&w.as_str()) { return Some(format!("type {}", w)); }
                previous = Some(w);
            }
            TokenKind::LParen if ext == crate::tablefunc::NAME => {
                let rest = tokens.get(n.saturating_add(1)..).unwrap_or(&[]);
                if let Some(found) = previous.and_then(|w| crate::tablefunc::signature(w, arguments(rest))) {
                    return Some(found);
                }
                previous = None;
            }
            TokenKind::LParen => {
                if let Some(f) = previous.and_then(|w| all_routines().find(|f| f.ext == ext && ext != CITEXT && f.name == w)) {
                    return Some(signature(&f));
                }
                previous = None;
            }
            _ => previous = None,
        }
    }
    None
}

/// How many arguments a call has, from the tokens after its parenthesis.
fn arguments(tokens: &[sql::lexer::Token]) -> usize {
    use sql::lexer::TokenKind;
    let (mut depth, mut commas) = (0usize, 0usize);
    for t in tokens {
        match t.kind {
            TokenKind::LParen => depth = depth.saturating_add(1),
            TokenKind::RParen if depth == 0 => break,
            TokenKind::RParen => depth = depth.saturating_sub(1),
            TokenKind::Comma if depth == 0 => commas = commas.saturating_add(1),
            _ => {}
        }
    }
    commas.saturating_add(1)
}

impl Engine {
    /// The objects that keep `ext` from being dropped, oldest first, each
    /// with the line of PostgreSQL's DETAIL.
    pub(super) fn extension_dependents(&self, ext: &str) -> Vec<Dependent> {
        let mut out: Vec<(u32, Dependent)> = Vec::new();
        let qualified = |schema: u32, name: &str| format!("{}.{}", quote(self.space_name(schema)), quote(name));
        let found_in = |line: String, drop: String, rank: u8| Dependent { line, drop, routine: None, rank };
        for t in self.tables.values().filter(|t| t.oid >= 16384) {
            if let Some(view) = &t.view {
                // The statement views are read by name; other extensions by call.
                let found = if ext == statistics::statements::NAME {
                    view.source.to_ascii_lowercase().contains(ext).then(|| format!("view {}", ext))
                } else { mentioned(ext, &view.source) };
                let found = found.or_else(|| t.columns.iter().any(|c| provides(ext, c.ty)).then(|| format!("type {}", ext)));
                if let Some(what) = found {
                    let kind = if view.materialized { "MATERIALIZED VIEW" } else { "VIEW" };
                    let drop = format!("DROP {} IF EXISTS {} CASCADE", kind, qualified(t.schema, &t.name));
                    out.push((t.oid, found_in(format!("{} {} depends on {}", t.kind(), self.reg_name(2205, t.oid), what), drop, 0)));
                }
                if !view.materialized { continue; }
            }
            let table = qualified(t.schema, &t.name);
            let shown = self.reg_name(2205, t.oid);
            // PostgreSQL reports a table's columns last first.
            for c in t.columns.iter().rev() {
                // A partition's column goes with its parent's, and a
                // materialized view's with the view.
                let inherited = t.part.parent.is_some() || t.view.is_some();
                let column = format!("ALTER TABLE IF EXISTS {} DROP COLUMN IF EXISTS {} CASCADE", table, quote(&c.name));
                let column = if inherited { String::new() } else { column };
                if provides(ext, c.ty) {
                    let array = if c.ty.element().is_some() { "[]" } else { "" };
                    let line = format!("column {} of table {} depends on type {}{}", c.name, shown, ext, array);
                    out.push((t.oid, found_in(line, column.clone(), 3)));
                }
                // What goes with a column that is dropped is not reported.
                if let Some(what) = c.default.as_ref().filter(|_| !provides(ext, c.ty)).and_then(|e| used(ext, e)) {
                    let line = format!("default value for column {} of table {} depends on {}", c.name, shown, what);
                    let drop = format!("ALTER TABLE IF EXISTS {} ALTER COLUMN {} DROP DEFAULT", table, quote(&c.name));
                    out.push((t.oid, found_in(line, drop, 2)));
                }
                if let Some(what) = c.generated.as_ref().and_then(|e| used(ext, e)) {
                    let line = format!("column {} of table {} depends on {}", c.name, shown, what);
                    out.push((t.oid, found_in(line, column, 3)));
                }
            }
            for rule in &t.rules {
                if let constraints::Test::Check(e) = &rule.test {
                    let goes = self.bound_check(t, e).is_ok_and(|b| constraints::references(&b).iter()
                        .any(|&n| t.columns.get(n).is_some_and(|c| provides(ext, c.ty))));
                    if let Some(what) = used(ext, e).filter(|_| !goes) {
                        let line = format!("constraint {} on table {} depends on {}", rule.name, shown, what);
                        let drop = format!("ALTER TABLE IF EXISTS {} DROP CONSTRAINT IF EXISTS {} CASCADE",
                            table, quote(&rule.name));
                        out.push((rule.oid, found_in(line, drop, 1)));
                    }
                }
            }
            for x in &t.indexes {
                // An index on the extension's own columns goes with them.
                if !x.keys.is_empty() && x.keys.iter().all(|&k| t.columns.get(k).is_some_and(|c| provides(ext, c.ty))) {
                    continue;
                }
                let what = match x.extra.access.as_deref().and_then(|a| methods::extension_class(ext, a)) {
                    Some((class, method)) => Some(format!("operator class {} for access method {}", class, method)),
                    None => x.extra.expressions.values().chain(&x.extra.predicate).find_map(|(e, _)| used(ext, e)),
                };
                if let Some(what) = what {
                    let object = if x.extra.options.exclude { format!("constraint {} on table {}", x.spec.name, shown) }
                        else { format!("index {}", self.reg_name(2205, x.oid)) };
                    let drop = if x.extra.options.exclude {
                        format!("ALTER TABLE IF EXISTS {} DROP CONSTRAINT IF EXISTS {} CASCADE", table, quote(&x.spec.name))
                    } else { format!("DROP INDEX IF EXISTS {} CASCADE", qualified(t.schema, &x.spec.name)) };
                    out.push((x.oid, found_in(format!("{} depends on {}", object, what), drop, 1)));
                }
            }
        }
        for (&oid, f) in &self.objects.functions {
            let typed = f.args.iter().map(|a| a.ty).chain(f.outputs.iter().map(|o| o.1)).any(|t| provides(ext, t));
            let what = if typed { Some(format!("type {}", ext)) }
                else if f.sql_body { mentioned(ext, &f.body) } else { None };
            if let Some(what) = what {
                let line = format!("{} depends on {}", self.routine_label(oid), what);
                out.push((oid, Dependent { line, drop: String::new(), routine: Some(oid), rank: 4 }));
            }
        }
        for (&oid, t) in &self.objects.types {
            let shown = self.type_label(oid).unwrap_or_else(|| quote(&t.name));
            match &t.kind {
                named::Data::Domain(d) if provides(ext, d.ty) => {
                    let drop = format!("DROP DOMAIN IF EXISTS {} CASCADE", qualified(t.schema, &t.name));
                    out.push((oid, found_in(format!("type {} depends on type {}", shown, ext), drop, 5)));
                }
                named::Data::Composite(fields) => for (field, ty) in fields.iter() {
                    if provides(ext, *ty) {
                        let line = format!("column {} of composite type {} depends on type {}", field, shown, ext);
                        let drop = format!("ALTER TYPE {} DROP ATTRIBUTE IF EXISTS {} CASCADE",
                            qualified(t.schema, &t.name), quote(field));
                        out.push((oid, found_in(line, drop, 5)));
                    }
                }
                _ => {}
            }
        }
        // A view that reads a column that goes, goes with it.
        for t in self.tables.values().filter(|t| t.oid >= 16384 && t.view.is_none()) {
            for c in t.columns.iter().filter(|c| provides(ext, c.ty)) {
                let root = format!("column {} of table {}", c.name, self.reg_name(2205, t.oid));
                for (oid, label, on) in self.view_dependents(t.oid, root, Some(&c.name)) {
                    if out.iter().any(|d| d.0 == oid) { continue; }
                    let Some(v) = self.tables.values().find(|v| v.oid == oid) else { continue; };
                    let Some(view) = &v.view else { continue; };
                    let kind = if view.materialized { "MATERIALIZED VIEW" } else { "VIEW" };
                    let drop = format!("DROP {} IF EXISTS {} CASCADE", kind, qualified(v.schema, &v.name));
                    out.push((oid, found_in(format!("{} depends on {}", label, on), drop, 0)));
                }
            }
        }
        // Policies and trigger conditions, which hold their text.
        for (&oid, p) in &self.sec().policies {
            let Some(what) = p.clauses().into_iter().find_map(|c| mentioned(ext, &c.src)) else { continue; };
            let Some(t) = self.tables.values().find(|t| t.oid == p.table) else { continue; };
            let line = format!("policy {} on table {} depends on {}", p.name, self.reg_name(2205, t.oid), what);
            let drop = format!("DROP POLICY IF EXISTS {} ON {}", quote(&p.name), qualified(t.schema, &t.name));
            out.push((oid, found_in(line, drop, 1)));
        }
        for (&oid, (g, _)) in &self.objects.triggers {
            let Some(what) = mentioned(ext, &g.condition) else { continue; };
            let Some(t) = self.tables.values().find(|t| t.oid == g.table_oid) else { continue; };
            let line = format!("trigger {} on table {} depends on {}", g.name, self.reg_name(2205, t.oid), what);
            let drop = format!("DROP TRIGGER IF EXISTS {} ON {}", quote(&g.name), qualified(t.schema, &t.name));
            out.push((oid, found_in(line, drop, 1)));
        }
        out.sort_by_key(|d| d.0);
        out.into_iter().map(|d| d.1).collect()
    }
}

/// The OIDs of all functions that extensions bring, installed or not.
fn routine_oids() -> impl Iterator<Item = u32> {
    (crate::tablefunc::FIRST_OID..).take(crate::tablefunc::routines().len())
        .chain(numbered().map(|f| f.0))
        .chain(system::type_io::OIDS)
}

impl Engine {
    /// pg_available_extensions and pg_available_extension_versions.
    pub(super) fn available_extension_rows(&self, rows: &mut system::Rows) {
        use Value::{Bool as B, Null as N};
        let versions = rows.table.name == "pg_available_extension_versions";
        let plpgsql = ("plpgsql", "1.0", true, "PL/pgSQL procedural language");
        for (name, version, trusted, comment) in statistics::statements::available().into_iter().chain([plpgsql]) {
            let installed = name == "plpgsql" || self.extension_installed(name);
            let text = |s: &str| Value::Text(s.to_string());
            if versions {
                rows.push(&[("name", text(name)), ("version", text(version)), ("installed", B(installed)),
                    ("superuser", B(true)), ("trusted", B(trusted)), ("relocatable", B(name != "plpgsql")),
                    ("schema", N), ("requires", N), ("comment", text(comment))]);
            } else {
                rows.push(&[("name", text(name)), ("default_version", text(version)),
                    ("installed_version", if installed { text(version) } else { N }), ("comment", text(comment))]);
            }
        }
    }

    /// pg_proc rows of installed extensions' functions, all in `public`.
    pub(super) fn extension_routine_rows(&self, rows: &mut system::Rows) -> Result<(), SqlError> {
        self.tablefunc_routine_rows(rows);
        for (oid, f) in numbered() {
            if !self.extension_installed(f.ext) { continue; }
            let text = |s: &str| Value::Text(s.to_string());
            let id = |n: u32| Value::Int8(i64::from(n));
            let args: Vec<_> = f.args.iter().map(|t| t.oid().to_string()).collect();
            rows.push(&[("oid", id(oid)), ("proname", text(f.name)), ("pronamespace", id(self.extension_schema(f.ext))), ("proowner", id(10)),
                ("prolang", id(13)), ("prokind", text("f")), ("prorettype", id(f.ret.oid())),
                ("proargtypes", system::vector(Type::Int8, &args.join(" "))),
                ("pronargs", Value::Int4(i32::try_from(f.args.len()).unwrap_or(0))), ("pronargdefaults", Value::Int4(0)),
                ("provariadic", id(0)), ("prosrc", text(f.name)), ("proisstrict", Value::Bool(true)),
                ("proretset", Value::Bool(false)), ("provolatile", text(f.volatility)), ("prosecdef", Value::Bool(false)),
                ("proparallel", text("s")), ("procost", Value::Int4(1)), ("prorows", Value::Int4(0)),
                ("prosupport", id(0))]);
        }
        for f in system::type_io::extension_functions() {
            if !self.extension_installed(f.ext) { continue; }
            // citext shares its functions with text.
            let shared = f.ext == CITEXT;
            let volatility = if shared && (f.name.ends_with("recv") || f.name.ends_with("send")) { "s" } else { "i" };
            let source = if shared { f.name.replacen("citext", "text", 1) } else { f.name.to_string() };
            rows.push(&[("oid", system::id(f.oid)), ("proname", system::text(f.name)),
                ("pronamespace", system::id(self.extension_schema(f.ext))), ("proowner", system::id(10)),
                ("prolang", system::id(if shared { 12 } else { 13 })), ("prokind", system::text("f")), ("prorettype", system::id(f.result)),
                ("proargtypes", system::vector(Type::Int8, &f.arg.to_string())), ("pronargs", Value::Int4(1)),
                ("pronargdefaults", Value::Int4(0)), ("provariadic", system::id(0)), ("prosrc", Value::Text(source)),
                ("proisstrict", Value::Bool(true)), ("proretset", Value::Bool(false)), ("provolatile", system::text(volatility)),
                ("prosecdef", Value::Bool(false)), ("proparallel", system::text("s")), ("procost", Value::Int4(1)),
                ("prorows", Value::Int4(0)), ("prosupport", system::id(0))]);
        }
        Ok(())
    }

    /// `pg_get_function_result` and `..._arguments` of an extension function.
    pub(super) fn extension_definition(&self, oid: u32, kind: &str) -> Option<String> {
        if crate::tablefunc::OIDS.contains(&oid) { return self.tablefunc_definition(oid, kind); }
        if let Some(f) = system::type_io::extension_functions().into_iter().find(|f| f.oid == oid) {
            if !self.extension_installed(f.ext) { return None; }
            let (result, arg) = (self.reg_name(2206, f.result), self.reg_name(2206, f.arg));
            return match kind {
                "pg_get_function_result" => Some(result),
                "pg_get_function_arguments" | "pg_get_function_identity_arguments" => Some(arg),
                "pg_get_functiondef" => Some(self.extension_source(f.ext, f.name, &result, &arg, f.name, "i", true)),
                _ => None,
            };
        }
        let (_, f) = numbered().find(|f| f.0 == oid)?;
        if !self.extension_installed(f.ext) { return None; }
        // uuid-ossp's two-argument functions declare their names.
        let args = if f.ext == UUID && f.args.len() == 2 { "namespace uuid, name text".to_string() }
            else { f.args.iter().map(|t| t.name()).collect::<Vec<_>>().join(", ") };
        match kind {
            "pg_get_function_result" => Some(f.ret.name().to_string()),
            "pg_get_function_arguments" | "pg_get_function_identity_arguments" => Some(args),
            "pg_get_functiondef" => Some(self.extension_source(f.ext, f.name, f.ret.name(), &args, f.name, f.volatility, true)),
            _ => None,
        }
    }
}

impl Engine {
    /// pg_type rows of installed extensions' types, which live in `public`.
    pub(super) fn extension_type_rows(&self, rows: &mut system::Rows) {
        use Value::{Bool as B, Null as N};
        const LTREE: &str = crate::ltree_ext::NAME;
        for (ext, base, type_name, category, collation) in [
            (CITEXT, Type::Citext, "citext", "S", 100),
            (HSTORE, Type::Hstore, "hstore", "U", 0),
            (LTREE, Type::Ltree, "ltree", "U", 0),
            (LTREE, Type::Lquery, "lquery", "U", 0),
            (LTREE, Type::Ltxtquery, "ltxtquery", "U", 0)] {
        if !self.extension_installed(ext) { continue; }
        let (ty, array) = (base.oid(), base.array().oid());
        let plural = format!("_{}", type_name);
        let text = |s: &str| Value::Text(s.to_string());
        let id = |n: u32| Value::Int8(i64::from(n));
        for (oid, name, category, element, array, len) in [
            (ty, type_name, category, 0, array, -1),
            (array, plural.as_str(), "A", ty, 0, -1)] {
            rows.push(&[("oid", id(oid)), ("typname", text(name)), ("typnamespace", id(self.extension_schema(ext))), ("typowner", id(10)),
                ("typlen", Value::Int4(len)), ("typbyval", B(false)), ("typtype", text("b")),
                ("typcategory", text(category)), ("typisdefined", B(true)), ("typdelim", text(",")),
                ("typrelid", id(0)), ("typelem", id(element)), ("typarray", id(array)), ("typalign", text("i")),
                ("typstorage", text("x")), ("typcollation", id(collation)),
                ("typbasetype", id(0)), ("typtypmod", Value::Int4(-1)),
                ("typndims", Value::Int4(0)), ("typdefault", N)]);
        }
        }
    }
}

impl crate::Engine {
    /// Name and argument types of an installed extension's function, by OID.
    pub(crate) fn extension_routine(&self, oid: u32) -> Option<(&'static str, &'static str, Vec<u32>)> {
        let at = |first: u32| oid.checked_sub(first).and_then(|n| usize::try_from(n).ok());
        let oids = |args: &[Type]| args.iter().map(|t| t.oid()).collect();
        if let Some(f) = at(crate::tablefunc::FIRST_OID).and_then(|n| crate::tablefunc::routines().into_iter().nth(n)) {
            return self.extension_installed(crate::tablefunc::NAME).then(|| (crate::tablefunc::NAME, f.name, oids(f.args)));
        }
        if let Some(f) = system::type_io::extension_functions().into_iter().find(|f| f.oid == oid) {
            return self.extension_installed(f.ext).then(|| (f.ext, f.name, vec![f.arg]));
        }
        let (_, f) = numbered().find(|f| f.0 == oid)?;
        self.extension_installed(f.ext).then(|| (f.ext, f.name, oids(f.args)))
    }

    /// The extension function that `regprocedure` reads in `name(types)`.
    pub(crate) fn extension_procedure(&self, space: Option<&str>, name: &str, wanted: &[u32]) -> Option<u32> {
        routine_oids().find(|&oid| self.extension_routine(oid).is_some_and(|(ext, own, args)|
                own == name && args == wanted && self.extension_reached(ext, space)))
    }

    /// The extension functions that `regproc` finds under this name.
    pub(crate) fn extension_named(&self, space: Option<&str>, name: &str) -> Vec<u32> {
        routine_oids().filter(|&oid| self.extension_routine(oid).is_some_and(|(ext, own, _)|
            own == name && self.extension_reached(ext, space))).collect()
    }

    /// The installed extension function a call with these argument types
    /// takes, as (arguments, result), for view text.
    pub(crate) fn extension_signature(&self, name: &str, given: &[u32]) -> Option<(&'static str, Vec<u32>, u32)> {
        let table = crate::tablefunc::routines().into_iter().map(|f| (crate::tablefunc::NAME, f.name, f.args, match f.gives {
            crate::tablefunc::Gives::Numbers => Type::Float8.oid(),
            _ => 2249,
        }));
        let others = all_routines().map(|f| (f.ext, f.name, f.args, f.ret.oid()));
        table.chain(others)
            .filter(|f| f.1 == name && f.2.len() == given.len() && self.extension_installed(f.0))
            .map(|f| {
                let exact = f.2.iter().zip(given).filter(|(a, g)| a.oid() == **g).count();
                (exact, f.0, f.2.iter().map(|t| t.oid()).collect::<Vec<u32>>(), f.3)
            })
            .max_by_key(|f| f.0)
            .map(|f| (f.1, f.2, f.3))
    }
}
