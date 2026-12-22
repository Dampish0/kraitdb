//! Text and binary forms. Output is byte for byte PostgreSQL's.
use super::*;

fn syntax(kind: Kind, whole: &str) -> SqlError {
    SqlError::new("22P02", format!("invalid input syntax for type {}: \"{}\"", kind.name(), whole))
}

struct Input<'a> {
    rest: &'a str,
    whole: &'a str,
    kind: Kind,
}

fn space(c: char) -> bool { matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}') }

impl<'a> Input<'a> {
    fn bad(&self) -> SqlError { syntax(self.kind, self.whole) }

    fn skip(&mut self) { self.rest = self.rest.trim_start_matches(space); }

    fn eat(&mut self, c: char) -> bool {
        match self.rest.strip_prefix(c) {
            Some(rest) => { self.rest = rest; true }
            None => false,
        }
    }

    fn need(&mut self, c: char) -> Result<()> { if self.eat(c) { Ok(()) } else { Err(self.bad()) } }

    fn done(&self) -> Result<()> { if self.rest.is_empty() { Ok(()) } else { Err(self.bad()) } }

    /// One `double precision` number and the space around it.
    fn number(&mut self) -> Result<f64> {
        self.skip();
        let end = self.rest.find(|c: char| space(c) || matches!(c, ',' | '(' | ')' | '<' | '>' | '[' | ']' | '{' | '}'))
            .unwrap_or(self.rest.len());
        let token = self.rest.get(..end).ok_or_else(|| self.bad())?;
        let n = numbers::float8(token).map_err(|e| if e.code == "22003" { e } else { self.bad() })?;
        self.rest = self.rest.get(end..).ok_or_else(|| self.bad())?;
        self.skip();
        Ok(n)
    }

    /// `x,y`, with or without parentheses.
    fn pair(&mut self) -> Result<P> {
        self.skip();
        let paren = self.eat('(');
        let x = self.number()?;
        self.need(',')?;
        let y = self.number()?;
        if paren {
            self.need(')')?;
            self.skip();
        }
        Ok(P { x, y })
    }

    /// `path_decode`: a list of points, which `[...]` leaves open where
    /// that is allowed. Returns whether it did.
    fn points(&mut self, open: bool, count: usize) -> Result<(bool, Vec<P>)> {
        let mut depth = 0u32;
        let mut is_open = false;
        self.skip();
        if self.rest.starts_with('[') {
            if !open { return Err(self.bad()); }
            is_open = true;
            depth = 1;
            self.eat('[');
        } else if let Some(after) = self.rest.strip_prefix('(') {
            let inner = after.trim_start_matches(space);
            if inner.starts_with('(') {
                depth = 1;
                self.rest = inner;
            } else if self.rest.rfind('(') == Some(0) {
                depth = 1;
                self.rest = inner;
            }
        }
        let mut out = Vec::new();
        for _ in 0..count {
            out.push(self.pair()?);
            self.eat(',');
        }
        while depth > 0 {
            if self.rest.starts_with(')') || (self.rest.starts_with(']') && is_open && depth == 1) {
                self.rest = self.rest.get(1..).unwrap_or("");
                depth = depth.saturating_sub(1);
                self.skip();
            } else {
                return Err(self.bad());
            }
        }
        Ok((is_open, out))
    }

    /// The number of points that the commas of the input promise.
    fn count(&self) -> Result<usize> {
        let commas = self.whole.matches(',').count();
        if commas % 2 == 0 { return Err(self.bad()); }
        Ok(commas / 2 + 1)
    }
}

pub fn parse(kind: Kind, whole: &str) -> Result<Geo> {
    let mut s = Input { rest: whole, whole, kind };
    Ok(match kind {
        Kind::Point => {
            let p = s.pair()?;
            s.done()?;
            Geo::Point(p)
        }
        Kind::Lseg | Kind::Box => {
            let (_, points) = s.points(kind == Kind::Lseg, 2)?;
            s.done()?;
            let [a, b] = points.as_slice() else { return Err(s.bad()); };
            if kind == Kind::Lseg { Geo::Lseg(*a, *b) } else { boxed(*a, *b) }
        }
        Kind::Path => {
            let count = s.count()?;
            s.skip();
            // A single extra parenthesis may wrap the whole list.
            let mut extra = false;
            if s.rest.starts_with('(') && s.rest.rfind('(') != Some(0)
                && s.rest.get(1..).map_or(false, |r| r.trim_start_matches(space).starts_with('(')) {
                extra = true;
                s.eat('(');
            }
            let (open, points) = s.points(true, count)?;
            if extra {
                s.need(')')?;
                s.skip();
            }
            s.done()?;
            Geo::Path { closed: !open, points }
        }
        Kind::Polygon => {
            let count = s.count()?;
            let (_, points) = s.points(false, count)?;
            s.done()?;
            Geo::Polygon(points)
        }
        Kind::Line => {
            s.skip();
            if s.eat('{') {
                let a = s.number()?;
                s.need(',')?;
                let b = s.number()?;
                s.need(',')?;
                let c = s.number()?;
                s.need('}')?;
                s.skip();
                s.done()?;
                if zero(a) && zero(b) {
                    return Err(error("22P02", "invalid line specification: A and B cannot both be zero"));
                }
                Geo::Line(Line { a, b, c })
            } else {
                let (_, points) = s.points(true, 2)?;
                s.done()?;
                let [a, b] = points.as_slice() else { return Err(s.bad()); };
                if same_point(*a, *b) {
                    return Err(error("22P02", "invalid line specification: must be two distinct points"));
                }
                Geo::Line(lines::through(*a, *b)?)
            }
        }
        Kind::Circle => {
            let mut depth = 0u32;
            s.skip();
            if s.eat('<') {
                depth = 1;
                s.skip();
            } else if let Some(after) = s.rest.strip_prefix('(') {
                if after.trim_start_matches(space).starts_with('(') {
                    depth = 1;
                    s.rest = after;
                }
            }
            let center = s.pair()?;
            s.eat(',');
            let radius = s.number()?;
            if radius < 0.0 { return Err(s.bad()); }
            while depth > 0 {
                if s.eat('>') || s.eat(')') {
                    depth = depth.saturating_sub(1);
                    s.skip();
                } else {
                    return Err(s.bad());
                }
            }
            s.done()?;
            Geo::Circle(center, radius)
        }
    })
}

