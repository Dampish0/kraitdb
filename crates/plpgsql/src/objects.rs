//! Catalog commands on objects that PL/pgSQL's parser shares with routines,
//! because they name routines and types by signature: COMMENT ON and the
//! commands on aggregates.
use super::*;
use aggregates::{AggregateDef, AggregateRef};
use ddl::{Alteration, Argument};
use operators::{OperatorChange, OperatorDef, OperatorRef};
use casts::CastDef;
use collations::CollationCommand;
use search::SearchCommand;
use events::{EventTriggerChange, EventTriggerDef};
use parser::Cursor;

/// What `COMMENT ON` names. Relation names keep the schema before a NUL.
pub enum Target {
    /// `TABLE`, `VIEW`, `MATERIALIZED VIEW`, `SEQUENCE` or `INDEX`.
    Relation(&'static str, String),
    Column(String, String),
    Schema(String),
    /// Whether `DOMAIN` was written, and the type as it was written.
    Type(bool, String),
    Extension(String),
    Role(String),
    Database(String),
    /// A function (`Some(false)`), procedure (`Some(true)`) or routine.
    Routine(Option<bool>, String, Option<Vec<Argument>>),
    Trigger(String, String),
    Policy(String, String),
    /// A constraint, of a table or (with `true`) of a domain.
    Constraint(String, String, bool),
    Aggregate(String, Vec<Argument>),
    Operator(OperatorRef),
    Cast(Box<(Argument, Argument)>),
    Collation(String),
    SearchConfiguration(String),
    EventTrigger(String),
    Statistics(String),
    LargeObject(u32),
    Language(String),
    /// A kind that isn't stored here.
    Unsupported(String),
}

/// `CREATE LANGUAGE` with a HANDLER; names keep the schema before a NUL.
pub struct LanguageDef {
    pub replace: bool,
    pub trusted: bool,
    pub name: String,
    pub handler: String,
    pub inline: Option<String>,
    pub validator: Option<String>,
}

pub enum ObjectCommand {
    Comment(Target, Option<String>),
    CreateAggregate(Box<AggregateDef>),
    /// Whether `IF EXISTS` was written, the aggregates and whether `CASCADE` was.
    DropAggregate(bool, Vec<AggregateRef>, bool),
    AlterAggregate(AggregateRef, Alteration),
    CreateOperator(Box<OperatorDef>),
    /// Whether `IF EXISTS` was written, the operators and whether `CASCADE` was.
    DropOperator(bool, Vec<OperatorRef>, bool),
    AlterOperator(OperatorRef, OperatorChange),
    /// The name, whether the method is an index's, and the handler function.
    CreateAccessMethod(String, bool, String),
    /// Whether `IF EXISTS` was written, the name and whether `CASCADE` was.
    DropAccessMethod(bool, String, bool),
    CreateCast(Box<CastDef>),
    /// Whether `IF EXISTS` was written, and the source and target types.
    DropCast(bool, Box<(Argument, Argument)>),
    Collation(CollationCommand),
    Search(SearchCommand),
    CreateLanguage(Box<LanguageDef>),
    /// Whether `IF EXISTS` was written, and the names.
    DropLanguage(bool, Vec<String>),
    CreateEventTrigger(Box<EventTriggerDef>),
    AlterEventTrigger(String, EventTriggerChange),
    /// Whether `IF EXISTS` was written, the names and whether `CASCADE` was.
    DropEventTrigger(bool, Vec<String>, bool),
}

impl Cursor<'_> {
    fn comment_target(&mut self) -> Result<Target> {
        let kind = self.id()?;
        Ok(match kind.as_str() {
            "table" => Target::Relation("table", self.object()?),
            "view" => Target::Relation("view", self.object()?),
            "sequence" => Target::Relation("sequence", self.object()?),
            "index" => Target::Relation("index", self.object()?),
            "materialized" => { self.need("view")?; Target::Relation("materialized view", self.object()?) }
            "column" => {
                let mut parts = vec![self.id()?];
                while self.eat(".") { parts.push(self.id()?); }
                let column = parts.pop().unwrap_or_default();
                if parts.is_empty() { return Err(self.bad()); }
                Target::Column(parts.join("\0"), column)
            }
            "schema" => Target::Schema(self.id()?),
            "type" => Target::Type(false, self.expr(&["is"])?),
            "domain" => Target::Type(true, self.expr(&["is"])?),
            "extension" => Target::Extension(self.id()?),
            "role" => Target::Role(self.id()?),
            "database" => Target::Database(self.id()?),
            "function" | "procedure" | "routine" => {
                let procedure = match kind.as_str() { "function" => Some(false), "procedure" => Some(true), _ => None };
                let name = self.object()?;
                let args = if self.word(0) == "(" { Some(self.arguments()?) } else { None };
                Target::Routine(procedure, name, args)
            }
            "aggregate" => {
                let name = self.object()?;
                if self.word(0) != "(" { return Err(self.bad()); }
                Target::Aggregate(name, self.aggregate_arguments()?)
            }
            "operator" if !matches!(self.word(0), "class" | "family") => Target::Operator(self.operator_ref()?),
            "operator" => {
                self.until(&["is"]);
                Target::Unsupported("OPERATOR CLASS".to_string())
            }
            "cast" => Target::Cast(Box::new(self.cast_types()?)),
            "collation" => Target::Collation(self.object()?),
            "trigger" | "policy" => {
                let name = self.id()?;
                self.need("on")?;
                let table = self.object()?;
                if kind == "trigger" { Target::Trigger(name, table) } else { Target::Policy(name, table) }
            }
            "constraint" => {
                let name = self.id()?;
                self.need("on")?;
                let domain = self.eat("domain");
                Target::Constraint(name, self.object()?, domain)
            }
            "event" => {
                self.need("trigger")?;
                Target::EventTrigger(self.id()?)
            }
            "statistics" => Target::Statistics(self.object()?),
            "large" => {
                self.need("object")?;
                Target::LargeObject(self.large_object_id()?)
            }
            "text" if self.word(0) == "search" && self.word(1) == "configuration" => {
                self.need("search")?;
                self.need("configuration")?;
                Target::SearchConfiguration(self.object()?)
            }
            "language" => Target::Language(self.id()?),
            "procedural" => { self.need("language")?; Target::Language(self.id()?) }
            "access" | "conversion" | "foreign" | "publication" | "rule"
            | "server" | "subscription" | "tablespace" | "text" | "transform" => {
                self.until(&["is"]);
                Target::Unsupported(kind.to_ascii_uppercase())
            }
            _ => return Err(self.bad()),
        })
    }

