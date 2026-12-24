//! SQL text to syntax trees: a lexer and parser that follow PostgreSQL's grammar for the
//! statements rattleDB supports.

pub mod ast;
pub mod conforming;
pub mod lexer;
mod parser;

pub use ast::*;
pub use parser::{parse, parse_in, parse_place, parse_type, MAX_HEIGHT, MAX_NESTING};
pub use parser::{rule_command, RuleCommand, RuleDef, RuleEvent};
