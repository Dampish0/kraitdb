//! The English stop words and the Snowball English (Porter2) stemmer, written from its published
//! description.

/// Snowball's `english.stop`, the words that the `english_stem` dictionary drops.
const STOP_WORDS: [&str; 127] = [
    "i", "me", "my", "myself", "we", "our", "ours", "ourselves", "you", "your", "yours", "yourself",
    "yourselves", "he", "him", "his", "himself", "she", "her", "hers", "herself", "it", "its",
    "itself", "they", "them", "their", "theirs", "themselves", "what", "which", "who", "whom",
    "this", "that", "these", "those", "am", "is", "are", "was", "were", "be", "been", "being",
    "have", "has", "had", "having", "do", "does", "did", "doing", "a", "an", "the", "and", "but",
    "if", "or", "because", "as", "until", "while", "of", "at", "by", "for", "with", "about",
    "against", "between", "into", "through", "during", "before", "after", "above", "below", "to",
    "from", "up", "down", "in", "out", "on", "off", "over", "under", "again", "further", "then",
    "once", "here", "there", "when", "where", "why", "how", "all", "any", "both", "each", "few",
    "more", "most", "other", "some", "such", "no", "nor", "not", "only", "own", "same", "so",
    "than", "too", "very", "s", "t", "can", "will", "just", "don", "should", "now",
];

pub fn is_stop_word(word: &str) -> bool {
    STOP_WORDS.contains(&word)
}

/// Words that the algorithm doesn't get from its rules.
const EXCEPTIONS: [(&str, &str); 18] = [
    ("skis", "ski"), ("skies", "sky"), ("dying", "die"), ("lying", "lie"), ("tying", "tie"),
    ("idly", "idl"), ("gently", "gentl"), ("ugly", "ugli"), ("early", "earli"), ("only", "onli"),
    ("singly", "singl"), ("sky", "sky"), ("news", "news"), ("howe", "howe"), ("atlas", "atlas"),
    ("cosmos", "cosmos"), ("bias", "bias"), ("andes", "andes"),
];

/// Words that stay as they are once their plural ending is gone.
const AFTER_PLURAL: [&str; 8] =
    ["inning", "outing", "canning", "herring", "earring", "proceed", "exceed", "succeed"];

fn vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
}

/// The word being stemmed, with the starts of its regions R1 and R2.
struct Word {
    chars: Vec<char>,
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

    fn ends(&self, suffix: &str) -> bool {
        let length = suffix.len();
        self.chars.len() >= length
            && self.chars.iter().skip(self.chars.len().saturating_sub(length)).copied().eq(suffix.chars())
    }

    /// Where an ending of `length` starts.
    fn stem_length(&self, length: usize) -> usize {
        self.chars.len().saturating_sub(length)
    }

    fn replace(&mut self, length: usize, with: &str) {
        self.chars.truncate(self.stem_length(length));
        self.chars.extend(with.chars());
    }

    fn has_vowel(&self, end: usize) -> bool {
        self.chars.iter().take(end).any(|&c| vowel(c))
    }

    /// The position after the first non-vowel that follows a vowel, from `from`.
    fn region(&self, from: usize) -> usize {
        let mut i = from.saturating_add(1);
        while i < self.chars.len() {
            if !vowel(self.at(i)) && vowel(self.at(i.saturating_sub(1))) {
                return i.saturating_add(1);
            }
            i = i.saturating_add(1);
        }
        self.chars.len()
    }

    /// Whether the first `end` characters end in a short syllable.
    fn short_syllable(&self, end: usize) -> bool {
        if end == 2 {
            return vowel(self.at(0)) && !vowel(self.at(1));
        }
        let Some(first) = end.checked_sub(3) else { return false };
        let last = self.at(first.saturating_add(2));
        !vowel(self.at(first)) && vowel(self.at(first.saturating_add(1)))
            && !vowel(last) && !matches!(last, 'w' | 'x' | 'Y')
    }

