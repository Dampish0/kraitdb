//! Parse catalog utilities from their original text. The same grammar reads
//! stored definitions during recovery and freshly submitted DDL.
use super::*;
use parser::Cursor;
use sql::lexer::TokenKind as K;

pub enum Utility {
    Create(Routine),
    Drop(bool, bool, String, Option<Vec<Argument>>, bool),
    Do(String),
    Trigger(Trigger),
    DropTrigger(bool, String, String),
    Enable(String, String, bool),
}

#[derive(Clone)]
pub struct Argument {
    pub name: String,
    pub ty: Type,
    pub mode: String,
    pub default: String,
}

#[derive(Default, Clone)]
pub struct Routine {
    pub name: String,
    pub args: Vec<Argument>,
    pub outputs: Vec<(String, Type)>,
    pub procedure: bool,
    pub replace: bool,
    pub set: bool,
    pub trigger: bool,
    pub language: String,
    pub body: String,
    pub strict: bool,
    pub definer: bool,
    pub volatility: String,
}

#[derive(Clone, Default)]
pub struct Trigger {
    pub name: String,
    pub table: String,
    pub before: bool,
    pub row: bool,
    pub events: Vec<String>,
    pub columns: Vec<String>,
    pub condition: String,
    pub function: String,
    pub args: Vec<String>,
    pub enabled: bool,
    pub replace: bool,
}

impl Cursor<'_> {
    fn object(&mut self) -> Result<String> {
        let n = self.id()?;
        if !self.eat(".") { return Ok(n); }
        if n != "public" { return Err(err("3F000", &format!("schema \"{}\" does not exist", n))); }
        self.id()
    }

    fn ty(&mut self, variadic: bool) -> Result<Type> {
        let mut name = self.id()?;
        if name == "pg_catalog" && self.eat(".") { name = self.id()?; }
        if name == "dec" { name = "decimal".to_string(); }
        if name == "double" && self.eat("precision") { name.push_str(" precision"); }
        if name == "character" && self.eat("varying") { name.push_str(" varying"); }
        if self.eat("(") { self.until(&[")"]); self.need(")")?; }
        // PostgreSQL discards typmods in routine signatures. Only local
        // variables and table fields constrain precision on assignment.
        if matches!(name.as_str(), "time" | "timestamp") && matches!(self.word(0), "with" | "without") {
            if self.word(0) == "with" { name.push_str("tz"); }
            self.bump();
            self.need("time")?;
            self.need("zone")?;
        }
        if name == "text" && !variadic && self.eat("[") {
            self.need("]")?;
            name.push_str("[]");
        }
        types::lookup_type(&name)?.ok_or_else(|| err("42704", &format!("type \"{}\" does not exist", name)))
    }

    fn arguments(&mut self, dropping: bool) -> Result<Vec<Argument>> {
        self.need("(")?;
        let mut args = Vec::new();
        if self.eat(")") { return Ok(args); }
        loop {
            let mut mode = if matches!(self.word(0), "in" | "out" | "inout" | "variadic") { self.id()? }
                else { "in".to_string() };
            let name = if matches!(self.word(1), "," | ")" | "(" | "=" | "default" | "." | "precision" | "varying" | "with" | "without" | "[") {
                String::new()
            } else { self.id()? };
            let ty = self.ty(mode == "variadic")?;
            if self.eat("[") {
                self.need("]")?;
                if dropping { mode = "variadic".to_string(); }
                if mode != "variadic" { return Err(err("0A000", "arrays are not supported yet")); }
            } else if mode == "variadic" { return Err(err("42P13", "VARIADIC parameter must be an array")); }
            let default = if self.eat("default") || self.eat("=") { self.expr(&[",",")"])? } else { String::new() };
            args.push(Argument { name, ty, mode, default });
            if !self.eat(",") { break; }
        }
        self.need(")")?;
        Ok(args)
    }

    fn routine(&mut self, procedure: bool, replace: bool) -> Result<Routine> {
        let mut f = Routine { name: self.object()?, args: self.arguments(false)?, procedure, replace,
            volatility: "volatile".to_string(), ..Routine::default() };
        let mut optional = false;
        for a in &f.args {
            if a.mode != "in" && a.mode != "variadic" { f.outputs.push((a.name.clone(), a.ty)); }
            if a.mode == "out" { continue; }
            if optional && a.default.is_empty() {
                return Err(err("42P13", "input parameters after one with a default value must also have defaults"));
            }
            optional = !a.default.is_empty();
        }
        if self.eat("returns") {
            f.set = self.eat("setof");
            if self.eat("table") {
                f.set = true;
                for a in self.arguments(false)? { f.outputs.push((a.name, a.ty)); }
            } else if self.eat("trigger") { f.trigger = true; }
            else if !self.eat("void") && !self.eat("record") {
                let t = self.ty(false)?;
                if f.outputs.is_empty() { f.outputs.push((String::new(), t)); }
                else if f.outputs.len() != 1 || f.outputs.first().map(|o| o.1) != Some(t) {
                    return Err(err("42P13", "function result type must be consistent with OUT parameters"));
                }
            }
        } else if !procedure && f.outputs.is_empty() { return Err(err("42P13", "function result type must be specified")); }
        while self.word(0) != "" {
            match self.word(0) {
                "as" => { self.bump(); f.body = self.string()?; }
                "language" => { self.bump(); f.language = self.id()?; }
                "immutable" | "stable" | "volatile" => f.volatility = self.id()?,
                "strict" => { self.bump(); f.strict = true; }
                "returns" | "called" => {
                    f.strict = self.eat("returns");
                    if f.strict { self.need("null")?; } else { self.need("called")?; }
                    self.need("on")?; self.need("null")?; self.need("input")?;
                }
                "security" => { self.bump(); f.definer = self.eat("definer"); if !f.definer { self.need("invoker")?; } }
                "parallel" | "cost" | "rows" => { self.bump(); if self.word(0) == "" { return Err(self.bad()); } self.bump(); }
                "not" => { self.bump(); self.need("leakproof")?; }
                "leakproof" => self.bump(),
                "return" => {
                    if f.language.is_empty() { f.language = "sql".to_string(); }
                    self.bump();
                    f.body = format!("SELECT {}", self.expr(&[])?);
                }
                "begin" => {
                    if f.language.is_empty() { f.language = "sql".to_string(); }
                    self.bump(); self.need("atomic")?;
                    let start = self.i;
                    self.until(&[]);
                    let end = self.i.saturating_sub(1);
                    self.i = end;
                    self.need("end")?;
                    f.body = self.part(start, end);
                }
                _ => return Err(self.bad()),
            }
        }
        if !matches!(f.language.as_str(), "sql" | "plpgsql") {
            return Err(err("42704", &format!("language \"{}\" does not exist", f.language)));
        }
        Ok(f)
    }

    fn trigger(&mut self, replace: bool) -> Result<Trigger> {
        let mut t = Trigger { name: self.id()?, before: self.eat("before"), enabled: true, replace, ..Trigger::default() };
        if !t.before { self.need("after")?; }
        loop {
            if !matches!(self.word(0), "insert" | "update" | "delete" | "truncate") { return Err(self.bad()); }
            t.events.push(self.id()?.to_ascii_uppercase());
            if self.eat("of") {
                loop {
                    t.columns.push(self.id()?);
                    if !self.eat(",") { break; }
                }
            }
            if !self.eat("or") { break; }
        }
        self.need("on")?;
        t.table = self.object()?;
        if self.eat("for") {
            self.eat("each");
            t.row = self.eat("row");
            if !t.row { self.need("statement")?; }
        }
        if t.row && t.events.iter().any(|e| e == "TRUNCATE") {
            return Err(err("0A000", "TRUNCATE FOR EACH ROW triggers are not supported"));
        }
        if self.eat("when") {
            self.need("(")?;
            t.condition = self.expr(&[")"])?;
            self.need(")")?;
        }
        self.need("execute")?;
        if !self.eat("function") { self.need("procedure")?; }
        t.function = self.object()?;
        self.need("(")?;
        if !self.eat(")") {
            loop {
                t.args.push(match self.kind() {
                    K::String(_) => self.string()?,
                    K::Number(_) => self.expr(&[",",")"])?,
                    _ => self.id()?,
                });
                if !self.eat(",") { break; }
            }
            self.need(")")?;
        }
        Ok(t)
    }
}

