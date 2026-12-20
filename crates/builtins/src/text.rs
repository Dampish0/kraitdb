//! C-locale identifier handling and scalar string functions.
use super::*;
use std::collections::BTreeMap;

pub fn chr(n: i32) -> Result<char> {
    if n < 0 { return Err(error("22023", "character number must be positive")); }
    if n == 0 { return Err(error("54000", "null character not permitted")); }
    if n > 0x10ffff {
        return Err(SqlError::new("54000", format!("requested character too large for encoding: {}", n)));
    }
    char::from_u32(n as u32).ok_or_else(||
        SqlError::new("54000", format!("requested character not valid for encoding: {}", n)))
}

pub fn ascii(s: &str) -> i32 { s.chars().next().map_or(0, |c| c as i32) }
pub fn octet_length(s: &str) -> i32 { s.len() as i32 }

fn unpad(s: &str, bpchar: bool) -> &str {
    if bpchar { s.trim_end_matches(' ') } else { s }
}

pub fn char_length(s: &str, bpchar: bool) -> i32 { unpad(s, bpchar).chars().count() as i32 }
pub fn bit_length(s: &str, bpchar: bool) -> Result<i32> {
    bytea::bit_length(unpad(s, bpchar).as_bytes())
}

pub fn radix(x: i64, int4: bool, base: u8) -> Result<String> {
    let n = if int4 { x as u32 as u64 } else { x as u64 };
    match base {
        2 => Ok(format!("{:b}", n)),
        8 => Ok(format!("{:o}", n)),
        16 => Ok(format!("{:x}", n)),
        _ => Err(error("22023", "unsupported base")),
    }
}

pub fn starts_with(s: &str, prefix: &str) -> bool { s.starts_with(prefix) }

pub fn translate(s: &str, from: &str, to: &str) -> Result<String> {
    let mut map = BTreeMap::new();
    let mut values = to.chars();
    for c in from.chars() {
        let v = values.next();
        if !map.contains_key(&c) { map.insert(c, v); }
    }
    let mut out = String::new();
    for c in s.chars() {
        if let Some(ch) = map.get(&c).copied().unwrap_or(Some(c)) {
            check(out.len().saturating_add(ch.len_utf8()))?;
            out.push(ch);
        }
    }
    Ok(out)
}

pub fn overlay(s: &str, new: &str, start: i32, len: Option<i32>) -> Result<String> {
    let (a,z) = overlay_bounds(start, len.unwrap_or_else(|| char_length(new, false)))?;
    let mut out: String = s.chars().take(a).collect();
    check(out.len().saturating_add(new.len()))?;
    out.push_str(new);
    for c in s.chars().skip(z) {
        check(out.len().saturating_add(c.len_utf8()))?;
        out.push(c);
    }
    Ok(out)
}

/// A NULL delimiter splits into characters. Empty input yields no rows.
pub struct Fields<'a> {
    rest: Option<&'a str>,
    sep: Option<&'a str>,
    null: Option<&'a str>,
}

pub fn string_to_table<'a>(s: &'a str, sep: Option<&'a str>, null: Option<&'a str>) -> Fields<'a> {
    Fields { rest: if s.is_empty() { None } else { Some(s) }, sep, null }
}

impl<'a> Iterator for Fields<'a> {
    type Item = Option<&'a str>;
    fn next(&mut self) -> Option<Self::Item> {
        let s = self.rest.take()?;
        let field = match self.sep {
            None => {
                let n = s.chars().next()?.len_utf8();
                self.rest = s.get(n..);
                s.get(..n)?
            }
            Some("") => s,
            Some(d) => match s.split_once(d) {
                Some((head, rest)) => { self.rest = Some(rest); head }
                None => s,
            },
        };
        Some(if self.null == Some(field) { None } else { Some(field) })
    }
}

// pg_get_keywords() WHERE catcode <> 'U'. quote_ident also quotes column and type keywords.
const KEYWORDS: &str = "
all analyse analyze and any array as asc asymmetric authorization between bigint binary bit
boolean both case cast char character check coalesce collate collation column concurrently
constraint create cross current_catalog current_date current_role current_schema
current_time current_timestamp current_user dec decimal default deferrable desc distinct do
else end except exists extract false fetch float for foreign freeze from full grant greatest
group grouping having ilike in initially inner inout int integer intersect interval into is
isnull join json json_array json_arrayagg json_exists json_object json_objectagg json_query
json_scalar json_serialize json_table json_value lateral leading least left like limit
localtime localtimestamp merge_action national natural nchar none normalize not notnull null
nullif numeric offset on only or order out outer overlaps overlay placing position precision
primary real references returning right row select session_user setof similar smallint some
substring symmetric system_user table tablesample then time timestamp to trailing treat trim
true union unique user using values varchar variadic verbose when where window with
xmlattributes xmlconcat xmlelement xmlexists xmlforest xmlnamespaces xmlparse xmlpi xmlroot
xmlserialize xmltable
";

pub fn quote_ident(s: &str) -> String {
    let safe = s.starts_with('_') || s.chars().next().map_or(false, |c| c.is_ascii_lowercase());
    if safe && s.bytes().all(|c| c == b'_' || c.is_ascii_lowercase() || c.is_ascii_digit())
        && !KEYWORDS.split_whitespace().any(|k| k == s) {
        return s.to_string();
    }
    format!("\"{}\"", s.replace("\"", "\"\""))
}

