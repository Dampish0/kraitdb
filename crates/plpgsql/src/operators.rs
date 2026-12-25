//! `CREATE`, `DROP` and `ALTER OPERATOR`. The engine gives the options their
//! meaning; this only reads them.
use super::*;
use ddl::{Alteration, Argument};
use parser::Cursor;
use sql::lexer::TokenKind as K;

#[derive(Default)]
pub struct OperatorDef {
    /// The schema, if written, before a NUL. Operator names are written the
    /// same way everywhere here.
    pub name: String,
    pub function: Option<String>,
    pub left: Option<Argument>,
    pub right: Option<Argument>,
    pub commutator: Option<String>,
    pub negator: Option<String>,
    pub restrict: Option<String>,
    pub join: Option<String>,
    pub hashes: bool,
    pub merges: bool,
    pub unknown: Vec<String>,
}

/// An operator's name and the types it takes, `None` for `NONE`.
pub type OperatorRef = (String, Option<Argument>, Option<Argument>);

pub enum OperatorChange {
    Owner(String),
    Schema(String),
    /// `SET (...)`: the options given.
    Set(Box<OperatorDef>),
}

impl Cursor<'_> {
    /// `[schema.]op`.
    fn operator_name(&mut self) -> Result<String> {
        let mut schema = None;
        if let K::Word { text, .. } = self.kind() {
            let text = text.clone();
            self.bump();
            self.need(".")?;
            schema = Some(text);
        }
        let op = match self.kind() {
            K::Op(s) if s != "=>" && s != ".." => s.clone(),
            _ => return Err(self.bad()),
        };
        self.bump();
        Ok(match schema { Some(s) => format!("{}\0{}", s, op), None => op })
    }

    /// An operator as an option's value: `op` or `OPERATOR(schema.op)`.
    fn operator_value(&mut self) -> Result<String> {
        if !self.eat("operator") { return self.operator_name(); }
        self.need("(")?;
        let name = self.operator_name()?;
        self.need(")")?;
        Ok(name)
    }

    pub(super) fn operand_type(&mut self) -> Result<Argument> {
        let setof = self.word(0) == "setof";
        if setof { return Err(err("42P13", "SETOF type not allowed for operator argument")); }
        let (ty, mut declared) = self.ty()?;
        declared.span = (0, 0);
        Ok(Argument { name: String::new(), ty, declared, mode: "in".to_string(), default: String::new(),
            bindings: Vec::new() })
    }

    fn operator_options(&mut self) -> Result<OperatorDef> {
        let mut d = OperatorDef::default();
        self.need("(")?;
        loop {
            let name = self.id()?;
            match name.as_str() {
                "function" | "procedure" => { self.need("=")?; d.function = Some(self.object()?); }
                "leftarg" => { self.need("=")?; d.left = Some(self.operand_type()?); }
                "rightarg" => { self.need("=")?; d.right = Some(self.operand_type()?); }
                "commutator" => { self.need("=")?; d.commutator = Some(self.operator_value()?); }
                "negator" => { self.need("=")?; d.negator = Some(self.operator_value()?); }
                "restrict" | "join" => {
                    self.need("=")?;
                    let value = if self.eat("none") { String::new() } else { self.object()? };
                    if name == "restrict" { d.restrict = Some(value); } else { d.join = Some(value); }
                }
                "hashes" | "merges" => {
                    let on = !self.eat("=")
                        || matches!(self.until(&[",", ")"]).to_ascii_lowercase().as_str(), "true" | "on" | "1" | "yes");
                    if name == "hashes" { d.hashes = on; } else { d.merges = on; }
                }
                _ => {
                    d.unknown.push(name);
                    if self.eat("=") { self.until(&[",", ")"]); }
                }
            }
            if !self.eat(",") { break; }
        }
        self.need(")")?;
        Ok(d)
    }

    /// The rest of `CREATE OPERATOR`.
    pub(super) fn create_operator(&mut self) -> Result<OperatorDef> {
        let name = self.operator_name()?;
        let mut d = self.operator_options()?;
        d.name = name;
        Ok(d)
    }

    /// `name (left, right)`.
    pub(super) fn operator_ref(&mut self) -> Result<OperatorRef> {
        let name = self.operator_name()?;
        self.need("(")?;
        let left = if self.eat("none") { None } else { Some(self.operand_type()?) };
        if self.word(0) == ")" {
            return Err(SqlError { hint: Some("Use NONE to denote the missing argument of a unary operator.".to_string()),
                ..err("42601", "missing argument") });
        }
        self.need(",")?;
        let right = if self.eat("none") { None } else { Some(self.operand_type()?) };
        self.need(")")?;
        Ok((name, left, right))
    }

    pub(super) fn alter_operator(&mut self) -> Result<(OperatorRef, OperatorChange)> {
        let target = self.operator_ref()?;
        let change = if self.eat("owner") {
            self.need("to")?;
            OperatorChange::Owner(self.id()?)
        } else {
            self.need("set")?;
            if self.eat("schema") { OperatorChange::Schema(self.id()?) }
            else { OperatorChange::Set(Box::new(self.operator_options()?)) }
        };
        Ok((target, change))
    }
}