fn pair(p: &P, digits: i32) -> String {
    format!("({},{})", numbers::double_out(p.x, digits), numbers::double_out(p.y, digits))
}

fn list(points: &[P], digits: i32) -> String {
    points.iter().map(|p| pair(p, digits)).collect::<Vec<_>>().join(",")
}

impl Geo {
    /// The text form under `extra_float_digits`.
    pub fn format(&self, digits: i32) -> String {
        let n = |x: f64| numbers::double_out(x, digits);
        match self {
            Geo::Point(p) => pair(p, digits),
            Geo::Lseg(a, b) => format!("[{},{}]", pair(a, digits), pair(b, digits)),
            Geo::Path { closed: true, points } | Geo::Polygon(points) => format!("({})", list(points, digits)),
            Geo::Path { closed: false, points } => format!("[{}]", list(points, digits)),
            Geo::Box(h, l) => format!("{},{}", pair(h, digits), pair(l, digits)),
            Geo::Line(l) => format!("{{{},{},{}}}", n(l.a), n(l.b), n(l.c)),
            Geo::Circle(c, r) => format!("<{},{}>", pair(c, digits), n(*r)),
        }
    }

    pub fn send(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let put = |out: &mut Vec<u8>, p: &P| {
            out.extend_from_slice(&p.x.to_be_bytes());
            out.extend_from_slice(&p.y.to_be_bytes());
        };
        match self {
            Geo::Point(p) => put(&mut out, p),
            Geo::Lseg(a, b) | Geo::Box(a, b) => { put(&mut out, a); put(&mut out, b); }
            Geo::Path { closed, points } => {
                out.push(u8::from(*closed));
                out.extend_from_slice(&(points.len() as u32).to_be_bytes());
                for p in points { put(&mut out, p); }
            }
            Geo::Polygon(points) => {
                out.extend_from_slice(&(points.len() as u32).to_be_bytes());
                for p in points { put(&mut out, p); }
            }
            Geo::Line(l) => for x in [l.a, l.b, l.c] { out.extend_from_slice(&x.to_be_bytes()); },
            Geo::Circle(c, r) => { put(&mut out, c); out.extend_from_slice(&r.to_be_bytes()); }
        }
        out
    }
}

fn binary() -> SqlError { error("22P03", "incorrect binary data format") }

fn take(bytes: &mut &[u8]) -> Result<f64> {
    let head: [u8; 8] = bytes.get(..8).and_then(|b| b.try_into().ok()).ok_or_else(binary)?;
    *bytes = bytes.get(8..).ok_or_else(binary)?;
    Ok(f64::from_be_bytes(head))
}

fn take_point(bytes: &mut &[u8]) -> Result<P> { Ok(P { x: take(bytes)?, y: take(bytes)? }) }

fn take_points(bytes: &mut &[u8]) -> Result<Vec<P>> {
    let count: [u8; 4] = bytes.get(..4).and_then(|b| b.try_into().ok()).ok_or_else(binary)?;
    *bytes = bytes.get(4..).ok_or_else(binary)?;
    let count = u32::from_be_bytes(count) as usize;
    if count == 0 || count.checked_mul(16) != Some(bytes.len()) { return Err(binary()); }
    let mut out = Vec::new();
    for _ in 0..count { out.push(take_point(bytes)?); }
    Ok(out)
}

pub fn receive(kind: Kind, mut bytes: &[u8]) -> Result<Geo> {
    let b = &mut bytes;
    let out = match kind {
        Kind::Point => Geo::Point(take_point(b)?),
        Kind::Lseg => Geo::Lseg(take_point(b)?, take_point(b)?),
        Kind::Box => { let first = take_point(b)?; boxed(first, take_point(b)?) }
        Kind::Path => {
            let (&closed, rest) = b.split_first().ok_or_else(binary)?;
            *b = rest;
            Geo::Path { closed: closed != 0, points: take_points(b)? }
        }
        Kind::Polygon => Geo::Polygon(take_points(b)?),
        Kind::Line => {
            let line = Line { a: take(b)?, b: take(b)?, c: take(b)? };
            if zero(line.a) && zero(line.b) {
                return Err(error("22P03", "invalid line specification: A and B cannot both be zero"));
            }
            Geo::Line(line)
        }
        Kind::Circle => {
            let center = take_point(b)?;
            let radius = take(b)?;
            if radius < 0.0 { return Err(error("22P03", "invalid radius in external \"circle\" value")); }
            Geo::Circle(center, radius)
        }
    };
    if !b.is_empty() { return Err(binary()); }
    Ok(out)
}
