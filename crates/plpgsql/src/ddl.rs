//! Parse catalog utilities from their original text. The same grammar reads
//! stored definitions during recovery and freshly submitted DDL.
use super::*;
use parser::Cursor;
use sql::lexer::TokenKind as K;

pub enum Utility {
    Create(Routine),
    /// `DROP FUNCTION` (`Some(false)`), `PROCEDURE` (`Some(true)`) or
    /// `ROUTINE`: IF EXISTS, each name with its argument list, CASCADE.
    Drop(Option<bool>, bool, Vec<(String, Option<Vec<Argument>>)>, bool),
    Do(String),
    Trigger(Trigger),
    DropTrigger(bool, String, String),
    Enable(String, String, bool),
    Owner(bool,String,Vec<Argument>,String),
}

#[derive(Clone)]
pub struct Argument {
    pub name: String,
    pub ty: Type,
    pub mode: String,
    pub default: String,
    pub bindings: Vec<u32>,
}

#[derive(Default, Clone)]
pub struct Routine {
    pub named_result: String,
    pub schema: u32,
    pub table_result: bool,
    pub sql_body: bool,
    pub body_bindings: Vec<Vec<u32>>,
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
    pub path: Option<String>,
    pub volatility: String,
}

#[derive(Clone, Default)]
pub struct Trigger {
    pub table_oid: u32,
    pub function_oid: u32,
    pub name: String,
    pub table: String,
    pub before: bool,
    pub instead: bool,
    pub row: bool,
    pub events: Vec<String>,
    pub columns: Vec<String>,
    pub condition: String,
    pub condition_at: usize,
    pub bindings: Vec<u32>,
    pub function: String,
    pub args: Vec<String>,
    pub enabled: bool,
    pub replace: bool,
}

