//! The French stop words and the Snowball French stemmer, written from its published description.
//!
//! While a word is stemmed, a `u`, `i` or `y` that acts as a consonant is written in upper case, and `ë` and `ï` as
//! `He` and `Hi`: none of `U`, `I`, `Y` and `H` counts as a vowel.

/// Snowball's `french.stop`, the words that the `french_stem` dictionary drops.
const STOP_WORDS: [&str; 155] = [
    "au", "aux", "avec", "ce", "ces", "dans", "de", "des", "du", "elle", "en", "et", "eux", "il", "je", "la",
    "le", "leur", "lui", "ma", "mais", "me", "même", "mes", "moi", "mon", "ne", "nos", "notre", "nous", "on",
    "ou", "par", "pas", "pour", "qu", "que", "qui", "sa", "se", "ses", "son", "sur", "ta", "te", "tes", "toi",
    "ton", "tu", "un", "une", "vos", "votre", "vous", "c", "d", "j", "l", "à", "m", "n", "s", "t", "y", "été",
    "étée", "étées", "étés", "étant", "étante", "étants", "étantes", "suis", "es", "est", "sommes", "êtes",
    "sont", "serai", "seras", "sera", "serons", "serez", "seront", "serais", "serait", "serions", "seriez",
    "seraient", "étais", "était", "étions", "étiez", "étaient", "fus", "fut", "fûmes", "fûtes", "furent",
    "sois", "soit", "soyons", "soyez", "soient", "fusse", "fusses", "fût", "fussions", "fussiez", "fussent",
    "ayant", "ayante", "ayantes", "ayants", "eu", "eue", "eues", "eus", "ai", "as", "avons", "avez", "ont",
    "aurai", "auras", "aura", "aurons", "aurez", "auront", "aurais", "aurait", "aurions", "auriez", "auraient",
    "avais", "avait", "avions", "aviez", "avaient", "eut", "eûmes", "eûtes", "eurent", "aie", "aies", "ait",
    "ayons", "ayez", "aient", "eusse", "eusses", "eût", "eussions", "eussiez", "eussent",
];

pub fn is_stop_word(word: &str) -> bool {
    STOP_WORDS.contains(&word)
}

fn vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'â' | 'à' | 'ë' | 'é' | 'ê' | 'è' | 'ï' | 'î' | 'ô' | 'û' | 'ù')
}

/// What becomes of an ending of a noun, adjective or adverb.
#[derive(Clone, Copy)]
enum Ending {
    Plain, Ateur, Logie, Usion, Ence, Ement, Ite, If, Eaux, Aux, Euse, Issement, Amment, Emment, Ment,
}

const ENDINGS: [(&str, Ending); 43] = [
    ("ance", Ending::Plain), ("iqUe", Ending::Plain), ("isme", Ending::Plain), ("able", Ending::Plain),
    ("iste", Ending::Plain), ("eux", Ending::Plain), ("ances", Ending::Plain), ("iqUes", Ending::Plain),
    ("ismes", Ending::Plain), ("ables", Ending::Plain), ("istes", Ending::Plain),
    ("atrice", Ending::Ateur), ("ateur", Ending::Ateur), ("ation", Ending::Ateur), ("atrices", Ending::Ateur),
    ("ateurs", Ending::Ateur), ("ations", Ending::Ateur),
    ("logie", Ending::Logie), ("logies", Ending::Logie),
    ("usion", Ending::Usion), ("ution", Ending::Usion), ("usions", Ending::Usion), ("utions", Ending::Usion),
    ("ence", Ending::Ence), ("ences", Ending::Ence), ("ement", Ending::Ement), ("ements", Ending::Ement),
    ("ité", Ending::Ite), ("ités", Ending::Ite),
    ("if", Ending::If), ("ive", Ending::If), ("ifs", Ending::If), ("ives", Ending::If),
    ("eaux", Ending::Eaux), ("aux", Ending::Aux), ("euse", Ending::Euse), ("euses", Ending::Euse),
    ("issement", Ending::Issement), ("issements", Ending::Issement),
    ("amment", Ending::Amment), ("emment", Ending::Emment), ("ment", Ending::Ment), ("ments", Ending::Ment),
];

/// Endings of verbs in -ir, which must follow a consonant.
const IR_ENDINGS: [&str; 35] = [
    "îmes", "ît", "îtes", "i", "ie", "ies", "ir", "ira", "irai", "iraIent", "irais", "irait", "iras", "irent", "irez",
    "iriez", "irions", "irons", "iront", "is", "issaIent", "issais", "issait", "issant", "issante", "issantes",
    "issants", "isse", "issent", "isses", "issez", "issiez", "issions", "issons", "it",
];

/// Other verb endings: these go as they are, and those below take an `e` before them along.
const ER_ENDINGS: [&str; 20] = [
    "é", "ée", "ées", "és", "èrent", "er", "era", "erai", "eraIent", "erais", "erait", "eras", "erez", "eriez",
    "erions", "erons", "eront", "ez", "iez", "ions",
];
const A_ENDINGS: [&str; 18] = [
    "âmes", "ât", "âtes", "a", "ai", "aIent", "ais", "ait", "ant", "ante", "antes", "ants", "as", "asse", "assent",
    "asses", "assiez", "assions",
];