pub fn parse_utility(src: &str) -> Result<Utility> {
    let mut p = Cursor::new(src)?;
    let result = if p.eat("do") {
        let mut lang = "plpgsql".to_string();
        if p.eat("language") { lang = p.id()?; }
        let body = p.string()?;
        if p.eat("language") { lang = p.id()?; }
        if lang != "plpgsql" { return Err(err("0A000", "only plpgsql supports inline code execution")); }
        Utility::Do(body)
    } else if p.eat("alter") {
        p.need("table")?;
        p.eat("only");
        let table = p.object()?;
        let enable = p.eat("enable");
        if !enable { p.need("disable")?; }
        p.need("trigger")?;
        Utility::Enable(table, p.id()?, enable)
    } else {
        let create = p.eat("create");
        if !create { p.need("drop")?; }
        let replace = create && p.eat("or");
        if replace { p.need("replace")?; }
        let trigger = p.eat("trigger");
        let procedure = !trigger && p.eat("procedure");
        if !trigger && !procedure { p.need("function")?; }
        if create {
            if trigger { Utility::Trigger(p.trigger(replace)?) }
            else { Utility::Create(p.routine(procedure, replace)?) }
        } else {
            let missing = p.eat("if");
            if missing { p.need("exists")?; }
            let name = p.object()?;
            let table = if trigger { p.need("on")?; p.object()? } else { String::new() };
            let args = if p.word(0) == "(" { Some(p.arguments(true)?) } else { None };
            let cascade = p.eat("cascade");
            if !cascade { p.eat("restrict"); }
            if trigger { Utility::DropTrigger(missing, name, table) }
            else { Utility::Drop(procedure, missing, name, args, cascade) }
        }
    };
    p.need("")?;
    Ok(result)
}
