//! Lawrence Philips' Double Metaphone (C/C++ Users Journal, June 2000):
//! a primary and an alternate reading of how a name is said, four characters
//! each. The rules follow the published description, letter by letter.

const LENGTH: usize = 4;

struct Word {
    letters: Vec<char>,
    primary: String,
    alternate: String,
    slavic: bool,
}

impl Word {
    /// The letter at `i`; a space past either end.
    fn at(&self, i: usize) -> char { self.letters.get(i).copied().unwrap_or(' ') }
    /// The letter `n` before `i`; a NUL before the start.
    fn back(&self, i: usize, n: usize) -> char { i.checked_sub(n).map_or('\0', |j| self.at(j)) }
    /// Whether one of `options` starts at `i`; spaces pad the end.
    fn is(&self, i: usize, options: &[&str]) -> bool {
        options.iter().any(|s| s.chars().enumerate().all(|(k, c)| self.at(i.saturating_add(k)) == c))
    }
    /// The same, starting `n` before `i`.
    fn was(&self, i: usize, n: usize, options: &[&str]) -> bool {
        i.checked_sub(n).is_some_and(|j| self.is(j, options))
    }
    fn vowel(&self, i: usize) -> bool { matches!(self.at(i), 'A' | 'E' | 'I' | 'O' | 'U' | 'Y') }
    fn vowel_back(&self, i: usize, n: usize) -> bool { i.checked_sub(n).is_some_and(|j| self.vowel(j)) }
    fn add(&mut self, both: &str) { self.split(both, both) }
    fn split(&mut self, primary: &str, alternate: &str) {
        self.primary.push_str(primary);
        self.alternate.push_str(alternate);
    }
    fn germanic(&self) -> bool { self.is(0, &["VAN ", "VON ", "SCH"]) }

    /// Reads the C at `i`; returns how many letters it used.
    fn c(&mut self, i: usize) -> usize {
        // Germanic "ach".
        if i > 1 && !self.vowel_back(i, 2) && self.was(i, 1, &["ACH"]) && self.at(i + 2) != 'I'
            && (self.at(i + 2) != 'E' || self.was(i, 2, &["BACHER", "MACHER"])) {
            self.add("K");
            return 2;
        }
        if i == 0 && self.is(i, &["CAESAR"]) { self.add("S"); return 2; }
        if self.is(i, &["CHIA"]) { self.add("K"); return 2; }
        if self.is(i, &["CH"]) { self.ch(i); return 2; }
        if self.is(i, &["CZ"]) && !self.was(i, 2, &["WICZ"]) { self.split("S", "X"); return 2; }
        if self.is(i + 1, &["CIA"]) { self.add("X"); return 3; }
        // A double C, but not as in McClellan.
        if self.is(i, &["CC"]) && !(i == 1 && self.at(0) == 'M') {
            if self.is(i + 2, &["I", "E", "H"]) && !self.is(i + 2, &["HU"]) {
                if i == 1 && self.back(i, 1) == 'A' || self.was(i, 1, &["UCCEE", "UCCES"]) { self.add("KS"); }
                else { self.add("X"); }
                return 3;
            }
            self.add("K");
            return 2;
        }
        if self.is(i, &["CK", "CG", "CQ"]) { self.add("K"); return 2; }
        if self.is(i, &["CI", "CE", "CY"]) {
            if self.is(i, &["CIO", "CIE", "CIA"]) { self.split("S", "X"); } else { self.add("S"); }
            return 2;
        }
        self.add("K");
        if self.is(i + 1, &[" C", " Q", " G"]) { 3 }
        else if self.is(i + 1, &["C", "K", "Q"]) && !self.is(i + 1, &["CE", "CI"]) { 2 }
        else { 1 }
    }