/// The word being stemmed, with the starts of its regions RV, R1 and R2.
struct Word {
    chars: Vec<char>,
    rv: usize,
    r1: usize,
    r2: usize,
}

impl Word {
    fn at(&self, i: usize) -> char {
        self.chars.get(i).copied().unwrap_or(' ')
    }

    /// The character `back` places before the end, where 1 is the last.
    fn last(&self, back: usize) -> char {
        self.chars.len().checked_sub(back).map_or(' ', |i| self.at(i))
    }

    /// Where `suffix` starts, if the word ends with it.
    fn find(&self, suffix: &str) -> Option<usize> {
        let start = self.chars.len().checked_sub(suffix.chars().count())?;
        self.chars.iter().skip(start).copied().eq(suffix.chars()).then_some(start)
    }

    /// Where the longest of `suffixes` that the word ends with inside RV starts.
    fn longest(&self, suffixes: &[&str]) -> Option<usize> {
        suffixes.iter().filter_map(|s| self.find(s)).filter(|&start| start >= self.rv).min()
    }

    fn replace(&mut self, start: usize, with: &str) {
        self.chars.truncate(start);
        self.chars.extend(with.chars());
    }

    /// Removes `suffix` if the word ends with it inside R2. Says whether it did.
    fn cut(&mut self, suffix: &str) -> bool {
        let found = self.find(suffix).filter(|&start| start >= self.r2);
        if let Some(start) = found {
            self.chars.truncate(start);
        }
        found.is_some()
    }

    /// Removes `suffix` in R2; elsewhere writes `with` for it.
    fn cut_or(&mut self, suffix: &str, with: &str) {
        if let Some(start) = self.find(suffix) {
            self.replace(start, if start >= self.r2 { "" } else { with });
        }
    }

    /// The position after the first vowel from `from` on, or after the first non-vowel if `wanted` is false.
    fn past(&self, from: usize, wanted: bool) -> Option<usize> {
        let found = self.chars.iter().skip(from).position(|&c| vowel(c) == wanted)?;
        Some(from.saturating_add(found).saturating_add(1))
    }

    fn mark_regions(&mut self) {
        let end = self.chars.len();
        let starts = |p: &str| self.chars.iter().take(3).copied().eq(p.chars());
        let two_vowels = end >= 3 && vowel(self.at(0)) && vowel(self.at(1));
        self.rv = if two_vowels || starts("par") || starts("col") || starts("tap") {
            3
        } else {
            self.past(1, true).unwrap_or(end)
        };
        let region = |from: usize| self.past(from, true).and_then(|i| self.past(i, false));
        let r1 = region(0);
        let r2 = r1.and_then(region);
        self.r1 = r1.unwrap_or(end);
        self.r2 = r2.unwrap_or(end);
    }

    /// Whether a noun, adjective or adverb ending was taken off. An adverb in -amment, -emment or -ment answers no,
    /// because what is left is often a participle, whose own ending goes next.
    fn standard_suffix(&mut self) -> bool {
        let found = ENDINGS.iter().filter_map(|&(s, kind)| Some((self.find(s)?, kind))).min_by_key(|&(start, _)| start);
        let Some((start, kind)) = found else { return false };
        let (rv, r1, r2) = (start >= self.rv, start >= self.r1, start >= self.r2);
        match kind {
            Ending::Plain if r2 => self.replace(start, ""),
            Ending::Ateur if r2 => {
                self.replace(start, "");
                self.cut_or("ic", "iqU");
            }
            Ending::Logie if r2 => self.replace(start, "log"),
            Ending::Usion if r2 => self.replace(start, "u"),
            Ending::Ence if r2 => self.replace(start, "ent"),
            Ending::Ement if rv => {
                self.replace(start, "");
                self.after_ement();
            }
            Ending::Ite if r2 => {
                self.replace(start, "");
                if self.find("abil").is_some() {
                    self.cut_or("abil", "abl");
                } else if self.find("ic").is_some() {
                    self.cut_or("ic", "iqU");
                } else {
                    self.cut("iv");
                }
            }
            Ending::If if r2 => {
                self.replace(start, "");
                if self.cut("at") {
                    self.cut_or("ic", "iqU");
                }
            }
            Ending::Eaux => self.replace(start, "eau"),
            Ending::Aux if r1 => self.replace(start, "al"),
            Ending::Euse if r2 => self.replace(start, ""),
            Ending::Euse if r1 => self.replace(start, "eux"),
            Ending::Issement if r1 && start > 0 && !vowel(self.at(start.saturating_sub(1))) => self.replace(start, ""),
            Ending::Amment if rv => {
                self.replace(start, "ant");
                return false;
            }
            Ending::Emment if rv => {
                self.replace(start, "ent");
                return false;
            }
            Ending::Ment => {
                if start > self.rv && vowel(self.at(start.saturating_sub(1))) {
                    self.replace(start, "");
                }
                return false;
            }
            _ => return false,
        }
        true
    }

