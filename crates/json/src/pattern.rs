//! Small, non-backtracking LIKE_REGEX subset. Each pass tracks the text
//! boundaries reachable after consuming one more pattern atom.
use super::*;

enum Atom {
    Any,
    Char(char),
    Class(bool, Vec<(char, char)>),
    Digit,
    Space,
    Word,
}

fn compile(pattern: &str, flags: &str) -> Res<(bool, Vec<(Atom, char)>, bool)> {
    for f in flags.chars() {
        if !"ismq".contains(f) {
            return Err(err("42601", "invalid input syntax for type jsonpath")
                .with_detail(format!("Unrecognized flag character \"{}\" in LIKE_REGEX predicate.", f)));
        }
    }
    let literal = flags.contains('q');
    let mut chars = pattern.chars().peekable();
    let mut atoms = Vec::new();
    let start = !literal && chars.peek() == Some(&'^');
    if start { chars.next(); }
    while let Some(c) = chars.next() {
        if literal { atoms.push((Atom::Char(c), ' ')); continue; }
        let atom = match c {
            '$' if chars.peek().is_none() => return Ok((start, atoms, true)),
            '.' => Atom::Any,
            '\\' => match chars.next() {
                Some('d') => Atom::Digit,
                Some('s') => Atom::Space,
                Some('w') => Atom::Word,
                Some(c) => Atom::Char(c),
                None => return Err(err("2201B", "invalid regular expression: invalid escape \\ sequence")),
            }
            '[' => {
                let negative = chars.peek() == Some(&'^');
                if negative { chars.next(); }
                let mut ranges = Vec::new();
                let bad = || err("2201B", "invalid regular expression: brackets [] not balanced");
                loop {
                    let lo = chars.next().ok_or_else(bad)?;
                    if lo == ']' { break; }
                    let mut hi = lo;
                    if chars.peek() == Some(&'-') {
                        chars.next();
                        if chars.peek() == Some(&']') { ranges.push(('-', '-')); }
                        else { hi = chars.next().ok_or_else(bad)?; }
                    }
                    if lo > hi { return Err(err("2201B", "invalid regular expression: invalid character range")); }
                    ranges.push((lo, hi));
                }
                Atom::Class(negative, ranges)
            }
            '(' | ')' | '|' | '{' | '}' => return Err(err("0A000", "unsupported regular expression construct")),
            '*' | '+' | '?' => return Err(err("2201B", "invalid regular expression: quantifier operand invalid")),
            _ => Atom::Char(c),
        };
        let quantifier = if matches!(chars.peek(), Some('*' | '+' | '?')) {
            chars.next().unwrap_or(' ')
        } else { ' ' };
        atoms.push((atom, quantifier));
    }
    Ok((start, atoms, false))
}

pub(super) fn validate(pattern: &str, flags: &str) -> Res<()> {
    compile(pattern, flags).map(|_| ())
}

fn accepts(atom: &Atom, c: char, flags: &str) -> bool {
    let fold = |ch: char| if flags.contains('i') { ch.to_ascii_lowercase() } else { ch };
    match atom {
        Atom::Any => c != '\n' || flags.contains('s'),
        Atom::Char(ch) => fold(*ch) == fold(c),
        Atom::Digit => c.is_ascii_digit(),
        Atom::Space => c.is_ascii_whitespace(),
        Atom::Word => c == '_' || c.is_ascii_alphanumeric(),
        Atom::Class(neg, ranges) => *neg != ranges.iter().any(|(lo, hi)| {
            fold(c) >= fold(*lo) && fold(c) <= fold(*hi)
        }),
    }
}

pub(super) fn matches(text: &str, pattern: &str, flags: &str) -> Res<bool> {
    let (start, atoms, end) = compile(pattern, flags)?;
    let multi = flags.contains('m');
    let mut row = vec![true];
    for c in text.chars() { row.push(!start || (multi && c == '\n')); }
    for (atom, q) in &atoms {
        let optional = *q == '*' || *q == '?';
        let repeat = *q == '*' || *q == '+';
        let mut next = vec![optional && row.first() == Some(&true)];
        for (i, c) in text.chars().enumerate() {
            let from = row.get(i) == Some(&true) || (repeat && next.last() == Some(&true));
            next.push((optional && row.get(i + 1) == Some(&true)) || (from && accepts(atom, c, flags)));
        }
        row = next;
    }
    if !end { return Ok(row.contains(&true)); }
    Ok(row.last() == Some(&true) || (multi && text.chars().enumerate()
        .any(|(i, c)| c == '\n' && row.get(i) == Some(&true))))
}
