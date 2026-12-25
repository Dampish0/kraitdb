//! `CREATE CAST` and `DROP CAST`. The engine gives them their meaning; this
//! only reads them.
use super::*;
use ddl::Argument;
use parser::Cursor;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CastMethod { Function, Binary, Inout }

pub struct CastDef {
    pub source: Argument,
    pub target: Argument,
    pub method: CastMethod,
    /// The function's name and, if written, its argument types.
    pub function: Option<(String, Option<Vec<Argument>>)>,
    /// `e`, `a` for `AS ASSIGNMENT` or `i` for `AS IMPLICIT`.
    pub context: char,
}

impl Cursor<'_> {
    /// `(source AS target)`.
    pub(super) fn cast_types(&mut self) -> Result<(Argument, Argument)> {
        self.need("(")?;
        let source = self.operand_type()?;
        self.need("as")?;
        let target = self.operand_type()?;
        self.need(")")?;
        Ok((source, target))
    }

    /// The rest of `CREATE CAST`.
    pub(super) fn create_cast(&mut self) -> Result<CastDef> {
        let (source, target) = self.cast_types()?;
        let mut function = None;
        let method = if self.eat("without") {
            self.need("function")?;
            CastMethod::Binary
        } else {
            self.need("with")?;
            if self.eat("inout") {
                CastMethod::Inout
            } else {
                self.need("function")?;
                let name = self.object()?;
                let args = if self.word(0) == "(" { Some(self.arguments()?) } else { None };
                function = Some((name, args));
                CastMethod::Function
            }
        };
        let context = if !self.eat("as") { 'e' }
            else if self.eat("assignment") { 'a' }
            else { self.need("implicit")?; 'i' };
        Ok(CastDef { source, target, method, function, context })
    }
}