    fn ch(&mut self, i: usize) {
        if i > 0 && self.is(i, &["CHAE"]) { self.split("K", "X"); return; }
        // Greek roots at the start.
        if i == 0 && (self.is(i + 1, &["HARAC", "HARIS"]) || self.is(i + 1, &["HOR", "HYM", "HIA", "HEM"]))
            && !self.is(0, &["CHORE"]) {
            self.add("K");
            return;
        }
        let hard = self.germanic()
            || self.was(i, 2, &["ORCHES", "ARCHIT", "ORCHID"])
            || self.is(i + 2, &["T", "S"])
            || (i == 0 || matches!(self.back(i, 1), 'A' | 'O' | 'U' | 'E'))
                && self.is(i + 2, &["L", "R", "N", "M", "B", "H", "F", "V", "W", " "]);
        if hard { self.add("K"); }
        else if i == 0 { self.add("X"); }
        else if self.is(0, &["MC"]) { self.add("K"); }
        else { self.split("X", "K"); }
    }

    fn g(&mut self, i: usize) -> usize {
        let next = self.at(i + 1);
        if next == 'H' { self.gh(i); return 2; }
        if next == 'N' {
            if i == 1 && self.vowel(0) && !self.slavic { self.split("KN", "N"); }
            else if !self.is(i + 2, &["EY"]) && !self.slavic { self.split("N", "KN"); }
            else { self.add("KN"); }
            return 2;
        }
        if self.is(i + 1, &["LI"]) && !self.slavic { self.split("KL", "L"); return 2; }
        if i == 0 && (next == 'Y'
            || self.is(i + 1, &["ES", "EP", "EB", "EL", "EY", "IB", "IL", "IN", "IE", "EI", "ER"])) {
            self.split("K", "J");
            return 2;
        }
        if (self.is(i + 1, &["ER"]) || next == 'Y') && !self.is(0, &["DANGER", "RANGER", "MANGER"])
            && !matches!(self.back(i, 1), 'E' | 'I') && !self.was(i, 1, &["RGY", "OGY"]) {
            self.split("K", "J");
            return 2;
        }
        if self.is(i + 1, &["E", "I", "Y"]) || self.was(i, 1, &["AGGI", "OGGI"]) {
            if self.germanic() || self.is(i + 1, &["ET"]) { self.add("K"); }
            else if self.is(i + 1, &["IER "]) { self.add("J"); }
            else { self.split("J", "K"); }
            return 2;
        }
        self.add("K");
        if next == 'G' { 2 } else { 1 }
    }

    fn gh(&mut self, i: usize) {
        if i > 0 && !self.vowel_back(i, 1) { self.add("K"); return; }
        if i == 0 {
            if self.at(i + 2) == 'I' { self.add("J"); } else { self.add("K"); }
            return;
        }
        // Silent, as in "Hugh", "bough", "broughton".
        if i > 1 && self.was(i, 2, &["B", "H", "D"]) || i > 2 && self.was(i, 3, &["B", "H", "D"])
            || i > 3 && self.was(i, 4, &["B", "H"]) {
            return;
        }
        if i > 2 && self.back(i, 1) == 'U' && self.was(i, 3, &["C", "G", "L", "R", "T"]) { self.add("F"); }
        else if i > 0 && self.back(i, 1) != 'I' { self.add("K"); }
    }

    fn j(&mut self, i: usize) -> usize {
        let used = if self.at(i + 1) == 'J' { 2 } else { 1 };
        let spanish = self.is(i, &["JOSE"]) || self.is(0, &["SAN "]);
        if spanish {
            if i == 0 && self.at(i + 4) == ' ' || self.is(0, &["SAN "]) { self.add("H"); }
            else { self.split("J", "H"); }
            return 1;
        }
        if i == 0 { self.split("J", "A"); }
        else if self.vowel_back(i, 1) && !self.slavic && matches!(self.at(i + 1), 'A' | 'O') { self.split("J", "H"); }
        else if i + 1 == self.letters.len() { self.split("J", ""); }
        else if !self.is(i + 1, &["L", "T", "K", "S", "N", "M", "B", "Z"]) && !self.was(i, 1, &["S", "K", "L"]) {
            self.add("J");
        }
        used
    }

