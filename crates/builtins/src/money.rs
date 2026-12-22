//! `money`: a count of cents, read and written in the C locale's form.
use super::*;

fn bad(input: &str) -> SqlError {
    SqlError::new("22P02", format!("invalid input syntax for type money: \"{}\"", input))
}

fn too_large(input: &str) -> SqlError {
    SqlError::new("22003", format!("value \"{}\" is out of range for type money", input))
}

fn space(c: Option<&u8>) -> bool {
    matches!(c, Some(b' ' | b'\t' | b'\n' | b'\r' | 11 | 12))
}

fn skip(s: &[u8], mut at: usize, what: &dyn Fn(u8) -> bool) -> usize {
    while s.get(at).map_or(false, |&c| what(c)) { at = at.saturating_add(1); }
    at
}

fn blanks(s: &[u8], at: usize) -> usize { skip(s, at, &|c| space(Some(&c))) }

fn symbol(s: &[u8], at: usize) -> usize {
    if s.get(at) == Some(&b'$') { at.saturating_add(1) } else { at }
}

/// `cash_in`: an optional sign or parenthesis and currency symbol, digits
/// with group separators, and cents rounded from the third decimal. The
/// value is gathered negative, so that the most negative amount fits.
pub fn parse(input: &str) -> Result<i64> {
    let s = input.as_bytes();
    let mut at = blanks(s, symbol(s, blanks(s, 0)));
    let mut negative = false;
    match s.get(at) {
        Some(b'-' | b'(') => { negative = true; at = at.saturating_add(1); }
        Some(b'+') => at = at.saturating_add(1),
        _ => {}
    }
    at = blanks(s, symbol(s, blanks(s, at)));
    let mut value = 0i64;
    let mut places = 0u32;
    let mut point = false;
    let push = |v: i64, d: i64| v.checked_mul(10).and_then(|v| v.checked_sub(d)).ok_or_else(|| too_large(input));
    while let Some(&c) = s.get(at) {
        match c {
            b'0'..=b'9' if !point || places < 2 => {
                value = push(value, i64::from(c.saturating_sub(b'0')))?;
                if point { places = places.saturating_add(1); }
            }
            b'.' if !point => point = true,
            b',' => {}
            _ => break,
        }
        at = at.saturating_add(1);
    }
    if matches!(s.get(at), Some(b'5'..=b'9')) {
        value = value.checked_sub(1).ok_or_else(|| too_large(input))?;
    }
    while places < 2 {
        value = push(value, 0)?;
        places = places.saturating_add(1);
    }
    at = skip(s, at, &|c| c.is_ascii_digit());
    while let Some(&c) = s.get(at) {
        match c {
            b'-' => negative = true,
            b')' | b'+' | b'$' => {}
            c if space(Some(&c)) => {}
            _ => return Err(bad(input)),
        }
        at = at.saturating_add(1);
    }
    if negative { Ok(value) } else { value.checked_neg().ok_or_else(|| too_large(input)) }
}

/// `cash_out`: `-$1,234.56`.
pub fn format(cents: i64) -> String {
    let n = cents.unsigned_abs();
    let digits = (n / 100).to_string();
    let mut out = String::from(if cents < 0 { "-$" } else { "$" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && digits.len().saturating_sub(i) % 3 == 0 { out.push(','); }
        out.push(c);
    }
    out.push_str(&format!(".{:02}", n % 100));
    out
}

const SMALL: [&str; 28] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
    "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];

fn small(n: u64) -> &'static str {
    SMALL.get(usize::try_from(n).unwrap_or(0)).copied().unwrap_or("zero")
}

fn tens(n: u64) -> &'static str { small(18u64.saturating_add(n / 10)) }

/// Three digits in words.
fn hundreds(n: u64) -> String {
    let tu = n % 100;
    if n <= 20 { return small(n).to_string(); }
    if tu == 0 { return format!("{} hundred", small(n / 100)); }
    if n > 99 {
        let head = small(n / 100);
        return if n % 10 == 0 && tu > 10 {
            format!("{} hundred {}", head, tens(tu))
        } else if tu < 20 {
            format!("{} hundred and {}", head, small(tu))
        } else {
            format!("{} hundred {} {}", head, tens(tu), small(tu % 10))
        };
    }
    if n % 10 == 0 && tu > 10 { tens(tu).to_string() }
    else if tu < 20 { small(tu).to_string() }
    else { format!("{} {}", tens(tu), small(tu % 10)) }
}

/// `cash_words`.
pub fn words(cents: i64) -> String {
    let n = cents.unsigned_abs();
    let mut out = String::from(if cents < 0 { "minus " } else { "" });
    let dollars = n / 100;
    let mut scale = 1_000_000_000_000_000u64;
    for name in [" quadrillion ", " trillion ", " billion ", " million ", " thousand ", ""] {
        let group = (dollars / scale) % 1000;
        if group != 0 { out.push_str(&hundreds(group)); out.push_str(name); }
        scale /= 1000;
        if scale == 0 { break; }
    }
    if dollars == 0 { out.push_str("zero"); }
    out.push_str(if dollars == 1 { " dollar and " } else { " dollars and " });
    out.push_str(&hundreds(n % 100));
    out.push_str(if n % 100 == 1 { " cent" } else { " cents" });
    let mut chars = out.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => out,
    }
}
