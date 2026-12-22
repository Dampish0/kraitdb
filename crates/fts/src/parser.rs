//! PostgreSQL's default text search parser: it splits a document into tokens of 23 types.
//!
//! The rules were found from the reference's `ts_parse`. Every character belongs to some token;
//! what starts nothing else is "blank". A URL also gives its host and path, and a hyphenated word
//! its parts.

pub const ASCII_WORD: u8 = 1;
pub const WORD: u8 = 2;
pub const NUM_WORD: u8 = 3;
pub const EMAIL: u8 = 4;
pub const URL: u8 = 5;
pub const HOST: u8 = 6;
pub const SCIENTIFIC: u8 = 7;
pub const VERSION: u8 = 8;
pub const NUM_PART: u8 = 9;
pub const WORD_PART: u8 = 10;
pub const ASCII_PART: u8 = 11;
pub const BLANK: u8 = 12;
pub const TAG: u8 = 13;
pub const PROTOCOL: u8 = 14;
pub const NUM_HWORD: u8 = 15;
pub const ASCII_HWORD: u8 = 16;
pub const HWORD: u8 = 17;
pub const URL_PATH: u8 = 18;
pub const FILE: u8 = 19;
pub const FLOAT: u8 = 20;
pub const INT: u8 = 21;
pub const UINT: u8 = 22;
pub const ENTITY: u8 = 23;

/// Each token type with its alias and description, as `ts_token_type` lists them.
pub const TOKEN_TYPES: [(u8, &str, &str); 23] = [
    (1, "asciiword", "Word, all ASCII"),
    (2, "word", "Word, all letters"),
    (3, "numword", "Word, letters and digits"),
    (4, "email", "Email address"),
    (5, "url", "URL"),
    (6, "host", "Host"),
    (7, "sfloat", "Scientific notation"),
    (8, "version", "Version number"),
    (9, "hword_numpart", "Hyphenated word part, letters and digits"),
    (10, "hword_part", "Hyphenated word part, all letters"),
    (11, "hword_asciipart", "Hyphenated word part, all ASCII"),
    (12, "blank", "Space symbols"),
    (13, "tag", "XML tag"),
    (14, "protocol", "Protocol head"),
    (15, "numhword", "Hyphenated word, letters and digits"),
    (16, "asciihword", "Hyphenated word, all ASCII"),
    (17, "hword", "Hyphenated word, all letters"),
    (18, "url_path", "URL path"),
    (19, "file", "File or path name"),
    (20, "float", "Decimal notation"),
    (21, "int", "Signed integer"),
    (22, "uint", "Unsigned integer"),
    (23, "entity", "XML entity"),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: u8,
    pub text: String,
}

/// The document being split. Positions are indexes of characters.
struct Text {
    chars: Vec<char>,
}

/// Every character outside ASCII counts as a letter, as in the reference's C locale.
fn letter(c: char) -> bool {
    c.is_ascii_alphabetic() || !c.is_ascii()
}

fn word_char(c: char) -> bool {
    c.is_ascii_digit() || letter(c)
}

fn url_char(c: char) -> bool {
    c.is_ascii_graphic() && !matches!(c, '"' | '<' | '>' | '\\' | '^' | '`' | '{' | '|' | '}')
}

impl Text {
    fn is(&self, at: usize, test: impl Fn(char) -> bool) -> bool {
        self.chars.get(at).is_some_and(|&c| test(c))
    }

    fn has(&self, at: usize, c: char) -> bool {
        self.chars.get(at) == Some(&c)
    }

    /// Where the run of characters that pass `test` from `at` ends.
    fn run(&self, at: usize, test: impl Fn(char) -> bool) -> usize {
        let mut end = at;
        while self.is(end, &test) {
            end = end.saturating_add(1);
        }
        end
    }

    fn slice(&self, from: usize, to: usize) -> String {
        self.chars.iter().take(to).skip(from).collect()
    }

    fn token(&self, out: &mut Vec<Token>, kind: u8, from: usize, to: usize) -> usize {
        out.push(Token { kind, text: self.slice(from, to) });
        to
    }