    fn s(&mut self, i: usize) -> usize {
        // Silent in "isle" and "Carlisle".
        if self.was(i, 1, &["ISL", "YSL"]) { return 1; }
        if i == 0 && self.is(i, &["SUGAR"]) { self.split("X", "S"); return 1; }
        if self.is(i, &["SH"]) {
            if self.is(i + 1, &["HEIM", "HOEK", "HOLM", "HOLZ"]) { self.add("S"); } else { self.add("X"); }
            return 2;
        }
        if self.is(i, &["SIO", "SIA", "SIAN"]) {
            if self.slavic { self.add("S"); } else { self.split("S", "X"); }
            return 3;
        }
        // German and anglicised spellings, such as Smith and Schmidt.
        if i == 0 && self.is(i + 1, &["M", "N", "L", "W"]) || self.is(i + 1, &["Z"]) {
            self.split("S", "X");
            return if self.is(i + 1, &["Z"]) { 2 } else { 1 };
        }
        if self.is(i, &["SC"]) {
            if self.at(i + 2) == 'H' {
                if self.is(i + 3, &["OO", "ER", "EN", "UY", "ED", "EM"]) {
                    if self.is(i + 3, &["ER", "EN"]) { self.split("X", "SK"); } else { self.add("SK"); }
                } else if i == 0 && !self.vowel(3) && self.at(3) != 'W' { self.split("X", "S"); }
                else { self.add("X"); }
                return 3;
            }
            if self.is(i + 2, &["I", "E", "Y"]) { self.add("S"); } else { self.add("SK"); }
            return 3;
        }
        // French endings, as in "resnais".
        if i + 1 == self.letters.len() && self.was(i, 2, &["AI", "OI"]) { self.split("", "S"); }
        else { self.add("S"); }
        if self.is(i + 1, &["S", "Z"]) { 2 } else { 1 }
    }

    fn w(&mut self, i: usize) -> usize {
        if self.is(i, &["WR"]) { self.add("R"); return 2; }
        if i == 0 && (self.vowel(i + 1) || self.is(i, &["WH"])) {
            if self.vowel(i + 1) { self.split("A", "F"); } else { self.add("A"); }
        }
        // Arnow should match Arnoff.
        if i + 1 == self.letters.len() && self.vowel_back(i, 1)
            || self.was(i, 1, &["EWSKI", "EWSKY", "OWSKI", "OWSKY"]) || self.is(0, &["SCH"]) {
            self.split("", "F");
            return 1;
        }
        if self.is(i, &["WICZ", "WITZ"]) { self.split("TS", "FX"); return 4; }
        1
    }

