//! Cursor declarations and the `OPEN`, `FETCH`, `MOVE` and `CLOSE` statements.
use super::*;

impl Cursor<'_> {
    /// `name [[NO] SCROLL] CURSOR [(args)] {FOR | IS} query`, after the name.
    /// `None` when this declaration is not a cursor's.
    pub(super) fn cursor_declaration(&mut self) -> Result<Option<Box<Bound>>> {
        let scroll = if self.word(0) == "no" && self.word(1) == "scroll" {
            self.bump();
            self.bump();
            Some(false)
        } else if self.word(0) == "scroll" && self.word(1) == "cursor" {
            self.bump();
            Some(true)
        } else { None };
        if !(self.word(0) == "cursor" && matches!(self.word(1), "for" | "is" | "(")) {
            return if scroll.is_some() { Err(self.bad()) } else { Ok(None) };
        }
        self.bump();
        let mut args = Vec::new();
        if self.eat("(") {
            loop {
                let name = self.id()?;
                args.push((name, self.expr(&[",", ")"])?));
                if !self.eat(",") { break; }
            }
            self.need(")")?;
        }
        if !self.eat("is") { self.need("for")?; }
        let query = self.expr(&[";"])?;
        Ok(Some(Box::new(Bound { args, scroll, query })))
    }

    pub(super) fn open_statement(&mut self) -> Result<Op> {
        self.bump();
        let name = self.qualified()?;
        let scroll = if self.word(0) == "no" {
            self.bump();
            self.need("scroll")?;
            Some(false)
        } else if self.eat("scroll") { Some(true) } else { None };
        if self.eat("for") {
            let query = if self.word(0) == "execute" { self.dynamic(";")? }
                else { Query { text: self.expr(&[";"])?, ..Query::default() } };
            return Ok(Op::Open(name, Open::Query(scroll, query)));
        }
        if scroll.is_some() { return Err(self.bad()); }
        Ok(Op::Open(name, Open::Bound(self.cursor_arguments()?)))
    }

    /// The parenthesized arguments of a bound cursor, each maybe `name := value`.
    pub(crate) fn cursor_arguments(&mut self) -> Result<Vec<(Option<String>, String)>> {
        let mut args = Vec::new();
        if !self.eat("(") { return Ok(args); }
        loop {
            let named = if self.word(1) == ":" && self.word(2) == "=" {
                let n = self.id()?;
                self.bump();
                self.bump();
                Some(n)
            } else if matches!(self.word(1), ":=" | "=>") {
                let n = self.id()?;
                self.bump();
                Some(n)
            } else if self.word(1) == "=" && self.word(2) == ">" {
                let n = self.id()?;
                self.bump();
                self.bump();
                Some(n)
            } else { None };
            args.push((named, self.expr(&[",", ")"])?));
            if !self.eat(",") { break; }
        }
        self.need(")")?;
        Ok(args)
    }

    /// The direction of `FETCH` or `MOVE`, with its `FROM` or `IN`. The flag
    /// says whether it can pass more than one row.
    fn direction(&mut self) -> Result<(Direction, bool)> {
        use Direction::{Absolute, Backward, Forward, Relative};
        let one = || Some("1".to_string());
        // A cursor's name alone, whatever word it is.
        if matches!(self.word(1), "into" | ";" | "") { return Ok((Forward(one()), false)); }
        let mut many = false;
        let direction = match self.word(0) {
            "next" => { self.bump(); Forward(one()) }
            "prior" => { self.bump(); Backward(one()) }
            "first" => { self.bump(); Absolute("1".to_string()) }
            "last" => { self.bump(); Absolute("-1".to_string()) }
            "absolute" => { self.bump(); Absolute(self.expr(&["from", "in", ";"])?) }
            "relative" => { self.bump(); Relative(self.expr(&["from", "in", ";"])?) }
            "all" => { self.bump(); many = true; Forward(None) }
            w @ ("forward" | "backward") => {
                let forward = w == "forward";
                self.bump();
                let count = if matches!(self.word(0), "from" | "in") { one() }
                    else if self.eat("all") { many = true; None }
                    else { many = true; Some(self.expr(&["from", "in", ";"])?) };
                if forward { Forward(count) } else { Backward(count) }
            }
            _ => {
                let start = self.i;
                let count = self.until(&["from", "in", "into", ";"]);
                if !matches!(self.word(0), "from" | "in") || count.is_empty() {
                    self.i = start;
                    return Ok((Forward(one()), false));
                }
                many = true;
                Forward(Some(count))
            }
        };
        if !self.eat("from") { self.need("in")?; }
        Ok((direction, many))
    }

    pub(super) fn fetch_statement(&mut self) -> Result<Op> {
        let is_move = self.word(0) == "move";
        self.bump();
        // `FETCH FROM c` and `FETCH IN c`.
        if matches!(self.word(0), "from" | "in") && !matches!(self.word(1), "into" | ";" | "") { self.bump(); }
        let (direction, many) = self.direction()?;
        let name = self.qualified()?;
        let into = if is_move { Vec::new() } else {
            if many { return Err(err("0A000", "FETCH statement cannot return multiple rows")); }
            self.need("into")?;
            self.targets()?
        };
        Ok(Op::Fetch(name, direction, into))
    }
}