    /// ASCII letters and digits, joined by single characters of `joiners`.
    fn label(&self, at: usize, joiners: &[char]) -> usize {
        let mut end = self.run(at, |c| c.is_ascii_alphanumeric());
        if end == at {
            return at;
        }
        while self.is(end, |c| joiners.contains(&c)) && self.is(end.saturating_add(1), |c| c.is_ascii_alphanumeric()) {
            end = self.run(end.saturating_add(1), |c| c.is_ascii_alphanumeric());
        }
        end
    }

    /// A host name, which ends in a top-level domain of two letters or more, with its port.
    fn host(&self, at: usize) -> Option<usize> {
        let mut end = self.label(at, &['-', '_']);
        if end == at {
            return None;
        }
        let mut found = None;
        while self.has(end, '.') {
            let start = end.saturating_add(1);
            let letters = self.run(start, |c| c.is_ascii_alphabetic());
            if letters >= start.saturating_add(2) && !self.is(letters, |c| c.is_ascii_alphanumeric()) {
                found = Some(letters);
            }
            let next = self.label(start, &['-', '_']);
            if next == start {
                break;
            }
            end = next;
        }
        let mut found = found?;
        let digits = found.saturating_add(1);
        if self.has(found, ':') && self.is(digits, |c| c.is_ascii_digit()) {
            found = self.run(digits, |c| c.is_ascii_digit());
        }
        Some(found)
    }

    fn email(&self, at: usize) -> Option<usize> {
        let local = self.label(at, &['.', '_', '-']);
        if local == at || !self.has(local, '@') {
            return None;
        }
        self.host(local.saturating_add(1))
    }

    /// The rest of a file or path name from `at`.
    fn path(&self, at: usize) -> usize {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let mut end = at;
        loop {
            let next = end.saturating_add(1);
            let previous = end.checked_sub(1).and_then(|p| self.chars.get(p)).copied();
            let takes = match self.chars.get(end) {
                Some(&c) if plain(c) || c == '-' => true,
                Some('.') => {
                    self.is(next, plain)
                        || matches!(previous, Some('.' | '/')) && (self.has(next, '/') || self.has(next, '.'))
                }
                Some('/') => {
                    self.is(next, |c| plain(c) || c == '~')
                        || self.has(next, '.')
                            && self.is(next.saturating_add(1), |c| plain(c) || c == '.' || c == '/')
                }
                _ => false,
            };
            if !takes {
                return end;
            }
            end = next;
        }
    }

    /// A file name that starts with `/`, `./`, `../` or `~`.
    fn rooted_path(&self, at: usize) -> Option<usize> {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let one = at.saturating_add(1);
        let two = at.saturating_add(2);
        match self.chars.get(at)? {
            '/' if self.is(one, plain) || self.has(one, '.') && self.is(two, plain) => Some(self.path(one)),
            '.' if self.has(one, '/') && self.is(two, plain) => Some(self.path(two)),
            '.' if self.has(one, '.') && self.has(two, '/') => {
                let rest = self.path(two);
                Some(rest.max(two))
            }
            '~' if self.is(one, plain) || self.has(one, '/') && self.is(two, plain) => Some(self.path(one)),
            _ => None,
        }
    }

    fn exponent(&self, at: usize) -> Option<usize> {
        if !self.is(at, |c| c == 'e' || c == 'E') {
            return None;
        }
        let mut digits = at.saturating_add(1);
        if self.is(digits, |c| c == '+' || c == '-') {
            digits = digits.saturating_add(1);
        }
        self.is(digits, |c| c.is_ascii_digit()).then(|| self.run(digits, |c| c.is_ascii_digit()))
    }

    /// Where a `.digits` group at `at` ends.
    fn fraction(&self, at: usize) -> Option<usize> {
        let digits = at.saturating_add(1);
        (self.has(at, '.') && self.is(digits, |c| c.is_ascii_digit()))
            .then(|| self.run(digits, |c| c.is_ascii_digit()))
    }

