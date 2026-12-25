//! SQL text to syntax trees: a lexer and parser that follow PostgreSQL's grammar for the
//! statements rattleDB supports.

pub mod ast;
pub mod conforming;
pub mod lexer;
mod parser;

pub use ast::*;
/// The storage parameter as which a table's `USING` clause is passed on; no
/// written parameter can have this name.
pub const ACCESS_METHOD: &str = "\0access method";
/// Before the name of a call whose own name starts with `#`. Such a name was
/// written by a client, and is not one of the parser's own for its syntax.
pub const WRITTEN: char = '\u{1}';
pub use parser::{parse, parse_in, parse_located, parse_place, parse_stored, parse_type, MAX_HEIGHT, MAX_NESTING};
pub use parser::{rule_command, RuleCommand, RuleDef, RuleEvent};
