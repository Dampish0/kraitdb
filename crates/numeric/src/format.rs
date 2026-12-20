//! Common numeric pictures in the C locale. Parse once per call, then
//! lay out the rounded magnitude and the sign independently.
use super::*;

#[derive(Default)]
struct Picture {
    whole: String,
    places: usize,
    mandatory: usize,
    leading: usize,
    digits: usize,
    point: bool,
    fill: bool,
    currency: bool,
    plus: bool,
    trailing: bool,
    brackets: bool,
    scientific: bool,
}

impl Picture {
    fn parse(pattern: &str) -> Result<Self, SqlError> {
        let mut p = Self::default();
        let upper = pattern.to_ascii_uppercase();
        let mut s = upper.as_str();
        while let Some(c) = s.chars().next() {
            if p.scientific {
                return Err(error("42601", "\"EEEE\" must be the last pattern used"));
            }
            if let Some(rest) = s.strip_prefix("EEEE") {
                if p.plus || p.currency || p.fill || p.brackets || p.whole.contains(',') {
                    return Err(error("42601", "\"EEEE\" is incompatible with other formats")
                        .with_detail(String::from("\"EEEE\" may only be used together with digit and decimal point patterns.")));
                }
                p.scientific = true;
                s = rest;
            } else if let Some(rest) = s.strip_prefix("FM") {
                p.fill = true;
                s = rest;
            } else if let Some(rest) = s.strip_prefix("PR") {
                p.brackets = true;
                s = rest;
            } else {
                s = s.strip_prefix(c).unwrap_or("");
                match c {
                    '9' | '0' => {
                        if p.brackets {
                            return Err(SqlError::new("42601", format!("\"{}\" must be ahead of \"PR\"", c)));
                        }
                        if p.point {
                            p.places += 1;
                            if c == '0' {
                                p.mandatory = p.places;
                            }
                        } else {
                            p.whole.push(c);
                            p.digits += 1;
                            if c == '0' || p.leading > 0 {
                                p.leading += 1;
                            }
                        }
                    }
                    ',' if !p.point => p.whole.push(','),
                    '.' => {
                        if p.point {
                            return Err(error("42601", "multiple decimal points"));
                        }
                        p.point = true;
                    }
                    'L' if p.digits == 0 => p.currency = true,
                    'S' => {
                        if p.plus {
                            return Err(error("42601", "cannot use \"S\" twice"));
                        }
                        p.plus = true;
                        p.trailing = p.digits != 0;
                    }
                    _ => return Err(error("0A000", "unsupported numeric format pattern")),
                }
            }
            if p.brackets && p.plus {
                return Err(error("42601", "cannot use \"PR\" and \"S\"/\"PL\"/\"MI\"/\"SG\" together"));
            }
        }
        Ok(p)
    }

    fn exponential(&self, x: &Numeric) -> String {
        if !x.is_finite() {
            return format!(" {}.{}", "#".repeat(self.digits), "#".repeat(self.places + 4));
        }
        let e = x.exponent();
        let mantissa = x.abs().product(&math::ten(-e)).quantize(self.places as i32, true);
        let sign = if x.negative() { "-" } else { " " };
        format!("{}{}e{}{:02}", sign, mantissa.to_string(), if e < 0 { "-" } else { "+" }, e.abs())
    }

    fn render(&self, x: &Numeric) -> String {
        let rounded = x.quantize(self.places as i32, true);
        let text = rounded.abs().to_string();
        let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
        let overflow = whole.len() > self.digits;
        let nan = rounded.is_nan() && !overflow;
        let mut frac = if overflow { "#".repeat(self.places) } else { fraction.to_string() };
        if self.fill {
            while frac.len() > self.mandatory && frac.ends_with('0') {
                frac.pop();
            }
        }
        let mut digits = if overflow { "#".repeat(self.digits) } else { whole.to_string() };
        if digits == "0" && !frac.is_empty() && self.leading == 0 {
            digits.clear();
        }
        if digits.len() < self.leading {
            digits = format!("{}{}", "0".repeat(self.leading - digits.len()), digits);
        }
        let skip = self.digits.saturating_sub(digits.len());
        let mut out = String::new();
        if self.currency {
            // The C locale's currency symbol is a space.
            out.push(' ');
        }
        let mut seen = 0;
        let mut chars = digits.chars();
        for c in self.whole.chars() {
            if c == ',' {
                if seen > skip {
                    out.push(',');
                } else if !self.fill {
                    out.push(' ');
                }
                continue;
            }
            if seen < skip {
                if !self.fill {
                    out.push(' ');
                }
            } else {
                if seen == skip {
                    self.prefix(&mut out, rounded.negative());
                }
                if let Some(d) = chars.next() {
                    out.push(d);
                }
            }
            seen += 1;
        }
        if digits.is_empty() {
            self.prefix(&mut out, rounded.negative());
        }
        if self.point && !nan && (self.places != 0 || overflow) {
            out.push('.');
            out.push_str(&frac);
        }
        if !nan || !self.point {
            if self.trailing {
                out.push(if rounded.negative() { '-' } else { '+' });
            } else if self.brackets {
                if rounded.negative() {
                    out.push('>');
                } else if !self.fill {
                    out.push(' ');
                }
            }
        }
        out
    }

    fn prefix(&self, out: &mut String, negative: bool) {
        if self.trailing {
            return;
        }
        if negative {
            out.push(if self.brackets { '<' } else { '-' });
        } else if self.plus {
            out.push('+');
        } else if !self.fill {
            out.push(' ');
        }
    }
}

impl Numeric {
    /// Format common C-locale SQL to_char pictures. See docs/numeric.md
    /// for the supported patterns and format length limit.
    pub fn to_char(&self, pattern: &str) -> Result<String, SqlError> {
        if pattern.len() > 16383 {
            return Err(error("54000", "numeric format string is too long"));
        }
        let picture = Picture::parse(pattern)?;
        if picture.scientific {
            Ok(picture.exponential(self))
        } else if picture.digits == 0 && !picture.point {
            Ok(String::new())
        } else {
            Ok(picture.render(self))
        }
    }
}