    /// Reads the letter at `i`; returns how many letters it used.
    fn step(&mut self, i: usize) -> usize {
        let c = self.at(i);
        let next = self.at(i + 1);
        let double = |same: char| if next == same { 2 } else { 1 };
        match c {
            'A' | 'E' | 'I' | 'O' | 'U' | 'Y' => { if i == 0 { self.add("A"); } 1 }
            'B' => { self.add("P"); double('B') }
            '\u{c7}' => { self.add("S"); 1 }
            'C' => self.c(i),
            'D' => {
                if self.is(i, &["DG"]) {
                    if self.is(i + 2, &["I", "E", "Y"]) { self.add("J"); 3 } else { self.add("TK"); 2 }
                } else {
                    self.add("T");
                    if self.is(i, &["DT", "DD"]) { 2 } else { 1 }
                }
            }
            'F' => { self.add("F"); double('F') }
            'G' => self.g(i),
            'H' => {
                // Kept only at the start or between vowels.
                if (i == 0 || self.vowel_back(i, 1)) && self.vowel(i + 1) { self.add("H"); 2 } else { 1 }
            }
            'J' => self.j(i),
            'K' => { self.add("K"); double('K') }
            'L' => {
                if next == 'L' {
                    let n = self.letters.len();
                    let spanish = i + 3 == n && self.was(i, 1, &["ILLO", "ILLA", "ALLE"])
                        || (n >= 2 && self.is(n - 2, &["AS", "OS"]) || n >= 1 && self.is(n - 1, &["A", "O"]))
                            && self.was(i, 1, &["ALLE"]);
                    if spanish { self.split("L", ""); } else { self.add("L"); }
                    2
                } else { self.add("L"); 1 }
            }
            'M' => {
                self.add("M");
                let umb = self.was(i, 1, &["UMB"]) && (i + 2 == self.letters.len() || self.is(i + 2, &["ER"]));
                if umb || next == 'M' { 2 } else { 1 }
            }
            'N' => { self.add("N"); double('N') }
            '\u{d1}' => { self.add("N"); 1 }
            'P' => {
                if next == 'H' { self.add("F"); 2 }
                else { self.add("P"); if matches!(next, 'P' | 'B') { 2 } else { 1 } }
            }
            'Q' => { self.add("K"); double('Q') }
            'R' => {
                // A French final R, as in "Rogier".
                if i + 1 == self.letters.len() && !self.slavic && self.was(i, 2, &["IE"])
                    && !self.was(i, 4, &["ME", "MA"]) {
                    self.split("", "R");
                } else {
                    self.add("R");
                }
                double('R')
            }
            'S' => self.s(i),
            'T' => {
                if self.is(i, &["TION", "TIA", "TCH"]) { self.add("X"); 3 }
                else if self.is(i, &["TH", "TTH"]) {
                    if self.is(i + 2, &["OM", "AM"]) || self.germanic() { self.add("T"); }
                    else { self.split("0", "T"); }
                    2
                } else {
                    self.add("T");
                    if matches!(next, 'T' | 'D') { 2 } else { 1 }
                }
            }
            'V' => { self.add("F"); double('V') }
            'W' => self.w(i),
            'X' => {
                // Silent at the end of French words such as "breaux".
                let french = i + 1 == self.letters.len()
                    && (self.was(i, 3, &["IAU", "EAU"]) || self.was(i, 2, &["AU", "OU"]));
                if !french { self.add("KS"); }
                if matches!(next, 'C' | 'X') { 2 } else { 1 }
            }
            'Z' => {
                if next == 'H' { self.add("J"); return 2; }
                if self.is(i + 1, &["ZO", "ZI", "ZA"]) || self.slavic && i > 0 && self.back(i, 1) != 'T' {
                    self.split("S", "TS");
                } else {
                    self.add("S");
                }
                double('Z')
            }
            _ => 1,
        }
    }
}

/// The primary and alternate codes of `text`.
pub fn codes(text: &str) -> (String, String) {
    let letters: Vec<char> = text.chars().map(|c| c.to_ascii_uppercase()).collect();
    let joined: String = letters.iter().collect();
    let slavic = joined.contains('W') || joined.contains('K') || joined.contains("CZ") || joined.contains("WITZ");
    let mut word = Word { letters, primary: String::new(), alternate: String::new(), slavic };
    // Silent first letters, and an X that sounds like Z.
    let mut i = if word.is(0, &["GN", "KN", "PN", "WR", "PS"]) { 1 } else { 0 };
    if word.at(0) == 'X' { word.add("S"); i = 1; }
    while (word.primary.len() < LENGTH || word.alternate.len() < LENGTH) && i < word.letters.len() {
        let used = word.step(i);
        i = i.saturating_add(used);
    }
    let cut = |s: &str| s.chars().take(LENGTH).collect();
    (cut(&word.primary), cut(&word.alternate))
}

#[cfg(test)]
mod tests {
    #[test]
    fn published_examples() {
        assert!(super::codes("Smith") == ("SM0".to_string(), "XMT".to_string()));
        assert!(super::codes("Schmidt") == ("XMT".to_string(), "SMT".to_string()));
        assert!(super::codes("Thompson").0 == "TMPS");
        assert!(super::codes("") == (String::new(), String::new()));
    }
}
