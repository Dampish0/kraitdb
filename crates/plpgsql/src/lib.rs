//! Procedural control flow. SQL plans, transactions and cancellation belong
//! to the host. A dynamic query sees only its USING parameters.
mod parser;
mod run;
mod ddl;
mod options;
mod objects;
mod aggregates;
mod operators;
mod casts;
mod collations;
mod search;
pub use collations::{CollationChange, CollationCommand};
pub use search::{SearchChange, SearchCommand};
pub use casts::{CastDef, CastMethod};
mod events;
pub use events::{EventTriggerChange, EventTriggerDef};
mod errors;
pub use options::{Options, Config, Setting};
pub use objects::{LanguageDef, ObjectCommand, Target};
pub use operators::{OperatorChange, OperatorDef, OperatorRef};
pub use aggregates::{AggregateDef, AggregateRef, SUPPORT};
pub use ddl::{Alteration, polymorphic_name, parse_utility, Utility, Routine, Argument, Declared, TypePin, TYPE_PIN, type_end, Trigger, Expected};
pub use parser::{Cursor, parse, Program};
pub use run::execute;

use types::{SqlError, Type, Value};
type Result<T> = std::result::Result<T, SqlError>;

fn err(code: &'static str, message: &str) -> SqlError {
    SqlError::new(code, message.to_string())
}

/// A variable. One of a composite type or of `record` has `fields`; its
/// `value` is then NULL while the whole row is, and anything else otherwise.
#[derive(Clone, Debug)]
pub struct Var {
    pub domain: u32,
    pub name: String,
    pub ty: Type,
    pub value: Value,
    pub modifier: Option<usize>,
    pub fields: Option<Vec<Var>>,
    pub constant: bool,
    pub required: bool,
}

impl Var {
    pub fn new(name: &str, ty: Type, value: Value) -> Var {
        Var { domain:0,name: name.to_string(), ty, value, modifier: None, fields: None, constant: false, required: false }
    }

    pub fn modified(mut self, modifier: Option<usize>) -> Self {
        self.modifier = modifier;
        self
    }

    /// A variable of the row type `ty`, or of `record`, that is NULL.
    pub fn record(name: &str, ty: Type, fields: Vec<Var>) -> Var {
        let mut v = Var::new(name, ty, Value::Null);
        v.fields = Some(fields);
        v
    }

    /// Say whether the row is there.
    pub fn present(&mut self, yes: bool) {
        self.value = if yes { Value::Bool(true) } else { Value::Null };
    }

    /// The value as a whole.
    pub fn whole(&self) -> Value {
        let Some(fields) = &self.fields else { return self.value.clone(); };
        if self.value.is_null() { return Value::Null; }
        let oid = self.ty.oid();
        let names = if oid == 2249 { Some(fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>().into()) } else { None };
        Value::Record(oid, fields.iter().map(|f| (f.ty, f.value.clone())).collect(), names)
    }

    pub fn text(name: &str, value: &str) -> Var {
        Var::new(name, Type::Text, Value::Text(value.to_string()))
    }
}

#[derive(Default)]
pub struct Rows {
    pub columns: Vec<(String, Type)>,
    pub rows: Vec<Vec<Value>>,
    pub count: usize,
}

/// What a statement runs inside of, where that restricts COMMIT and ROLLBACK.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Nest {
    /// A block with exception handlers.
    Subtransaction,
    /// A loop over the rows of a query that writes.
    WritingLoop,
}

pub trait Spi {
    type Mark;
    /// `COMMIT` or `ROLLBACK`, and begin the next transaction. With `chain`
    /// it has the characteristics of the last one.
    fn turn(&mut self, _commit: bool, _chain: bool) -> Result<()> {
        Err(err("2D000", "invalid transaction termination"))
    }
    /// Run `CALL` or `DO`. Besides the row of output parameters, it returns
    /// the variable that each of them goes to.
    fn call(&mut self, sql: &str, vars: &[Var]) -> Result<(Rows, Vec<String>)>;
    /// Code enters or leaves `what`. Every entry is left, also on errors.
    fn nest(&mut self, _what: Nest, _enter: bool) {}
    /// A loop over the cursor `name` starts or ends. Until it ends, the
    /// cursor outlives the transaction.
    fn pin(&mut self, _name: &str, _on: bool) {}
    /// A loop over a query opens a cursor without a name. Only the number in
    /// the names of later ones shows it.
    fn portal(&mut self) {}
    /// Count rows that the function keeps against the statement's memory, and
    /// give back what that took once a loop has dropped them.
    fn hold(&mut self, _rows: &[Vec<Value>]) -> Result<usize> { Ok(0) }
    fn release(&mut self, _bytes: usize) {}
    fn query(&mut self, sql: &str, vars: &[Var], dynamic: bool) -> Result<Rows>;
    /// The value of the variable `base` once `path`, the text of its fields and
    /// subscripts, is assigned the expression `value`.
    fn place(&mut self, base: &str, path: &str, value: &str, vars: &[Var]) -> Result<Rows>;
    fn declare(&self, name: &str, spec: &str) -> Result<Var>;
    /// Assign a whole row to a variable that has fields.
    fn assign_row(&self, var: &mut Var, from: Type, value: &Value) -> Result<()>;
    /// The fields of a composite type, as variables that are NULL.
    fn fields(&self, ty: Type) -> Option<Vec<Var>>;
    /// Open a cursor over `sql`, in the server's namespace. `None` picks a name.
    fn open(&mut self, name: Option<&str>, sql: &str, vars: &[Var], dynamic: bool, scroll: Option<bool>) -> Result<String>;
    /// The rows passed by `direction`; `count` is how many, also for a move.
    fn fetch(&mut self, name: &str, direction: sql::FetchDirection, is_move: bool) -> Result<Rows>;
    fn close(&mut self, name: &str) -> Result<()>;
    fn domain(&self,id: u32,value: &Value) -> Result<()>;
    /// `value` as a variable of a built-in domain (`oid`, `name`, `reg*`)
    /// reads it, or `None` for any other domain.
    fn input(&self,id: u32,array: bool,value: &Value) -> Result<Option<Value>>;
    fn coerce(&self, value: &Value, from: Type, to: Type, modifier: Option<usize>) -> Result<Value>;
    fn format(&self, value: &Value) -> Option<String>;
    fn mark(&self) -> Result<Self::Mark>;
    fn rollback(&mut self, mark: Self::Mark) -> Result<()>;
    fn check(&self) -> Result<()>;
    fn notice(&mut self, severity: &'static str, error: SqlError);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blocks() {
        assert!(parse("DECLARE n int := 0; BEGIN FOR i IN 1..5 LOOP n := n+i; END LOOP; RETURN n; END").is_ok());
        assert!(parse("BEGIN LOOP END;").is_err());
        let nested = |n| format!("BEGIN {}NULL; {}END", "IF true THEN ".repeat(n), "END IF; ".repeat(n));
        assert!(parse(&nested(126)).is_ok());
        assert!(matches!(parse(&nested(127)), Err(e) if e.code == "54001"));
    }

    #[test]
    fn definitions() {
        assert!(matches!(parse_utility("CREATE FUNCTION f(x int default 1) RETURNS int RETURN x"),
            Ok(Utility::Create(f)) if f.language == "sql" && f.args.len() == 1 && f.body == "SELECT x"));
        assert!(parse_utility("DO $$ BEGIN NULL; END $$").is_ok());
    }
}
