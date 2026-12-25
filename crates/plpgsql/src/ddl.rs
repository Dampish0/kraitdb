//! Parse catalog utilities from their original text. The same grammar reads
//! stored definitions during recovery and freshly submitted DDL.
use super::*;
use options::Options;
use objects::ObjectCommand;
use parser::Cursor;
use sql::lexer::TokenKind as K;

pub enum Utility {
    Object(ObjectCommand),
    Create(Routine),
    /// `DROP FUNCTION` (`Some(false)`), `PROCEDURE` (`Some(true)`) or
    /// `ROUTINE`: IF EXISTS, each name with its argument list, CASCADE.
    Drop(Option<bool>, bool, Vec<(String, Option<Vec<Argument>>)>, bool),
    Do(String),
    Trigger(Trigger),
    DropTrigger(bool, String, String),
    /// The new `tgenabled` letter of the named triggers.
    Enable(String, String, u8),
    /// `ALTER TRIGGER name ON table RENAME TO new`.
    RenameTrigger(String, String, String),
    /// `ALTER FUNCTION` (`Some(false)`), `PROCEDURE` (`Some(true)`) or
    /// `ROUTINE`, with the argument list if one was written.
    Alter(Option<bool>, String, Option<Vec<Argument>>, Alteration),
}

pub enum Alteration {
    Owner(String),
    Rename(String),
    Schema(String),
    Options(Options),
}

#[derive(Clone)]
pub struct Argument {
    pub name: String,
    pub ty: Type,
    pub declared: Declared,
    pub mode: String,
    pub default: String,
    pub bindings: Vec<u32>,
}

const POLYMORPHIC: [(u32, &str); 11] = [
    (2283, "anyelement"), (2277, "anyarray"), (2776, "anynonarray"), (3500, "anyenum"), (3831, "anyrange"),
    (4537, "anymultirange"), (5077, "anycompatible"), (5078, "anycompatiblearray"),
    (5079, "anycompatiblenonarray"), (5080, "anycompatiblerange"), (4538, "anycompatiblemultirange"),
];

fn polymorphic_oid(name: &str) -> u32 {
    POLYMORPHIC.iter().find(|p| p.1 == name).map_or(0, |p| p.0)
}

pub fn polymorphic_name(oid: u32) -> &'static str {
    POLYMORPHIC.iter().find(|p| p.0 == oid).map_or("", |p| p.1)
}

/// What a type in a signature is beyond its value type. A built-in type
/// leaves all of it empty.
#[derive(Default, Clone, PartialEq)]
pub struct Declared {
    /// The OID of a polymorphic type, whose value type each call decides.
    pub poly: u32,
    /// The text of a user type that the engine still has to resolve.
    pub name: String,
    /// The domain whose base the value type is.
    pub domain: u32,
    /// An array of the type that was named.
    pub array: bool,
    /// The bytes of the statement that name the type.
    pub span: (usize, usize),
    /// Written as a [`TypePin`], which only a stored definition may hold.
    pub pinned: bool,
}

/// Starts the word that stands for a user type in a stored definition. It
/// holds the type's OID, so that renaming the type or moving it breaks
/// nothing, and for a domain its base type and modifier, which never change.
pub const TYPE_PIN: &str = sql::lexer::TYPE_PIN;

/// `#type:OID`, or `#type:OID:BASE:MODIFIER` for a domain. BASE is the OID of
/// a type, after `_` for an array of it. `[]` follows the word, not in it.
#[derive(Clone, Copy)]
pub struct TypePin {
    pub oid: u32,
    pub base: Option<(Type, Option<usize>)>,
}

impl TypePin {
    pub fn read(word: &str) -> Option<TypePin> {
        let mut parts = word.strip_prefix(TYPE_PIN)?.split(':');
        let oid = parts.next()?.parse().ok()?;
        let base = match parts.next() {
            None => None,
            Some(ty) => {
                let ty = match ty.strip_prefix('_') {
                    Some(n) => Type::scalar(n.parse().ok()?)?.array(),
                    None => Type::scalar(ty.parse().ok()?)?,
                };
                let modifier = parts.next()?;
                Some((ty, if modifier.is_empty() { None } else { Some(modifier.parse().ok()?) }))
            }
        };
        Some(TypePin { oid, base })
    }