pub fn quote_literal(s: &str) -> String {
    let prefix = if s.contains('\\') { "E" } else { "" };
    format!("{}'{}'", prefix, s.replace("'", "''").replace("\\", "\\\\"))
}

pub fn quote_nullable(s: Option<&str>) -> String {
    s.map_or_else(|| String::from("NULL"), quote_literal)
}

fn ident_start(c: char) -> bool { !c.is_ascii() || c == '_' || c.is_ascii_alphabetic() }

pub fn parse_ident(s: &str, strict: bool) -> Result<Vec<String>> {
    let bad = || SqlError::new("22023", format!("string is not a valid identifier: \"{}\"", s));
    let mut parts = Vec::new();
    let mut chars = s.chars().peekable();
    loop {
        while chars.peek().map_or(false, |c| c.is_ascii_whitespace()) { chars.next(); }
        let mut part = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            loop {
                let c = chars.next().ok_or_else(bad)?;
                if c == '"' {
                    if chars.peek() != Some(&'"') { break; }
                    chars.next();
                }
                part.push(c);
            }
        } else if chars.peek().map_or(false, |c| ident_start(*c)) {
            while let Some(&c) = chars.peek() {
                if c != '$' && !c.is_ascii_digit() && !ident_start(c) { break; }
                chars.next();
                part.push(c.to_ascii_lowercase());
            }
        }
        if part.is_empty() { return Err(bad()); }
        parts.push(part);
        while chars.peek().map_or(false, |c| c.is_ascii_whitespace()) { chars.next(); }
        match chars.next() {
            Some('.') => continue,
            Some(_) if strict => return Err(bad()),
            _ => return Ok(parts),
        }
    }
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

fn number_error() -> SqlError { error("22003", "number is out of range") }

fn digits(chars: &mut Chars<'_>) -> Result<Option<i32>> {
    let mut n = 0i32;
    let mut seen = false;
    while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
        chars.next();
        seen = true;
        n = n.checked_mul(10).and_then(|v| v.checked_add(d as i32)).ok_or_else(number_error)?;
    }
    Ok(if seen { Some(n) } else { None })
}

fn position(i: i32) -> Result<usize> {
    if i == 0 { return Err(error("22023", "format specifies argument 0, but arguments are numbered from 1")); }
    Ok((i - 1) as usize)
}

fn argument<'a>(args: &[Option<&'a str>], next: &mut usize, pos: Option<usize>) -> Result<Option<&'a str>> {
    let i = pos.unwrap_or(*next);
    let value = args.get(i).ok_or_else(|| error("22023", "too few arguments for format()"))?;
    *next = i + 1;
    Ok(*value)
}

/// The binder supplies the text output of each argument. Width arguments consume a slot
/// before the value and positional references move the cursor for the next conversion.
pub fn format(fmt: &str, args: &[Option<&str>]) -> Result<String> {
    let mut chars = fmt.chars().peekable();
    let mut out = String::new();
    let mut next = 0usize;
    let unterminated = || error("22023", "unterminated format() type specifier");
    while let Some(c) = chars.next() {
        if c != '%' || chars.peek() == Some(&'%') {
            if c == '%' { chars.next(); }
            check(out.len().saturating_add(c.len_utf8()))?;
            out.push(c);
            continue;
        }
        let mut width = digits(&mut chars)?;
        let mut pos = None;
        if let Some(n) = width {
            if chars.peek() == Some(&'$') {
                chars.next();
                pos = Some(position(n)?);
                width = None;
            }
        }
        let mut left = false;
        let mut star = false;
        let mut width_pos = None;
        if width.is_none() {
            while chars.peek() == Some(&'-') { chars.next(); left = true; }
            if chars.peek() == Some(&'*') {
                chars.next();
                star = true;
                if let Some(n) = digits(&mut chars)? {
                    if chars.next() != Some('$') { return Err(error("22023", "width argument position must be ended by \"$\"")); }
                    width_pos = Some(position(n)?);
                }
            } else { width = digits(&mut chars)?; }
        }
        let spec = chars.next().ok_or_else(unterminated)?;
        if !matches!(spec, 's' | 'I' | 'L') {
            return Err(SqlError::new("22023", format!("unrecognized format() type specifier \"{}\"", spec)));
        }
        let n = if star {
            match argument(args, &mut next, width_pos)? {
                None => 0,
                Some(v) => numbers::integer(v, 32)? as i32,
            }
        } else { width.unwrap_or(0) };
        let v = argument(args, &mut next, pos)?;
        let text = match spec {
            'I' => quote_ident(v.ok_or_else(|| error("22004", "null values cannot be formatted as an SQL identifier"))?),
            'L' => quote_nullable(v),
            _ => v.unwrap_or("").to_string(),
        };
        let padding = (n.checked_abs().ok_or_else(number_error)? as usize).saturating_sub(text.chars().count());
        check(out.len().saturating_add(text.len()).saturating_add(padding))?;
        let spaces = " ".repeat(padding);
        if left || n < 0 { out.push_str(&text); out.push_str(&spaces); }
        else { out.push_str(&spaces); out.push_str(&text); }
    }
    Ok(out)
}
