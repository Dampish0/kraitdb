//! The options that CREATE and ALTER share: volatility, strictness, security,
//! planner hints and `SET` clauses.
use super::*;
use parser::Cursor;
use sql::lexer::TokenKind as K;

/// What one `SET` or `RESET` clause does to the routine's settings.
#[derive(Clone, Debug, PartialEq)]
pub enum Setting {
    Set(String),
    /// `TO DEFAULT` and `RESET name`.
    Default,
    /// `FROM CURRENT`, which only a statement being run may hold.
    Current,
}

/// A clause in the order it was written. The name `all` is `RESET ALL`.
#[derive(Clone, Debug)]
pub struct Config {
    pub name: String,
    pub value: Setting,
    /// The bytes of the whole clause.
    pub span: (usize, usize),
}

/// Each option that was written, with the byte where it starts.
#[derive(Clone, Default, Debug)]
pub struct Options {
    pub volatility: Option<(String, usize)>,
    pub strict: Option<(bool, usize)>,
    pub definer: Option<(bool, usize)>,
    pub leakproof: Option<(bool, usize)>,
    /// The word after PARALLEL.
    pub parallel: Option<(String, usize)>,
    pub cost: Option<(String, usize)>,
    pub rows: Option<(String, usize)>,
    pub config: Vec<Config>,
    /// The bytes of every option clause, for rewriting the statement.
    pub spans: Vec<(usize, usize)>,
}

fn once<T>(slot: &mut Option<(T, usize)>, value: T, at: usize) -> Result<()> {
    if slot.is_some() { return Err(SqlError::at("42601", "conflicting or redundant options".to_string(), at)); }
    *slot = Some((value, at));
    Ok(())
}

impl Options {
    /// The first option that a procedure can't have.
    pub fn function_only(&self) -> Option<usize> {
        [self.volatility.as_ref().map(|x| x.1), self.strict.map(|x| x.1), self.leakproof.map(|x| x.1),
            self.parallel.as_ref().map(|x| x.1), self.cost.as_ref().map(|x| x.1), self.rows.as_ref().map(|x| x.1)]
            .into_iter().flatten().min()
    }
}

impl Cursor<'_> {
    /// Read one option into `o`, if the next words are one. `alter` adds RESET.
    pub(super) fn option(&mut self, o: &mut Options, alter: bool) -> Result<bool> {
        let start = self.i;
        let at = self.at(start);
        match self.word(0) {
            "immutable" | "stable" | "volatile" => { let v = self.id()?; once(&mut o.volatility, v, at)?; }
            "strict" => { self.bump(); once(&mut o.strict, true, at)?; }
            "returns" | "called" => {
                let strict = self.eat("returns");
                if strict { self.need("null")?; } else { self.need("called")?; }
                self.need("on")?; self.need("null")?; self.need("input")?;
                once(&mut o.strict, strict, at)?;
            }
            "external" | "security" => {
                self.eat("external");
                self.need("security")?;
                let definer = self.eat("definer");
                if !definer { self.need("invoker")?; }
                once(&mut o.definer, definer, at)?;
            }
            "leakproof" => { self.bump(); once(&mut o.leakproof, true, at)?; }
            "not" => { self.bump(); self.need("leakproof")?; once(&mut o.leakproof, false, at)?; }
            "parallel" => { self.bump(); let v = self.id()?; once(&mut o.parallel, v, at)?; }
            word @ ("cost" | "rows") => {
                let cost = word == "cost";
                self.bump();
                let negative = self.eat("-");
                let K::Number(n) = self.kind() else { return Err(self.bad()); };
                let v = if negative { format!("-{}", n) } else { n.clone() };
                self.bump();
                once(if cost { &mut o.cost } else { &mut o.rows }, v, at)?;
            }
            "set" => { let c = self.set_clause()?; o.config.push(c); }
            "reset" if alter => {
                self.bump();
                let mut name = self.id()?.to_ascii_lowercase();
                while self.eat(".") { name = format!("{}.{}", name, self.id()?.to_ascii_lowercase()); }
                if name == "time" { self.need("zone")?; name = "timezone".to_string(); }
                o.config.push(Config { name, value: Setting::Default, span: (at, self.end_of(self.i.saturating_sub(1))) });
            }
            _ => return Ok(false),
        }
        o.spans.push((at, self.end_of(self.i.saturating_sub(1))));
        Ok(true)
    }

    /// Where the clause ends decides nothing about its meaning: the SQL
    /// parser reads the text as the SET statement that it is.
    fn set_clause(&mut self) -> Result<Config> {
        let start = self.i;
        self.need("set")?;
        if self.word(0) == "time" && self.word(1) == "zone" {
            self.bump(); self.bump();
            if !self.eat("-") { self.eat("+"); }
            self.bump();
        } else {
            let mut name = self.id()?.to_ascii_lowercase();
            while self.eat(".") { name = format!("{}.{}", name, self.id()?.to_ascii_lowercase()); }
            if self.eat("from") {
                self.need("current")?;
                return Ok(Config { name, value: Setting::Current, span: (self.at(start), self.end_of(self.i.saturating_sub(1))) });
            }
            if !self.eat("=") { self.need("to")?; }
            loop {
                if !self.eat("-") { self.eat("+"); }
                if matches!(self.kind(), K::Eof) { return Err(self.bad()); }
                self.bump();
                if !self.eat(",") { break; }
            }
        }
        let span = (self.at(start), self.end_of(self.i.saturating_sub(1)));
        let text = self.src.get(span.0..span.1).unwrap_or("");
        match sql::parse(text).map_err(|mut e| { e.position = e.position.map(|p| p.saturating_add(span.0)); e })?.pop() {
            Some(sql::Statement::Setting { name, value, .. }) => Ok(Config {
                name, value: value.map_or(Setting::Default, Setting::Set), span }),
            _ => Err(self.bad()),
        }
    }
}