    /// The quoted word.
    pub fn write(&self) -> String {
        let base = match self.base {
            None => String::new(),
            Some((ty, modifier)) => {
                let ty = match ty { Type::Array(n) => format!("_{}", n), t => t.oid().to_string() };
                format!(":{}:{}", ty, modifier.map(|n| n.to_string()).unwrap_or_default())
            }
        };
        format!("\"{}{}{}\"", TYPE_PIN, self.oid, base)
    }

    /// The value type, and the domain that goes with it.
    pub fn value(&self, array: bool) -> (Type, u32) {
        let (ty, domain) = match self.base {
            Some((ty, _)) => (ty, self.oid),
            None => (Type::Named(self.oid), 0),
        };
        (if array { ty.array() } else { ty }, domain)
    }
}

/// Where the type that starts at the byte `at` of `src` ends.
pub fn type_end(src: &str, at: usize) -> Result<usize> {
    let mut c = Cursor::new(src)?;
    c.seek(at);
    Ok(c.ty()?.1.span.1)
}

#[derive(Default, Clone)]
pub struct Routine {
    pub schema: u32,
    pub table_result: bool,
    pub sql_body: bool,
    pub body_bindings: Vec<Vec<u32>>,
    pub name: String,
    pub args: Vec<Argument>,
    pub outputs: Vec<(String, Type)>,
    /// One for each output.
    pub results: Vec<Declared>,
    pub procedure: bool,
    pub replace: bool,
    pub set: bool,
    pub trigger: bool,
    /// `RETURNS event_trigger`.
    pub event: bool,
    pub language: String,
    pub body: String,
    pub strict: bool,
    pub definer: bool,
    pub volatility: String,
    pub leakproof: bool,
    pub parallel: String,
    pub cost: Option<String>,
    pub rows: Option<String>,
    /// The settings that each call starts with, which the engine works out
    /// from the clauses in `options`.
    pub config: Vec<(String, String)>,
    pub options: Options,
    /// The stored statement, which ALTER rewrites.
    pub source: String,
    /// The bytes of the name, and where the option clauses start.
    pub name_span: (usize, usize),
    pub options_at: usize,
    /// The column definition list of the call that runs, for a function
    /// that returns `record`. It is never stored.
    pub columns: Vec<Expected>,
}

/// One column that the caller of a `record` function asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Expected {
    pub name: String,
    pub ty: Type,
    /// The type as the error that refuses a value writes it.
    pub shown: String,
    pub modifier: Option<usize>,
    pub domain: u32,
}

impl Routine {
    /// Take each attribute that was written.
    pub fn apply(&mut self, o: &Options) {
        if let Some((v, _)) = &o.volatility { self.volatility = v.clone(); }
        if let Some((v, _)) = o.strict { self.strict = v; }
        if let Some((v, _)) = o.definer { self.definer = v; }
        if let Some((v, _)) = o.leakproof { self.leakproof = v; }
        if let Some((v, _)) = &o.parallel { self.parallel = v.clone(); }
        if let Some((v, _)) = &o.cost { self.cost = Some(v.clone()); }
        if let Some((v, _)) = &o.rows { self.rows = Some(v.clone()); }
    }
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
    /// `pg_trigger.tgenabled`: `O`rigin, `D`isabled, `R`eplica or `A`lways.
    pub enabled: u8,
    pub replace: bool,
    /// The REFERENCING clause: whether NEW, whether TABLE, and the name.
    pub referencing: Vec<(bool,bool,String)>,
    /// CREATE CONSTRAINT TRIGGER.
    pub constraint: bool,
    /// None when it is not deferrable, else whether it starts out deferred.
    pub mode: Option<bool>,
    /// The table after FROM, or an empty name.
    pub from: String,
    pub from_oid: u32,
    pub oid: u32,
    /// The name of its constraint, or empty while that is the trigger's own.
    pub renamed: String,
}

impl Trigger {
    pub fn constraint_name(&self) -> &String { if self.renamed.is_empty() { &self.name } else { &self.renamed } }
}

