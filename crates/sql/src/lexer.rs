//! Splits SQL text into tokens, following PostgreSQL's lexer (`scan.l`).
//!
//! The lexer works on bytes. Every byte from 0x80 up counts as an identifier character, as in
//! PostgreSQL, so UTF-8 identifiers work and every token boundary falls on a character boundary.

use types::{codes, SqlError};

/// PostgreSQL's `NAMEDATALEN - 1`: longer identifiers are cut to this many bytes.
pub const MAX_IDENTIFIER_LENGTH: usize = 63;

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    /// An identifier or keyword. Unquoted words are folded to lower case.
    Word { text: String, quoted: bool },
    String(String),
    /// `B'...'` or `X'...'`: the lower-case letter and then the body.
    BitString(String),
    /// A numeric literal as written, without `_` separators.
    Number(String),
    /// An operator, such as `+`, `<=` or `||`. `!=` is reported as `<>`.
    Op(String),
    /// A positional parameter such as `$1`.
    Param(String),
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Semicolon,
    Dot,
    Colon,
    DoubleColon,
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    /// Byte offsets into the source.
    pub start: usize,
    pub end: usize,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_ident_char(b: u8) -> bool {
    is_ident_start(b) || b.is_ascii_digit() || b == b'$'
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn is_op_char(b: u8) -> bool {
    matches!(b, b'+' | b'-' | b'*' | b'/' | b'<' | b'>' | b'=' | b'~' | b'!' | b'@' | b'#' | b'%' | b'^' | b'&' | b'|' | b'`' | b'?')
}

fn syntax(message: String, position: usize) -> SqlError {
    SqlError::at(codes::SYNTAX_ERROR, message, position)
}

/// Starts the name that stands for a user function in a stored definition.
pub const PIN: &str = "#user:";

/// Starts the word that stands for a user type in a stored definition.
pub const TYPE_PIN: &str = "#type:";

/// Refuses the names that only a stored definition may hold. They name an
/// object by its OID, past the schema's privileges, so nobody may write one.
pub fn check_reserved(tokens: &[Token]) -> Result<(), SqlError> {
    match tokens.iter().find_map(|t| match &t.kind {
        TokenKind::Word { text, quoted: true } if text.starts_with(PIN) || text.starts_with(TYPE_PIN) => Some((text, t.start)),
        _ => None,
    }) {
        Some((text, at)) => Err(SqlError::at("42939", format!("name \"{}\" is reserved", text), at)),
        None => Ok(()),
    }
}

/// Cuts an identifier to `MAX_IDENTIFIER_LENGTH` bytes without splitting a character.
/// The name that pins a user function lists its argument types and stays whole.
fn truncate_identifier(mut s: String) -> String {
    let pin = s.strip_prefix(PIN).map_or(false, |p| p.bytes().all(|c| c.is_ascii_digit() || matches!(c, b':' | b',' | b'_')));
    if s.len() > MAX_IDENTIFIER_LENGTH && !pin {
        let mut cut = MAX_IDENTIFIER_LENGTH;
        while cut > 0 && !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    s
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    /// Whether a backslash escapes in a plain literal.
    escapes: bool,
}

impl<'a> Lexer<'a> {
    fn peek(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos.saturating_add(offset)).copied()
    }

    fn text(&self, start: usize, end: usize) -> &'a str {
        self.src.get(start..end).unwrap_or("")
    }

    /// The rest of the input from `start`: what PostgreSQL shows "at or near" for a token that
    /// runs to the end of the input, such as an unterminated string.
    fn rest(&self, start: usize) -> &'a str {
        self.src.get(start..).unwrap_or("")
    }

    /// The text of a token that starts at `start`, for "at or near" messages.
    fn near(&self, start: usize) -> String {
        let mut end = start;
        while let Some(b) = self.bytes.get(end) {
            if is_space(*b) || (end > start && matches!(*b, b',' | b';' | b'(' | b')')) {
                break;
            }
            end += 1;
        }
        String::from(self.text(start, end))
    }

    /// Skips whitespace and comments. Returns whether it saw a newline, which matters for
    /// joining string literals.
    fn skip_space(&mut self) -> Result<bool, SqlError> {
        let mut newline = false;
        loop {
            match (self.peek(0), self.peek(1)) {
                (Some(b), _) if is_space(b) => {
                    if b == b'\n' || b == b'\r' {
                        newline = true;
                    }
                    self.pos += 1;
                }
                (Some(b'-'), Some(b'-')) => {
                    while let Some(b) = self.peek(0) {
                        if b == b'\n' || b == b'\r' {
                            break;
                        }
                        self.pos += 1;
                    }
                }
                (Some(b'/'), Some(b'*')) => {
                    let start = self.pos;
                    self.pos += 2;
                    let mut depth: usize = 1;
                    while depth > 0 {
                        match (self.peek(0), self.peek(1)) {
                            (Some(b'*'), Some(b'/')) => {
                                depth -= 1;
                                self.pos += 2;
                            }
                            (Some(b'/'), Some(b'*')) => {
                                depth += 1;
                                self.pos += 2;
                            }
                            (Some(_), _) => self.pos += 1,
                            (None, _) => return Err(syntax(format!("unterminated /* comment at or near \"{}\"", self.rest(start)), start)),
                        }
                    }
                }
                _ => return Ok(newline),
            }
        }
    }

    /// Reads a quoted string body after its opening quote. With `escapes`, backslash escapes are
    /// processed as in an `E'...'` string.
    fn quoted_body(&mut self, start: usize, escapes: bool) -> Result<Vec<u8>, SqlError> {
        let mut out: Vec<u8> = Vec::new();
        loop {
            let b = match self.peek(0) {
                Some(b) => b,
                None => {
                    return Err(syntax(format!("unterminated quoted string at or near \"{}\"", self.rest(start)), start))
                }
            };
            if b == b'\'' {
                if self.peek(1) == Some(b'\'') {
                    out.push(b'\'');
                    self.pos += 2;
                    continue;
                }
                self.pos += 1;
                return Ok(out);
            }
            if escapes && b == b'\\' {
                self.escape(&mut out, start)?;
                continue;
            }
            out.push(b);
            self.pos += 1;
        }
    }

    fn hex_digits(&mut self, max: usize) -> Option<u32> {
        let mut value: u32 = 0;
        let mut count = 0;
        while count < max {
            let digit = match self.peek(0) {
                Some(b) if b.is_ascii_hexdigit() => (b as char).to_digit(16),
                _ => None,
            };
            match digit {
                Some(d) => {
                    value = value.wrapping_mul(16).wrapping_add(d);
                    self.pos += 1;
                    count += 1;
                }
                None => break,
            }
        }
        if count == 0 { None } else { Some(value) }
    }

    fn escape(&mut self, out: &mut Vec<u8>, start: usize) -> Result<(), SqlError> {
        self.pos += 1;
        let b = match self.peek(0) {
            Some(b) => b,
            None => {
                return Err(syntax(format!("unterminated quoted string at or near \"{}\"", self.rest(start)), start))
            }
        };
        self.pos += 1;
        match b {
            b'b' => out.push(0x08),
            b'f' => out.push(0x0c),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'x' => match self.hex_digits(2) {
                Some(v) => out.push(v as u8),
                None => out.push(b'x'),
            },
            b'u' | b'U' => {
                let width = if b == b'u' { 4 } else { 8 };
                let at = self.pos;
                let code = self.hex_digits(width);
                let ch = match code {
                    Some(c) if self.pos - at == width => char::from_u32(c),
                    _ => None,
                };
                match ch {
                    Some(c) if c != '\0' => {
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                    }
                    _ => {
                        return Err(SqlError::at(
                            codes::SYNTAX_ERROR,
                            String::from("invalid Unicode escape value"),
                            at,
                        ))
                    }
                }
            }
            b'0'..=b'7' => {
                let mut value: u32 = (b - b'0') as u32;
                let mut count = 1;
                while count < 3 {
                    match self.peek(0) {
                        Some(d @ b'0'..=b'7') => {
                            value = value * 8 + (d - b'0') as u32;
                            self.pos += 1;
                            count += 1;
                        }
                        _ => break,
                    }
                }
                out.push((value & 0xff) as u8);
            }
            other => out.push(other),
        }
        Ok(())
    }

    /// A string literal starting at the opening quote, joined with any following literals that
    /// are separated from it by whitespace containing a newline, as the SQL standard says.
    fn string(&mut self, start: usize, escapes: bool) -> Result<TokenKind, SqlError> {
        self.pos += 1;
        let mut bytes = self.quoted_body(start, escapes)?;
        loop {
            let save = self.pos;
            let newline = self.skip_space()?;
            if newline && self.peek(0) == Some(b'\'') {
                let next = self.pos;
                self.pos += 1;
                let more = self.quoted_body(next, escapes)?;
                bytes.extend_from_slice(&more);
            } else {
                self.pos = save;
                break;
            }
        }
        if bytes.contains(&0) {
            return Err(SqlError::new(
                codes::CHARACTER_NOT_IN_REPERTOIRE,
                String::from("invalid byte sequence for encoding \"UTF8\": 0x00"),
            ));
        }
        match String::from_utf8(bytes) {
            Ok(s) => Ok(TokenKind::String(s)),
            Err(_) => Err(SqlError::at(
                codes::CHARACTER_NOT_IN_REPERTOIRE,
                String::from("invalid byte sequence for encoding \"UTF8\""),
                start,
            )),
        }
    }

    /// A dollar-quoted string, `$tag$...$tag$`, starting at the first `$`. Returns `None` if the
    /// text at `start` isn't a dollar quote.
    fn dollar_string(&mut self, start: usize) -> Result<Option<TokenKind>, SqlError> {
        let mut end = start + 1;
        if let Some(b) = self.bytes.get(end) {
            if !is_ident_start(*b) && *b != b'$' {
                return Ok(None);
            }
        }
        while let Some(b) = self.bytes.get(end) {
            if *b == b'$' {
                break;
            }
            if !is_ident_start(*b) && !b.is_ascii_digit() {
                return Ok(None);
            }
            end += 1;
        }
        if self.bytes.get(end) != Some(&b'$') {
            return Ok(None);
        }
        let delimiter = self.text(start, end + 1);
        let body_start = end + 1;
        let rest = self.src.get(body_start..).unwrap_or("");
        match rest.find(delimiter) {
            Some(offset) => {
                let body = String::from(rest.get(..offset).unwrap_or(""));
                self.pos = body_start + offset + delimiter.len();
                Ok(Some(TokenKind::String(body)))
            }
            None => Err(syntax(format!("unterminated dollar-quoted string at or near \"{}\"", self.rest(start)), start)),
        }
    }

    fn digits(&mut self, out: &mut String) {
        while let Some(b) = self.peek(0) {
            if b.is_ascii_digit() {
                out.push(b as char);
                self.pos += 1;
            } else if b == b'_' && self.peek(1).map_or(false, |n| n.is_ascii_digit()) && !out.is_empty() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn number(&mut self, start: usize) -> Result<TokenKind, SqlError> {
        let mut text = String::new();
        let base = match (self.peek(0), self.peek(1)) {
            (Some(b'0'), Some(b'x' | b'X')) => 16,
            (Some(b'0'), Some(b'o' | b'O')) => 8,
            (Some(b'0'), Some(b'b' | b'B')) => 2,
            _ => 0,
        };
        if base != 0 {
            self.pos += 2;
            let mut value = 0i128;
            let mut any = false;
            while let Some(c) = self.peek(0) {
                if c == b'_' && self.peek(1).map_or(false, |b| (b as char).is_digit(base)) {
                    self.pos += 1;
                    continue;
                }
                let d = match (c as char).to_digit(base) { Some(d) => d, None => break };
                value = value.checked_mul(base as i128).and_then(|v| v.checked_add(d as i128))
                    .ok_or_else(|| SqlError::at("22003", "value overflows numeric format".to_string(), start))?;
                any = true;
                self.pos += 1;
            }
            if !any {
                let kind = match base { 16 => "hexadecimal", 8 => "octal", _ => "binary" };
                return Err(syntax(format!("invalid {} integer at or near \"{}\"", kind, self.text(start,self.pos)),start));
            }
            if !self.peek(0).map_or(false, is_ident_char) { return Ok(TokenKind::Number(value.to_string())); }
        }
        self.digits(&mut text);
        if self.peek(0) == Some(b'.') && self.peek(1) != Some(b'.') {
            text.push('.');
            self.pos += 1;
            self.digits(&mut text);
        }
        if matches!(self.peek(0), Some(b'e') | Some(b'E')) {
            let sign = matches!(self.peek(1), Some(b'+') | Some(b'-'));
            let digit_at = if sign { 2 } else { 1 };
            if self.peek(digit_at).map_or(false, |b| b.is_ascii_digit()) {
                text.push('e');
                if sign {
                    text.push(self.peek(1).unwrap_or(b'+') as char);
                }
                self.pos += digit_at;
                self.digits(&mut text);
            }
        }
        if self.peek(0).map_or(false, is_ident_char) {
            let mut end = self.pos;
            while self.bytes.get(end).map_or(false, |b| is_ident_char(*b)) {
                end += 1;
            }
            return Err(syntax(
                format!("trailing junk after numeric literal at or near \"{}\"", self.text(start, end)),
                start,
            ));
        }
        Ok(TokenKind::Number(text))
    }

    fn operator(&mut self, start: usize) -> TokenKind {
        let mut end = start;
        while let Some(b) = self.bytes.get(end) {
            if !is_op_char(*b) {
                break;
            }
            // A comment start ends the operator.
            if end > start {
                let pair = (self.bytes.get(end).copied(), self.bytes.get(end + 1).copied());
                if pair == (Some(b'-'), Some(b'-')) || pair == (Some(b'/'), Some(b'*')) {
                    break;
                }
            }
            end += 1;
        }
        let mut op = String::from(self.text(start, end));
        // Like PostgreSQL: a multi-character operator ends in `+` or `-` only if it has one of
        // these characters, so `=-1` is `=` followed by `-1`.
        if op.len() > 1 && !op.chars().any(|c| matches!(c, '~' | '!' | '@' | '#' | '%' | '^' | '&' | '|' | '`' | '?')) {
            while op.len() > 1 && (op.ends_with('+') || op.ends_with('-')) {
                op.pop();
            }
        }
        self.pos = start + op.len();
        if op == "!=" {
            op = String::from("<>");
        }
        TokenKind::Op(op)
    }

    fn word(&mut self, start: usize) -> TokenKind {
        while self.peek(0).map_or(false, is_ident_char) {
            self.pos += 1;
        }
        let text = self.text(start, self.pos).to_ascii_lowercase();
        TokenKind::Word { text: truncate_identifier(text), quoted: false }
    }

    /// Decode after joining adjacent literals. A high surrogate must be
    /// followed by a low surrogate, even when using the six-digit form.
    fn unicode(&mut self, body:&str, start:usize) -> Result<String,SqlError> {
        let save = self.pos;
        self.skip_space()?;
        let mut escape = '\\';
        if self.text(self.pos,self.pos.saturating_add(7)).eq_ignore_ascii_case("uescape")
            && !self.peek(7).map_or(false,is_ident_char) {
            self.pos += 7;
            self.skip_space()?;
            let at = self.pos;
            if self.peek(0)!=Some(b'\'') { return Err(syntax("UESCAPE must be followed by a simple string literal".to_string(),at)); }
            if let TokenKind::String(s) = self.string(at,false)? {
                let mut chars = s.chars();
                escape = match chars.next() {
                    Some(c) if chars.next().is_none() && !c.is_ascii_hexdigit() && !c.is_whitespace()
                        && !matches!(c,'+'|'\''|'"') => c,
                    _ => return Err(syntax("invalid Unicode escape character".to_string(),at)),
                };
            }
        } else { self.pos = save; }
        let mut out = String::new();
        let mut chars = body.char_indices();
        let mut high = None;
        let pair = |at| syntax("invalid Unicode surrogate pair".to_string(),at);
        while let Some((i,ch)) = chars.next() {
            let at = start.saturating_add(i);
            let mut value = ch as u32;
            if ch == escape {
                let (_,first) = chars.next().ok_or_else(||syntax("invalid Unicode escape".to_string(),at))?;
                if first!=escape {
                    let bad = ||syntax("invalid Unicode escape".to_string(),at);
                    let digits = if first=='+' { value=0; 6 } else { value=first.to_digit(16).ok_or_else(bad)?; 3 };
                    for _ in 0..digits {
                        let digit = chars.next().and_then(|(_,c)| c.to_digit(16)).ok_or_else(bad)?;
                        value = (value << 4) | digit;
                    }
                }
            }
            if let Some(h) = high.take() {
                if !(0xdc00..=0xdfff).contains(&value) { return Err(pair(at)); }
                value = 0x10000 + ((h - 0xd800) << 10) + (value - 0xdc00);
            } else if (0xd800..=0xdbff).contains(&value) {
                high = Some(value);
                continue;
            } else if (0xdc00..=0xdfff).contains(&value) { return Err(pair(at)); }
            match char::from_u32(value) {
                Some(c) if c!='\0' => out.push(c),
                _ => return Err(syntax("invalid Unicode escape value".to_string(),at)),
            }
        }
        if high.is_some() { return Err(pair(start.saturating_add(body.len()))); }
        Ok(out)
    }

    fn quoted_identifier(&mut self, start: usize, unicode:bool) -> Result<TokenKind, SqlError> {
        self.pos += 1;
        let mut out = String::new();
        loop {
            match (self.peek(0), self.peek(1)) {
                (Some(b'"'), Some(b'"')) => {
                    out.push('"');
                    self.pos += 2;
                }
                (Some(b'"'), _) => {
                    self.pos += 1;
                    break;
                }
                (Some(_), _) => {
                    // Copy one whole character.
                    let rest = self.src.get(self.pos..).unwrap_or("");
                    match rest.chars().next() {
                        Some(c) => {
                            out.push(c);
                            self.pos += c.len_utf8();
                        }
                        None => self.pos += 1,
                    }
                }
                (None, _) => {
                    return Err(syntax(
                        format!("unterminated quoted identifier at or near \"{}\"", self.rest(start)),
                        start,
                    ))
                }
            }
        }
        if out.is_empty() {
            return Err(syntax(String::from("zero-length delimited identifier at or near \"\"\"\""), start));
        }
        if unicode { out = self.unicode(&out,start.saturating_add(3))?; }
        Ok(TokenKind::Word { text: truncate_identifier(out), quoted: true })
    }

    fn next(&mut self) -> Result<Token, SqlError> {
        self.skip_space()?;
        let start = self.pos;
        let b = match self.peek(0) {
            Some(b) => b,
            None => return Ok(Token { kind: TokenKind::Eof, start, end: start }),
        };
        let next = self.peek(1);
        let kind = match b {
            b'\'' => self.string(start, self.escapes)?,
            b'e' | b'E' if next == Some(b'\'') => {
                self.pos += 1;
                self.string(start, true)?
            }
            b'n' | b'N' if next == Some(b'\'') => {
                self.pos += 1;
                self.string(start, false)?
            }
            // A bit string keeps its radix letter, which `bit`'s input reads.
            b'b' | b'B' | b'x' | b'X' if next == Some(b'\'') => {
                self.pos += 1;
                match self.string(start, false)? {
                    TokenKind::String(s) => TokenKind::BitString(format!("{}{}", b.to_ascii_lowercase() as char, s)),
                    other => other,
                }
            }
            b'u' | b'U' if next == Some(b'&') && matches!(self.peek(2), Some(b'\'') | Some(b'"')) => {
                self.pos += 2;
                if self.peek(0)==Some(b'"') { self.quoted_identifier(start,true)? }
                else if self.escapes {
                    return Err(SqlError::at("0A000","unsafe use of string constant with Unicode escapes".to_string(),start).with_detail(
                        "String constants with Unicode escapes cannot be used when \"standard_conforming_strings\" is off.".to_string()));
                }
                else if let TokenKind::String(s) = self.string(start,false)? {
                    TokenKind::String(self.unicode(&s,start.saturating_add(3))?)
                } else { return Err(syntax("invalid Unicode escape".to_string(),start)); }
            }
            b'"' => self.quoted_identifier(start,false)?,
            b'$' => {
                if next.map_or(false, |d| d.is_ascii_digit()) {
                    self.pos += 1;
                    let mut digits = String::new();
                    self.digits(&mut digits);
                    TokenKind::Param(digits)
                } else {
                    match self.dollar_string(start)? {
                        Some(kind) => kind,
                        None => return Err(syntax(format!("syntax error at or near \"{}\"", self.near(start)), start)),
                    }
                }
            }
            b'0'..=b'9' => self.number(start)?,
            b'.' if next == Some(b'.') => {
                self.pos = self.pos.saturating_add(2);
                TokenKind::Op("..".to_string())
            }
            b'.' if next.map_or(false, |d| d.is_ascii_digit()) => self.number(start)?,
            b'(' => {
                self.pos += 1;
                TokenKind::LParen
            }
            b')' => {
                self.pos += 1;
                TokenKind::RParen
            }
            b'[' => {
                self.pos += 1;
                TokenKind::LBracket
            }
            b']' => {
                self.pos += 1;
                TokenKind::RBracket
            }
            b',' => {
                self.pos += 1;
                TokenKind::Comma
            }
            b';' => {
                self.pos += 1;
                TokenKind::Semicolon
            }
            b'.' => {
                self.pos += 1;
                TokenKind::Dot
            }
            b':' => {
                if next == Some(b':') {
                    self.pos += 2;
                    TokenKind::DoubleColon
                } else {
                    self.pos += 1;
                    TokenKind::Colon
                }
            }
            _ if is_op_char(b) => self.operator(start),
            _ if is_ident_start(b) => self.word(start),
            _ => {
                return Err(syntax(format!("syntax error at or near \"{}\"", self.near(start)), start));
            }
        };
        Ok(Token { kind, start, end: self.pos })
    }
}

/// Splits `src` into tokens. The last token is always `Eof`.
pub fn tokenize(src: &str) -> Result<Vec<Token>, SqlError> { tokens(src, false) }

/// Tokens of a text in which a backslash escapes in every literal.
pub(crate) fn tokenize_escaped(src: &str) -> Result<Vec<Token>, SqlError> { tokens(src, true) }

fn tokens(src: &str, escapes: bool) -> Result<Vec<Token>, SqlError> {
    let mut lexer = Lexer { src, bytes: src.as_bytes(), pos: 0, escapes };
    let mut tokens = Vec::new();
    loop {
        let token = lexer.next()?;
        let done = token.kind == TokenKind::Eof;
        tokens.push(token);
        if done {
            return Ok(tokens);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        match tokenize(src) {
            Ok(tokens) => tokens.into_iter().map(|t| t.kind).collect(),
            Err(e) => vec![TokenKind::Op(format!("ERR {} {}", e.code, e.message))],
        }
    }

    fn word(s: &str) -> TokenKind {
        TokenKind::Word { text: String::from(s), quoted: false }
    }

    #[test]
    fn lexes_words_numbers_and_operators() {
        let k = kinds("SELECT a1, \"MiXed\" FROM t WHERE x>=-1.5e3 AND y != 2;");
        assert!(k == vec![
            word("select"),
            word("a1"),
            TokenKind::Comma,
            TokenKind::Word { text: String::from("MiXed"), quoted: true },
            word("from"),
            word("t"),
            word("where"),
            word("x"),
            TokenKind::Op(String::from(">=")),
            TokenKind::Op(String::from("-")),
            TokenKind::Number(String::from("1.5e3")),
            word("and"),
            word("y"),
            TokenKind::Op(String::from("<>")),
            TokenKind::Number(String::from("2")),
            TokenKind::Semicolon,
            TokenKind::Eof,
        ]);
    }

    #[test]
    fn lexes_unicode() {
        assert!(kinds("U&'d\\0061t'") == vec![TokenKind::String("dat".to_string()),TokenKind::Eof]);
        assert!(kinds("U&'!!+!+000061' UESCAPE '!'") == vec![TokenKind::String("!+a".to_string()),TokenKind::Eof]);
        assert!(kinds("U&'\\d800\\dc00'") == kinds("U&'\\+010000'"));
        assert!(tokenize("U&'\\d800x'").is_err());
    }

    #[test]
    fn lexes_strings() {
        assert!(kinds("'it''s'") == vec![TokenKind::String(String::from("it's")), TokenKind::Eof]);
        assert!(kinds("'a'\n  'b'") == vec![TokenKind::String(String::from("ab")), TokenKind::Eof]);
        assert!(kinds("E'a\\nb\\x41\\u00e9'") == vec![TokenKind::String(String::from("a\nbAé")), TokenKind::Eof]);
        assert!(kinds("'back\\slash'") == vec![TokenKind::String(String::from("back\\slash")), TokenKind::Eof]);
        assert!(kinds("$$a'b$$") == vec![TokenKind::String(String::from("a'b")), TokenKind::Eof]);
        assert!(kinds("$q$x$$y$q$") == vec![TokenKind::String(String::from("x$$y")), TokenKind::Eof]);
        assert!(kinds("x::int") == vec![word("x"), TokenKind::DoubleColon, word("int"), TokenKind::Eof]);
    }

    #[test]
    fn skips_comments() {
        assert!(kinds("1 -- c\n/* a /* nested */ b */ 2") == vec![
            TokenKind::Number(String::from("1")),
            TokenKind::Number(String::from("2")),
            TokenKind::Eof,
        ]);
        assert!(kinds("1--2") == vec![TokenKind::Number(String::from("1")), TokenKind::Eof]);
    }

    #[test]
    fn reports_lexical_errors() {
        let e = tokenize("SELECT 'abc").err();
        assert!(matches!(e, Some(ref e) if e.code == "42601" && e.position == Some(7)));
        let e = tokenize("SELECT 1abc").err();
        assert!(matches!(e, Some(ref e) if e.message == "trailing junk after numeric literal at or near \"1abc\""));
        assert!(tokenize("/* open").is_err());
        assert!(tokenize("\"\"").is_err());
        assert!(tokenize("\"open").is_err());
        assert!(tokenize("E'\\u12'").is_err());
        assert!(tokenize("E'\\0'").is_err());
    }

    #[test]
    fn splits_operators_like_postgres() {
        assert!(kinds("a=-1") == vec![
            word("a"),
            TokenKind::Op(String::from("=")),
            TokenKind::Op(String::from("-")),
            TokenKind::Number(String::from("1")),
            TokenKind::Eof,
        ]);
        assert!(kinds("a||b") == vec![word("a"), TokenKind::Op(String::from("||")), word("b"), TokenKind::Eof]);
        assert!(kinds("1_000.5") == vec![TokenKind::Number(String::from("1000.5")), TokenKind::Eof]);
        assert!(kinds(".5") == vec![TokenKind::Number(String::from(".5")), TokenKind::Eof]);
    }

    #[test]
    fn truncates_long_identifiers() {
        let long = "a".repeat(70);
        assert!(kinds(&long) == vec![word(&"a".repeat(63)), TokenKind::Eof]);
    }
}