impl Cursor<'_> {
    pub fn object(&mut self) -> Result<String> {
        let n = self.id()?;
        if !self.eat(".") { return Ok(n); }
        Ok(format!("{}\0{}",n,self.id()?))
    }

    fn ty(&mut self) -> Result<Type> {
        // Find the end of the type, then let SQL resolve spellings,
        // float precision and array dimensions exactly as for locals.
        let start = self.i;
        let mut base = self.id()?;
        if self.eat(".") { base = self.id()?; }
        if base == "double" { self.need("precision")?; }
        if matches!(base.as_str(),"character" | "char") { self.eat("varying"); }
        if self.eat("(") { self.until(&[")"]); self.need(")")?; }
        if matches!(base.as_str(), "time" | "timestamp") && matches!(self.word(0), "with" | "without") {
            self.bump();
            self.need("time")?;
            self.need("zone")?;
        }
        self.eat("array");
        while self.eat("[") {
            if matches!(self.kind(),K::Number(_)) { self.bump(); }
            self.need("]")?;
        }
        // PostgreSQL discards typmods in routine signatures.
        let name = sql::parse_type(&self.part(start,self.i))?.name;
        types::lookup_type(if name == "refcursor" { "text" } else { &name })?.ok_or_else(|| err("42704", &format!("type \"{}\" does not exist", name)))
    }

    pub fn arguments(&mut self) -> Result<Vec<Argument>> {
        self.need("(")?;
        let mut args = Vec::new();
        if self.eat(")") { return Ok(args); }
        loop {
            let mode = if matches!(self.word(0), "in" | "out" | "inout" | "variadic") { self.id()? }
                else { "in".to_string() };
            let name = if matches!(self.word(1), "," | ")" | "(" | "=" | "default" | "." | "precision" | "varying" | "with" | "without" | "array" | "[") {
                String::new()
            } else { self.id()? };
            let ty = self.ty()?;
            if mode == "variadic" && ty.element().is_none() {
                return Err(err("42P13", "VARIADIC parameter must be an array"));
            }
            if mode != "out" && args.iter().any(|a: &Argument| a.mode == "variadic") {
                return Err(err("42P13", "VARIADIC parameter must be the last input parameter"));
            }
            let default = if self.eat("default") || self.eat("=") { self.expr(&[",",")"])? } else { String::new() };
            args.push(Argument { name, ty, mode, default, bindings:Vec::new() });
            if !self.eat(",") { break; }
        }
        self.need(")")?;
        Ok(args)
    }

    fn routine(&mut self, procedure: bool, replace: bool) -> Result<Routine> {
        let mut f = Routine { name: self.object()?, args: self.arguments()?, procedure, replace,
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
                f.table_result = true;
                f.set = true;
                for a in self.arguments()? { f.outputs.push((a.name, a.ty)); }
            } else if self.eat("trigger") { f.trigger = true; }
            else if !self.eat("void") && !self.eat("record") {
                let start = self.i;
                let t = match self.ty() {
                    Ok(t) => t,
                    Err(e) if e.code == "42704" && f.outputs.is_empty() => {
                        f.named_result = self.part(start,self.i);
                        Type::Unknown
                    }
                    Err(e) => return Err(e),
                };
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
                "set" => {
                    self.bump();
                    self.need("search_path")?;
                    if !self.eat("=") { self.need("to")?; }
                    let mut path = Vec::new();
                    loop {
                        let name = if matches!(self.kind(),sql::lexer::TokenKind::String(_)) { self.string()? } else { self.id()? };
                        path.push(format!("\"{}\"",name.replace('"',"\"\"")));
                        if !self.eat(",") { break; }
                    }
                    f.path = Some(path.join(", "));
                }
                "security" => { self.bump(); f.definer = self.eat("definer"); if !f.definer { self.need("invoker")?; } }
                "parallel" | "cost" | "rows" => { self.bump(); if self.word(0) == "" { return Err(self.bad()); } self.bump(); }
                "not" => { self.bump(); self.need("leakproof")?; }
                "leakproof" => self.bump(),
                "return" => {
                    f.sql_body = true;
                    if f.language.is_empty() { f.language = "sql".to_string(); }
                    self.bump();
                    f.body = format!("SELECT {}", self.expr(&[])?);
                }
                "begin" => {
                    f.sql_body = true;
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
        if !t.before && self.eat("instead") {
            self.need("of")?;
            t.instead = true;
            t.before = true;
        } else if !t.before { self.need("after")?; }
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
        if t.instead && !t.row { return Err(err("0A000","INSTEAD OF triggers must be FOR EACH ROW")); }
        if t.row && t.events.iter().any(|e| e == "TRUNCATE") {
            return Err(err("0A000", "TRUNCATE FOR EACH ROW triggers are not supported"));
        }
        if self.eat("when") {
            self.need("(")?;
            t.condition_at = self.at(self.i);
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
        if matches!(p.word(0),"function"|"procedure") {
            let procedure = p.eat("procedure");
            if !procedure { p.need("function")?; }
            let name = p.object()?;
            let args = p.arguments()?;
            p.need("owner")?;
            p.need("to")?;
            Utility::Owner(procedure,name,args,p.id()?)
        } else {
            p.need("table")?;
            p.eat("only");
            let table = p.object()?;
            let enable = p.eat("enable");
            if !enable { p.need("disable")?; }
            p.need("trigger")?;
            Utility::Enable(table, p.id()?, enable)
        }
    } else {
        let create = p.eat("create");
        if !create { p.need("drop")?; }
        let replace = create && p.eat("or");
        if replace { p.need("replace")?; }
        let trigger = p.eat("trigger");
        let procedure = !trigger && p.eat("procedure");
        let routine = !create && !trigger && !procedure && p.eat("routine");
        if !trigger && !procedure && !routine { p.need("function")?; }
        if create {
            if trigger { Utility::Trigger(p.trigger(replace)?) }
            else { Utility::Create(p.routine(procedure, replace)?) }
        } else {
            let missing = p.eat("if");
            if missing { p.need("exists")?; }
            let mut targets = Vec::new();
            let mut table = String::new();
            loop {
                let name = p.object()?;
                if trigger { p.need("on")?; table = p.object()?; }
                let args = if p.word(0) == "(" { Some(p.arguments()?) } else { None };
                targets.push((name, args));
                if trigger || !p.eat(",") { break; }
            }
            let cascade = p.eat("cascade");
            if !cascade { p.eat("restrict"); }
            if trigger {
                let name = targets.pop().map(|(name, _)| name).unwrap_or_default();
                Utility::DropTrigger(missing, name, table)
            } else {
                let procedure = if routine { None } else { Some(procedure) };
                Utility::Drop(procedure, missing, targets, cascade)
            }
        }
    };
    p.need("")?;
    Ok(result)
}