impl Trigger {
    pub fn old_table(&self) -> Option<&str> { self.referencing.iter().find(|r| !r.0).map(|r| r.2.as_str()) }
    pub fn new_table(&self) -> Option<&str> { self.referencing.iter().find(|r| r.0).map(|r| r.2.as_str()) }
}

impl Cursor<'_> {
    pub fn object(&mut self) -> Result<String> {
        let n = self.id()?;
        if !self.eat(".") { return Ok(n); }
        Ok(format!("{}\0{}",n,self.id()?))
    }

    /// One type of a signature. A user type keeps its text for the engine to
    /// resolve, unless it's pinned already.
    pub(super) fn ty(&mut self) -> Result<(Type, Declared)> {
        // Find the end of the type, then let SQL resolve spellings,
        // float precision and array dimensions exactly as for locals.
        let start = self.i;
        let pin = match self.kind() {
            K::Word { text, quoted: true } => TypePin::read(text),
            _ => None,
        };
        let mut base = self.id()?;
        let qualified = self.eat(".");
        if qualified { base = self.id()?; }
        // `[schema.]table.column%TYPE`
        let mut parts = 1usize;
        if qualified {
            parts = 2;
            if self.eat(".") { base = self.id()?; parts = 3; }
        }
        if parts > 1 && self.eat("%") {
            self.need("type")?;
            let span = (self.at(start), self.end_of(self.i.saturating_sub(1)));
            return Ok((Type::Unknown, Declared { name: self.part(start, self.i), span, ..Declared::default() }));
        }
        if parts > 2 { return Err(self.bad()); }
        if base == "double" && !qualified { self.need("precision")?; }
        if matches!(base.as_str(),"character" | "char") { self.eat("varying"); }
        if self.eat("(") { self.until(&[")"]); self.need(")")?; }
        if matches!(base.as_str(), "time" | "timestamp") && matches!(self.word(0), "with" | "without") {
            self.bump();
            self.need("time")?;
            self.need("zone")?;
        }
        let mut array = self.eat("array");
        while self.eat("[") {
            if matches!(self.kind(),K::Number(_)) { self.bump(); }
            self.need("]")?;
            array = true;
        }
        let span = (self.at(start), self.end_of(self.i.saturating_sub(1)));
        if let Some(pin) = pin {
            let (ty, domain) = pin.value(array);
            return Ok((ty, Declared { domain, array, span, pinned: true, name: String::new(), poly: 0 }));
        }
        // PostgreSQL discards typmods in routine signatures.
        let text = self.part(start, self.i);
        let name = sql::parse_type(&text)?.name;
        let poly = polymorphic_oid(name.strip_prefix("pg_catalog.").unwrap_or(&name));
        if poly != 0 { return Ok((Type::Unknown, Declared { poly, ..Declared::default() })); }
        // `oid` and `name` are resolved by name, as a user's types are.
        let builtin = if name.contains('.') || matches!(name.trim_end_matches("[]"),"oid"|"name"|"_oid"|"_name") { None }
            else { types::lookup_type(if name == "refcursor" { "text" } else { &name })? };
        Ok(match builtin {
            Some(ty) => (ty, Declared::default()),
            None => (Type::Unknown, Declared { name: text, array, span, ..Declared::default() }),
        })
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
            let (ty, declared) = self.ty()?;
            if mode == "variadic" && declared.name.is_empty() && ty.element().is_none()
                && !matches!(declared.poly, 2277 | 5078) {
                return Err(err("42P13", "VARIADIC parameter must be an array"));
            }
            if mode != "out" && args.iter().any(|a: &Argument| a.mode == "variadic") {
                return Err(err("42P13", "VARIADIC parameter must be the last input parameter"));
            }
            let default = if self.eat("default") || self.eat("=") { self.expr(&[",",")"])? } else { String::new() };
            args.push(Argument { name, ty, declared, mode, default, bindings:Vec::new() });
            if !self.eat(",") { break; }
        }
        self.need(")").map_err(|mut e| { e.position = Some(self.at(self.i)); e })?;
        Ok(args)
    }

    fn routine(&mut self, procedure: bool, replace: bool) -> Result<Routine> {
        let start = self.i;
        let name = self.object()?;
        let name_span = (self.at(start), self.end_of(self.i.saturating_sub(1)));
        let mut f = Routine { name, name_span, args: self.arguments()?, procedure, replace,
            volatility: "volatile".to_string(), parallel: "unsafe".to_string(), ..Routine::default() };
        let mut optional = false;
        for a in &f.args {
            if a.mode != "in" && a.mode != "variadic" {
                f.outputs.push((a.name.clone(), a.ty));
                f.results.push(a.declared.clone());
            }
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
                for a in self.arguments()? {
                    f.outputs.push((a.name, a.ty));
                    f.results.push(a.declared);
                }
            } else if self.eat("trigger") { f.trigger = true; }
            else if self.eat("event_trigger") { f.event = true; }
            else if !procedure && self.eat("record") {
                // With OUT parameters `record` only repeats what they say.
                if f.outputs.is_empty() {
                    f.outputs.push((String::new(), Type::Named(2249)));
                    f.results.push(Declared::default());
                }
            } else if !self.eat("void") {
                let (t, declared) = self.ty()?;
                if f.outputs.is_empty() {
                    f.outputs.push((String::new(), t));
                    f.results.push(declared);
                } else if f.outputs.len() != 1 || f.outputs.first().map(|o| o.1) != Some(t)
                    || f.results.first().map_or(true, |o| o.array != declared.array || o.domain != declared.domain || o.poly != declared.poly) {
                    return Err(err("42P13", "function result type must be consistent with OUT parameters"));
                }
            }
        } else if !procedure && f.outputs.is_empty() { return Err(err("42P13", "function result type must be specified")); }
        f.options_at = self.at(self.i);
        let mut options = Options::default();
        while self.word(0) != "" {
            if self.option(&mut options, false)? { continue; }
            match self.word(0) {
                "as" => { self.bump(); f.body = self.string()?; }
                "language" => { self.bump(); f.language = self.name_or_string()?; }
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
        if procedure {
            if let Some(at) = options.function_only() {
                return Err(SqlError::at("42P13", "invalid attribute in procedure definition".to_string(), at));
            }
        }
        f.apply(&options);
        f.options = options;
        if !matches!(f.language.as_str(), "sql" | "plpgsql") {
            return Err(err("42704", &format!("language \"{}\" does not exist", f.language)));
        }
        Ok(f)
    }

    /// The attributes of a constraint trigger, in any order. Returns its mode.
    fn constraint_attributes(&mut self) -> Result<Option<bool>> {
        let (mut deferrable, mut deferred) = (None, None);
        let mut refused = None;
        loop {
            let at = self.at(self.i);
            let clash = |code, message| {
                let mut e = err(code, message);
                e.position = Some(at);
                e
            };
            let conflict = "conflicting constraint properties";
            let impossible = "constraint declared INITIALLY DEFERRED must be DEFERRABLE";
            if self.eat("not") {
                if self.eat("valid") { refused = refused.or(Some("NOT VALID")); continue; }
                self.need("deferrable")?;
                if deferred == Some(true) { return Err(clash("42601", impossible)); }
                if deferrable == Some(true) { return Err(clash("42601", conflict)); }
                deferrable = Some(false);
            } else if self.eat("deferrable") {
                if deferrable == Some(false) { return Err(clash("42601", conflict)); }
                deferrable = Some(true);
            } else if self.eat("initially") {
                let now = self.eat("deferred");
                if !now { self.need("immediate")?; }
                if now && deferrable == Some(false) { return Err(clash("42601", impossible)); }
                if deferred == Some(!now) { return Err(clash("42601", conflict)); }
                deferred = Some(now);
            } else if self.eat("no") {
                self.need("inherit")?;
                refused = refused.or(Some("NO INHERIT"));
            } else { break; }
        }
        if let Some(what) = refused {
            return Err(err("0A000", &format!("TRIGGER constraints cannot be marked {}", what)));
        }
        let deferred = deferred == Some(true);
        Ok(if deferred || deferrable == Some(true) { Some(deferred) } else { None })
    }

    fn trigger(&mut self, replace: bool, constraint: bool) -> Result<Trigger> {
        let mut t = Trigger { name: self.id()?, before: !constraint && self.eat("before"), enabled: b'O', replace, constraint, ..Trigger::default() };
        if !t.before && !constraint && self.eat("instead") {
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
        if constraint {
            if self.eat("from") { t.from = self.object()?; }
            t.mode = self.constraint_attributes()?;
            if self.word(0) != "for" || self.word(1) != "each" && self.word(1) != "row" { return Err(self.bad()); }
        } else if self.eat("referencing") {
            while t.referencing.is_empty() || matches!(self.word(0), "old" | "new") {
                let new = self.eat("new");
                if !new { self.need("old")?; }
                let table = self.eat("table");
                if !table { self.need("row")?; }
                self.eat("as");
                t.referencing.push((new, table, self.id()?));
            }
        }
        if self.eat("for") {
            self.eat("each");
            t.row = self.eat("row");
            if !t.row && constraint { return Err(self.bad()); }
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

impl Cursor<'_> {
    /// What follows the routine in ALTER: one change of its name, schema or
    /// owner, or any number of options.
    fn alteration(&mut self) -> Result<Alteration> {
        if self.eat("rename") { self.need("to")?; return Ok(Alteration::Rename(self.id()?)); }
        if self.eat("owner") { self.need("to")?; return Ok(Alteration::Owner(self.id()?)); }
        if self.word(0) == "set" && self.word(1) == "schema" {
            self.bump(); self.bump();
            return Ok(Alteration::Schema(self.id()?));
        }
        let mut options = Options::default();
        while self.option(&mut options, true)? {}
        if options.spans.is_empty() { return Err(self.bad()); }
        self.eat("restrict");
        Ok(Alteration::Options(options))
    }
}

pub fn parse_utility(src: &str) -> Result<Utility> {
    let mut p = Cursor::new(src)?;
    let result = if let Some(command) = p.object_command()? {
        Utility::Object(command)
    } else if p.eat("do") {
        let mut lang = "plpgsql".to_string();
        if p.eat("language") { lang = p.name_or_string()?; }
        let body = p.string()?;
        if p.eat("language") { lang = p.name_or_string()?; }
        if lang != "plpgsql" { return Err(err("0A000", "only plpgsql supports inline code execution")); }
        Utility::Do(body)
    } else if p.eat("alter") {
        if matches!(p.word(0),"function"|"procedure"|"routine") {
            let procedure = if p.eat("routine") { None } else {
                let procedure = p.eat("procedure");
                if !procedure { p.need("function")?; }
                Some(procedure)
            };
            let name = p.object()?;
            let args = if p.word(0) == "(" { Some(p.arguments()?) } else { None };
            let action = p.alteration()?;
            Utility::Alter(procedure, name, args, action)
        } else if p.eat("trigger") {
            let name = p.id()?;
            p.need("on")?;
            let table = p.object()?;
            p.need("rename")?;
            p.need("to")?;
            Utility::RenameTrigger(name, table, p.id()?)
        } else {
            p.need("table")?;
            p.eat("only");
            let table = p.object()?;
            let enable = p.eat("enable");
            if !enable { p.need("disable")?; }
            let fires = if !enable { b'D' } else if p.eat("replica") { b'R' } else if p.eat("always") { b'A' } else { b'O' };
            p.need("trigger")?;
            // ALL and USER are reserved words, and no trigger name follows REPLICA or ALWAYS.
            if matches!(fires, b'R' | b'A') && matches!(p.word(0), "all" | "user") { return Err(p.bad()); }
            Utility::Enable(table, p.id()?, fires)
        }
    } else {
        let create = p.eat("create");
        if !create { p.need("drop")?; }
        let replace = create && p.eat("or");
        if replace { p.need("replace")?; }
        let constraint = create && p.eat("constraint");
        if constraint && p.word(0) != "trigger" { return Err(p.bad()); }
        let trigger = p.eat("trigger");
        let procedure = !trigger && p.eat("procedure");
        let routine = !create && !trigger && !procedure && p.eat("routine");
        if !trigger && !procedure && !routine { p.need("function")?; }
        if create {
            if trigger {
                let t = p.trigger(replace, constraint)?;
                if replace && constraint { return Err(err("0A000", "CREATE OR REPLACE CONSTRAINT TRIGGER is not supported")); }
                Utility::Trigger(t)
            }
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
    p.need("").map_err(|mut e| { e.position = Some(p.at(p.i)); e })?;
    Ok(result)
}
