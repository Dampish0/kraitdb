//! Decode the body of a literal after removing delimiters. E strings can produce
//! arbitrary bytes, so validate UTF-8 only after combining adjacent byte escapes.
use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Mode { Unicode, Escape, Unistr }

pub fn unicode(s: &str, escape: char) -> Result<String> {
    if escape.is_ascii_hexdigit() || escape.is_ascii_whitespace() || matches!(escape, '+' | '\'' | '"' | '\u{b}') || !escape.is_ascii() {
        return Err(SqlError::new("42601", format!("invalid Unicode escape character at or near \"'{}'\"", escape)));
    }
    decode(s, escape, Mode::Unicode)
}

pub fn unistr(s: &str) -> Result<String> { decode(s, '\\', Mode::Unistr) }
pub fn escape_string(s: &str) -> Result<String> { decode(s, '\\', Mode::Escape) }

fn append(out: &mut Vec<u8>, c: char) {
    let mut buf = [0u8; 4];
    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
}

fn syntax(mode: Mode, msg: &str, token: &str) -> SqlError {
    if mode == Mode::Escape {
        SqlError::new("42601", format!("{} at or near \"{}\"", msg, token))
    } else { error("42601", msg) }
}

fn decode(s: &str, esc: char, mode: Mode) -> Result<String> {
    let mut it = s.chars().peekable();
    let mut out = Vec::new();
    let mut high = None;
    let pair = |token: &str| syntax(mode, "invalid Unicode surrogate pair", token);
    let invalid = || error(if mode == Mode::Escape { "22025" } else { "42601" }, "invalid Unicode escape");
    while let Some(c) = it.next() {
        if c != esc {
            if high.is_some() { return Err(pair(&c.to_string())); }
            if mode != Mode::Unistr && c == '\'' && it.peek() == Some(&'\'') { it.next(); }
            append(&mut out, c);
            continue;
        }
        let ch = it.next().ok_or_else(invalid)?;
        if ch == esc {
            if high.is_some() { return Err(pair(&ch.to_string())); }
            append(&mut out, ch);
            continue;
        }
        if mode == Mode::Escape && !matches!(ch, 'u' | 'U') {
            if high.is_some() { return Err(pair("\\")); }
            if matches!(ch, '0'..='7' | 'x') {
                let hex = ch == 'x';
                let radix = if hex { 16 } else { 8 };
                let mut value = ch.to_digit(radix).unwrap_or(0);
                let mut seen = !hex;
                for _ in 0..2 {
                    if let Some(d) = it.peek().and_then(|v| v.to_digit(radix)) {
                        it.next();
                        seen = true;
                        value = value * radix + d;
                    } else { break; }
                }
                out.push(if seen { value as u8 } else { b'x' });
            } else {
                append(&mut out, match ch {
                    'b' => '\u{8}', 'f' => '\u{c}', 'n' => '\n', 'r' => '\r', 't' => '\t', _ => ch,
                });
            }
            continue;
        }
        let mut token = format!("{}{}", esc, ch);
        let (mut value, more) = match ch {
            'u' if mode != Mode::Unicode => (0, 4),
            'U' if mode != Mode::Unicode => (0, 8),
            '+' => (0, 6),
            _ => (ch.to_digit(16).ok_or_else(invalid)?, 3),
        };
        for _ in 0..more {
            let digit = it.next().ok_or_else(invalid)?;
            token.push(digit);
            value = (value << 4) | digit.to_digit(16).ok_or_else(invalid)?;
        }
        if let Some(hi) = high.take() {
            if !(0xdc00..=0xdfff).contains(&value) { return Err(pair(&token)); }
            value = 0x10000 + ((hi - 0xd800) << 10) + (value - 0xdc00);
        } else if (0xd800..=0xdbff).contains(&value) {
            high = Some(value);
            continue;
        } else if (0xdc00..=0xdfff).contains(&value) { return Err(pair(&token)); }
        let scalar = char::from_u32(value).filter(|c| *c != '\0').ok_or_else(|| {
            if mode == Mode::Unistr {
                SqlError::new("22023", format!("invalid Unicode code point: {:04X}", value))
            } else { syntax(mode, "invalid Unicode escape value", &token) }
        })?;
        append(&mut out, scalar);
    }
    if high.is_some() { return Err(pair("'")); }
    bytea::convert_from(&out, "UTF8")
}