    fn signed(&self, out: &mut Vec<Token>, at: usize) -> Option<usize> {
        let first = at.saturating_add(1);
        if !self.is(first, |c| c.is_ascii_digit()) {
            return None;
        }
        let whole = self.run(first, |c| c.is_ascii_digit());
        let (end, kind) = match self.fraction(whole) {
            Some(end) if self.fraction(end).is_some() => return None,
            Some(end) => (end, FLOAT),
            None => (whole, INT),
        };
        Some(match self.exponent(end) {
            Some(end) => self.token(out, SCIENTIFIC, at, end),
            None => self.token(out, kind, at, end),
        })
    }

    fn number(&self, out: &mut Vec<Token>, at: usize) -> Option<usize> {
        let whole = self.run(at, |c| c.is_ascii_digit());
        if self.has(whole, '/') && self.is(whole.saturating_add(1), |c| c.is_ascii_alphanumeric() || c == '_') {
            let end = self.path(whole);
            return Some(self.token(out, FILE, at, end));
        }
        if let Some(mut end) = self.fraction(whole) {
            if self.fraction(end).is_some() {
                while let Some(next) = self.fraction(end) {
                    end = next;
                }
                return Some(self.token(out, VERSION, at, end));
            }
            return Some(match self.exponent(end) {
                Some(end) => self.token(out, SCIENTIFIC, at, end),
                None => self.token(out, FLOAT, at, end),
            });
        }
        if let Some(end) = self.exponent(whole) {
            return Some(self.token(out, SCIENTIFIC, at, end));
        }
        if self.is(whole, letter) {
            return None;
        }
        Some(self.token(out, UINT, at, whole))
    }

    /// A word, or a hyphenated word followed by its parts.
    fn word(&self, out: &mut Vec<Token>, at: usize) -> usize {
        let mut parts = Vec::new();
        let mut end = self.run(at, word_char);
        parts.push((at, end));
        let has_letter = |from: usize, to: usize| self.chars.iter().take(to).skip(from).any(|&c| letter(c));
        if has_letter(at, end) {
            while self.has(end, '-') {
                let start = end.saturating_add(1);
                let next = self.run(start, word_char);
                if !has_letter(start, next) {
                    break;
                }
                parts.push((start, next));
                end = next;
            }
        }
        let kind = |from: usize, to: usize, kinds: [u8; 3]| {
            let text = || self.chars.iter().take(to).skip(from);
            if text().any(|c| c.is_ascii_digit()) {
                kinds[0]
            } else if text().all(|&c| c.is_ascii_alphabetic() || c == '-') {
                kinds[1]
            } else {
                kinds[2]
            }
        };
        if parts.len() == 1 {
            return self.token(out, kind(at, end, [NUM_WORD, ASCII_WORD, WORD]), at, end);
        }
        self.token(out, kind(at, end, [NUM_HWORD, ASCII_HWORD, HWORD]), at, end);
        for (i, &(from, to)) in parts.iter().enumerate() {
            if i > 0 {
                out.push(Token { kind: BLANK, text: "-".to_string() });
            }
            self.token(out, kind(from, to, [NUM_PART, ASCII_PART, WORD_PART]), from, to);
        }
        // A hyphen right after the word belongs to it, not to a number that follows.
        if self.has(end, '-') {
            end = self.token(out, BLANK, end, end.saturating_add(1));
        }
        end
    }

    fn alphanumeric(&self, out: &mut Vec<Token>, at: usize) -> usize {
        let letters = self.run(at, |c| c.is_ascii_alphabetic());
        if letters > at && self.has(letters, ':') && self.has(letters.saturating_add(1), '/')
            && self.has(letters.saturating_add(2), '/')
        {
            return self.token(out, PROTOCOL, at, letters.saturating_add(3));
        }
        if let Some(end) = self.email(at) {
            return self.token(out, EMAIL, at, end);
        }
        if let Some(host) = self.host(at) {
            if self.has(host, '/') && self.is(host.saturating_add(1), url_char) {
                let end = self.run(host, url_char);
                self.token(out, URL, at, end);
                self.token(out, HOST, at, host);
                return self.token(out, URL_PATH, host, end);
            }
            return self.token(out, HOST, at, host);
        }
        if self.is(at, |c| c.is_ascii_digit()) {
            if let Some(end) = self.number(out, at) {
                return end;
            }
        } else {
            let first = self.run(at, |c| c.is_ascii_alphanumeric());
            let next = first.saturating_add(1);
            if first > at && (self.has(first, '.') || self.has(first, '/'))
                && self.is(next, |c| c.is_ascii_alphanumeric() || c == '_')
            {
                let end = self.path(first);
                return self.token(out, FILE, at, end);
            }
        }
        self.word(out, at)
    }