    /// The catalog command at the cursor, if it is one of those parsed here.
    pub(super) fn object_command(&mut self) -> Result<Option<ObjectCommand>> {
        if self.eat("comment") {
            self.need("on")?;
            let target = self.comment_target()?;
            self.need("is")?;
            let value = if self.eat("null") { None } else { Some(self.string()?) };
            return Ok(Some(ObjectCommand::Comment(target, value)));
        }
        let replace = self.word(0) == "create" && self.word(1) == "or" && self.word(2) == "replace";
        let skip = if replace { 3 } else { 1 };
        let mut at = skip;
        while matches!(self.word(at), "trusted" | "procedural") { at = at.saturating_add(1); }
        if self.word(at) == "language" && matches!(self.word(0), "create" | "drop") {
            let create = self.word(0) == "create";
            let trusted = self.word(skip) == "trusted";
            for _ in 0..=at { self.bump(); }
            if create {
                let name = self.id()?;
                self.need("handler")?;
                let handler = self.object()?;
                let inline = if self.eat("inline") { Some(self.object()?) } else { None };
                let validator = if self.eat("validator") { Some(self.object()?) }
                    else { if self.eat("no") { self.need("validator")?; } None };
                return Ok(Some(ObjectCommand::CreateLanguage(Box::new(LanguageDef {
                    replace, trusted, name, handler, inline, validator }))));
            }
            let missing = self.eat("if");
            if missing { self.need("exists")?; }
            let mut names = vec![self.id()?];
            while self.eat(",") { names.push(self.id()?); }
            if !self.eat("cascade") { self.eat("restrict"); }
            return Ok(Some(ObjectCommand::DropLanguage(missing, names)));
        }
        if self.word(skip) == "cast" && matches!(self.word(0), "create" | "drop") {
            let create = self.word(0) == "create";
            for _ in 0..=skip { self.bump(); }
            if create { return Ok(Some(ObjectCommand::CreateCast(Box::new(self.create_cast()?)))); }
            let missing = self.eat("if");
            if missing { self.need("exists")?; }
            let types = self.cast_types()?;
            if !self.eat("cascade") { self.eat("restrict"); }
            return Ok(Some(ObjectCommand::DropCast(missing, Box::new(types))));
        }
        if self.word(skip) == "collation" && matches!(self.word(0), "create" | "drop" | "alter") {
            let verb = self.word(0).to_string();
            for _ in 0..=skip { self.bump(); }
            return Ok(Some(ObjectCommand::Collation(self.collation_command(&verb)?)));
        }
        if self.word(1) == "text" && self.word(2) == "search" && self.word(3) == "configuration"
            && matches!(self.word(0), "create" | "drop" | "alter") {
            let verb = self.word(0).to_string();
            for _ in 0..4 { self.bump(); }
            return Ok(Some(ObjectCommand::Search(self.search_command(&verb)?)));
        }
        if self.word(1) == "event" && self.word(2) == "trigger" && matches!(self.word(0), "create" | "drop" | "alter") {
            let verb = self.word(0).to_string();
            for _ in 0..3 { self.bump(); }
            return Ok(Some(match verb.as_str() {
                "create" => ObjectCommand::CreateEventTrigger(Box::new(self.create_event_trigger()?)),
                "drop" => {
                    let missing = self.eat("if");
                    if missing { self.need("exists")?; }
                    let mut names = vec![self.id()?];
                    while self.eat(",") { names.push(self.id()?); }
                    let cascade = self.eat("cascade");
                    if !cascade { self.eat("restrict"); }
                    ObjectCommand::DropEventTrigger(missing, names, cascade)
                }
                _ => {
                    let name = self.id()?;
                    ObjectCommand::AlterEventTrigger(name, self.alter_event_trigger()?)
                }
            }));
        }
        if self.word(1) == "access" && self.word(2) == "method" && matches!(self.word(0), "create" | "drop") {
            let create = self.word(0) == "create";
            for _ in 0..3 { self.bump(); }
            if create {
                let name = self.id()?;
                self.need("type")?;
                let index = self.eat("index");
                if !index { self.need("table")?; }
                self.need("handler")?;
                return Ok(Some(ObjectCommand::CreateAccessMethod(name, index, self.object()?)));
            }
            let missing = self.eat("if");
            if missing { self.need("exists")?; }
            let name = self.id()?;
            let cascade = self.eat("cascade");
            if !cascade { self.eat("restrict"); }
            return Ok(Some(ObjectCommand::DropAccessMethod(missing, name, cascade)));
        }
        let operator = self.word(skip) == "operator";
        if !operator && self.word(skip) != "aggregate" { return Ok(None); }
        let verb = self.word(0).to_string();
        if !matches!(verb.as_str(), "create" | "drop" | "alter") { return Ok(None); }
        for _ in 0..=skip { self.bump(); }
        if operator {
            if matches!(self.word(0), "class" | "family") {
                return Err(err("0A000", "operator classes and operator families are not supported"));
            }
            return Ok(Some(match verb.as_str() {
                "create" => ObjectCommand::CreateOperator(Box::new(self.create_operator()?)),
                "drop" => {
                    let missing = self.eat("if");
                    if missing { self.need("exists")?; }
                    let mut list = vec![self.operator_ref()?];
                    while self.eat(",") { list.push(self.operator_ref()?); }
                    let cascade = self.eat("cascade");
                    if !cascade { self.eat("restrict"); }
                    ObjectCommand::DropOperator(missing, list, cascade)
                }
                _ => {
                    let (target, change) = self.alter_operator()?;
                    ObjectCommand::AlterOperator(target, change)
                }
            }));
        }
        Ok(Some(match verb.as_str() {
            "create" => ObjectCommand::CreateAggregate(Box::new(self.create_aggregate(replace)?)),
            "drop" => {
                let missing = self.eat("if");
                if missing { self.need("exists")?; }
                let list = self.aggregate_list()?;
                let cascade = self.eat("cascade");
                if !cascade { self.eat("restrict"); }
                ObjectCommand::DropAggregate(missing, list, cascade)
            }
            _ => {
                let name = self.object()?;
                if self.word(0) != "(" { return Err(self.bad()); }
                let target = (name, self.aggregate_arguments()?);
                let action = if self.eat("rename") { self.need("to")?; Alteration::Rename(self.id()?) }
                    else if self.eat("owner") { self.need("to")?; Alteration::Owner(self.id()?) }
                    else { self.need("set")?; self.need("schema")?; Alteration::Schema(self.id()?) };
                ObjectCommand::AlterAggregate(target, action)
            }
        }))
    }
}