    /// The longest of the suffixes that the word ends with.
    fn longest<'a>(&self, suffixes: &[(&'a str, &'a str)]) -> Option<(&'a str, &'a str)> {
        suffixes.iter().copied().filter(|(s, _)| self.ends(s)).max_by_key(|(s, _)| s.len())
    }

    fn step0(&mut self) {
        for suffix in ["'s'", "'s", "'"] {
            if self.ends(suffix) {
                self.replace(suffix.len(), "");
                break;
            }
        }
    }

    fn step1a(&mut self) {
        if self.ends("sses") {
            self.replace(4, "ss");
        } else if self.ends("ied") || self.ends("ies") {
            let with = if self.stem_length(3) > 1 { "i" } else { "ie" };
            self.replace(3, with);
        } else if self.ends("us") || self.ends("ss") {
        } else if self.ends("s") && self.has_vowel(self.stem_length(2)) {
            self.replace(1, "");
        }
    }

    fn step1b(&mut self) {
        let suffixes = [("eed", ""), ("eedly", ""), ("ed", ""), ("edly", ""), ("ing", ""), ("ingly", "")];
        let Some((suffix, _)) = self.longest(&suffixes) else { return };
        let start = self.stem_length(suffix.len());
        if suffix.starts_with("ee") {
            if start >= self.r1 {
                self.replace(suffix.len(), "ee");
            }
            return;
        }
        if !self.has_vowel(start) {
            return;
        }
        self.replace(suffix.len(), "");
        if self.ends("at") || self.ends("bl") || self.ends("iz") {
            self.chars.push('e');
        } else if ["bb", "dd", "ff", "gg", "mm", "nn", "pp", "rr", "tt"].iter().any(|d| self.ends(d)) {
            self.chars.pop();
        } else if self.r1 >= self.chars.len() && self.short_syllable(self.chars.len()) {
            self.chars.push('e');
        }
    }

    fn step1c(&mut self) {
        let length = self.chars.len();
        if length > 2 && matches!(self.last(1), 'y' | 'Y') && !vowel(self.last(2)) {
            self.replace(1, "i");
        }
    }

    fn step2(&mut self) {
        let suffixes = [
            ("tional", "tion"), ("enci", "ence"), ("anci", "ance"), ("abli", "able"), ("entli", "ent"),
            ("izer", "ize"), ("ization", "ize"), ("ational", "ate"), ("ation", "ate"), ("ator", "ate"),
            ("alism", "al"), ("aliti", "al"), ("alli", "al"), ("fulness", "ful"), ("ousli", "ous"),
            ("ousness", "ous"), ("iveness", "ive"), ("iviti", "ive"), ("biliti", "ble"), ("bli", "ble"),
            ("ogi", "og"), ("fulli", "ful"), ("lessli", "less"), ("li", ""),
        ];
        let Some((suffix, with)) = self.longest(&suffixes) else { return };
        let start = self.stem_length(suffix.len());
        if start < self.r1 {
            return;
        }
        let before = self.last(suffix.len().saturating_add(1));
        if suffix == "ogi" && before != 'l' || suffix == "li" && !"cdeghkmnrt".contains(before) {
            return;
        }
        self.replace(suffix.len(), with);
    }

    fn step3(&mut self) {
        let suffixes = [
            ("tional", "tion"), ("ational", "ate"), ("alize", "al"), ("icate", "ic"), ("iciti", "ic"),
            ("ical", "ic"), ("ful", ""), ("ness", ""), ("ative", ""),
        ];
        let Some((suffix, with)) = self.longest(&suffixes) else { return };
        let start = self.stem_length(suffix.len());
        if start >= self.r1 && (suffix != "ative" || start >= self.r2) {
            self.replace(suffix.len(), with);
        }
    }

    fn step4(&mut self) {
        let suffixes = [
            ("al", ""), ("ance", ""), ("ence", ""), ("er", ""), ("ic", ""), ("able", ""), ("ible", ""),
            ("ant", ""), ("ement", ""), ("ment", ""), ("ent", ""), ("ism", ""), ("ate", ""), ("iti", ""),
            ("ous", ""), ("ive", ""), ("ize", ""), ("ion", ""),
        ];
        let Some((suffix, _)) = self.longest(&suffixes) else { return };
        let start = self.stem_length(suffix.len());
        if start >= self.r2 && (suffix != "ion" || matches!(self.last(4), 's' | 't')) {
            self.replace(suffix.len(), "");
        }
    }

    fn step5(&mut self) {
        let start = self.stem_length(1);
        match self.last(1) {
            'e' if start >= self.r2 || start >= self.r1 && !self.short_syllable(start) => {
                self.chars.pop();
            }
            'l' if start >= self.r2 && self.last(2) == 'l' => {
                self.chars.pop();
            }
            _ => {}
        }
    }
}

/// The stem of a lower-case word.
pub fn stem(word: &str) -> String {
    if let Some((_, stem)) = EXCEPTIONS.iter().find(|(from, _)| *from == word) {
        return stem.to_string();
    }
    let mut chars: Vec<char> = word.chars().collect();
    if chars.len() <= 2 {
        return word.to_string();
    }
    if chars.first() == Some(&'\'') {
        chars.remove(0);
    }
    // A `y` that starts the word or follows a vowel is a consonant, written `Y` until the end.
    let mut after_vowel = true;
    for c in &mut chars {
        if *c == 'y' && after_vowel {
            *c = 'Y';
        }
        after_vowel = vowel(*c);
    }
    let mut word = Word { chars, r1: 0, r2: 0 };
    let prefix = ["gener", "commun", "arsen"].iter().find(|p| {
        word.chars.iter().take(p.len()).copied().eq(p.chars())
    });
    word.r1 = prefix.map_or_else(|| word.region(0), |p| p.len());
    word.r2 = word.region(word.r1);
    word.step0();
    word.step1a();
    let done: String = word.chars.iter().collect();
    if !AFTER_PLURAL.contains(&done.as_str()) {
        word.step1b();
        word.step1c();
        word.step2();
        word.step3();
        word.step4();
        word.step5();
    }
    word.chars.iter().map(|&c| if c == 'Y' { 'y' } else { c }).collect()
}