    /// The inside of a tag from `at`, up to and with its `>`.
    fn inside_tag(&self, at: usize) -> Option<usize> {
        let mut end = at;
        loop {
            let c = *self.chars.get(end)?;
            end = end.saturating_add(1);
            match c {
                '>' => return Some(end),
                '\'' | '"' => {
                    end = self.run(end, |d| d != c);
                    if !self.has(end, c) {
                        return None;
                    }
                    end = end.saturating_add(1);
                }
                c if c.is_ascii_alphanumeric() || c.is_ascii_whitespace() => {}
                '=' | '-' | '_' | '#' | '/' | ':' | '.' | '&' | '?' | '%' | '~' => {}
                _ => return None,
            }
        }
    }

    fn tag(&self, at: usize) -> Option<usize> {
        let one = at.saturating_add(1);
        let two = at.saturating_add(2);
        let ascii_letter = |c: char| c.is_ascii_alphabetic();
        match *self.chars.get(one)? {
            '/' | '?' if self.is(two, ascii_letter) => self.inside_tag(two),
            '!' if self.has(two, '-') && self.has(at.saturating_add(3), '-') => {
                let mut end = at.saturating_add(4);
                while end < self.chars.len() {
                    if self.has(end, '-') && self.has(end.saturating_add(1), '-') && self.has(end.saturating_add(2), '>') {
                        return Some(end.saturating_add(3));
                    }
                    end = end.saturating_add(1);
                }
                None
            }
            '!' if self.is(two, |c| c == 'd' || c == 'D') => self.inside_tag(two),
            c if c.is_ascii_alphabetic() => {
                let name = self.run(one, |c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'));
                match *self.chars.get(name)? {
                    '>' => Some(name.saturating_add(1)),
                    '/' if self.has(name.saturating_add(1), '>') => Some(name.saturating_add(2)),
                    c if c.is_ascii_whitespace() => self.inside_tag(name),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn entity(&self, at: usize) -> Option<usize> {
        let mut start = at.saturating_add(1);
        let end = if self.has(start, '#') {
            start = start.saturating_add(1);
            if self.is(start, |c| c == 'x' || c == 'X') {
                start = start.saturating_add(1);
                self.run(start, |c| c.is_ascii_hexdigit())
            } else {
                self.run(start, |c| c.is_ascii_digit())
            }
        } else if self.is(start, |c| c.is_ascii_alphabetic()) {
            self.run(start, |c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.' | '-'))
        } else {
            start
        };
        (end > start && self.has(end, ';')).then(|| end.saturating_add(1))
    }

    /// Reads what starts at `at` and returns where it ends, or `None` if nothing starts there.
    fn next(&self, out: &mut Vec<Token>, at: usize) -> Option<usize> {
        match *self.chars.get(at)? {
            '<' => self.tag(at).map(|end| self.token(out, TAG, at, end)),
            '&' => self.entity(at).map(|end| self.token(out, ENTITY, at, end)),
            '-' | '+' => self.signed(out, at),
            '/' | '.' | '~' => self.rooted_path(at).map(|end| self.token(out, FILE, at, end)),
            c if word_char(c) => Some(self.alphanumeric(out, at)),
            _ => None,
        }
    }
}

/// Splits `document` into its tokens.
pub fn parse(document: &str) -> Vec<Token> {
    let text = Text { chars: document.chars().collect() };
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < text.chars.len() {
        let end = text.next(&mut out, at).filter(|&end| end > at);
        at = match end {
            Some(end) => end,
            None => {
                let end = text.run(at.saturating_add(1), |c| {
                    !word_char(c) && !matches!(c, '<' | '-' | '+' | '&' | '/')
                });
                text.token(&mut out, BLANK, at, end)
            }
        };
    }
    out
}