    fn after_ement(&mut self) {
        if self.find("iv").is_some() {
            if self.cut("iv") {
                self.cut("at");
            }
        } else if let Some(start) = self.find("eus") {
            if start >= self.r2 {
                self.replace(start, "");
            } else if start >= self.r1 {
                self.replace(start, "eux");
            }
        } else if let Some(start) = self.find("ièr").or_else(|| self.find("Ièr")) {
            if start >= self.rv {
                self.replace(start, "i");
            }
        } else if !self.cut("abl") {
            self.cut("iqU");
        }
    }

    fn ir_suffix(&mut self) -> bool {
        let Some(start) = self.longest(&IR_ENDINGS) else { return false };
        let before = self.at(start.saturating_sub(1));
        let found = start > self.rv && before != 'H' && !vowel(before);
        if found {
            self.replace(start, "");
        }
        found
    }

    fn verb_suffix(&mut self) -> bool {
        match (self.longest(&ER_ENDINGS), self.longest(&A_ENDINGS)) {
            (Some(er), a) if a.map_or(true, |a| er < a) => {
                if self.find("ions") == Some(er) && er < self.r2 {
                    return false;
                }
                self.replace(er, "");
            }
            (_, Some(a)) => {
                self.replace(a, "");
                if a > self.rv && self.last(1) == 'e' {
                    self.chars.pop();
                }
            }
            _ => return false,
        }
        true
    }

    fn residual_suffix(&mut self) {
        if self.last(1) == 's' && self.chars.len() > 1 {
            let before = self.last(2);
            let hi = before == 'i' && self.last(3) == 'H';
            if hi || !matches!(before, 'a' | 'i' | 'o' | 'u' | 'è' | 's') {
                self.chars.pop();
            }
        }
        let Some(start) = self.longest(&["ion", "ier", "ière", "Ier", "Ière", "e"]) else { return };
        if self.find("ion") == Some(start) {
            if start >= self.r2 && start > self.rv && matches!(self.at(start.saturating_sub(1)), 's' | 't') {
                self.replace(start, "");
            }
        } else if self.find("e") == Some(start) {
            self.replace(start, "");
        } else {
            self.replace(start, "i");
        }
    }

    fn undouble(&mut self) {
        if ["enn", "onn", "ett", "ell", "eill"].iter().any(|s| self.find(s).is_some()) {
            self.chars.pop();
        }
    }

    /// Writes `e` for an `é` or `è` that only consonants follow.
    fn unaccent(&mut self) {
        let Some(at) = self.chars.iter().rposition(|&c| vowel(c)) else { return };
        if at.saturating_add(1) < self.chars.len() {
            if let Some(c) = self.chars.get_mut(at) {
                if matches!(*c, 'é' | 'è') {
                    *c = 'e';
                }
            }
        }
    }
}

/// Marks the letters that act as consonants, from left to right: a letter that was marked is no vowel to the next one.
fn prelude(word: &str) -> Vec<char> {
    let mut chars: Vec<char> = word.chars().collect();
    let mut out: Vec<char> = Vec::new();
    let mut at = 0usize;
    while let Some(&c) = chars.get(at) {
        at = at.saturating_add(1);
        let after = chars.get(at.saturating_add(1)).copied().map_or(false, vowel);
        if let Some(next) = chars.get_mut(at) {
            match *next {
                'u' if c == 'q' || vowel(c) && after => *next = 'U',
                'i' if vowel(c) && after => *next = 'I',
                'y' if vowel(c) => *next = 'Y',
                _ => {}
            }
        }
        match c {
            'ë' => out.extend(['H', 'e']),
            'ï' => out.extend(['H', 'i']),
            'y' if chars.get(at).copied().map_or(false, vowel) => out.push('Y'),
            _ => out.push(c),
        }
    }
    out
}

fn postlude(chars: &[char]) -> String {
    let mut out = String::new();
    let mut rest = chars.iter().copied().peekable();
    while let Some(c) = rest.next() {
        match c {
            'I' => out.push('i'),
            'U' => out.push('u'),
            'Y' => out.push('y'),
            'H' => match rest.peek() {
                Some('e') => { rest.next(); out.push('ë'); }
                Some('i') => { rest.next(); out.push('ï'); }
                _ => {}
            },
            c => out.push(c),
        }
    }
    out
}

/// The stem of a lower-case word.
pub fn stem(word: &str) -> String {
    let mut word = Word { chars: prelude(word), rv: 0, r1: 0, r2: 0 };
    word.mark_regions();
    if word.standard_suffix() || word.ir_suffix() || word.verb_suffix() {
        let last = word.chars.len().saturating_sub(1);
        match word.last(1) {
            'Y' => word.replace(last, "i"),
            'ç' => word.replace(last, "c"),
            _ => {}
        }
    } else {
        word.residual_suffix();
    }
    word.undouble();
    word.unaccent();
    postlude(&word.chars)
}
