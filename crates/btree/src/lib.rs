//! Disk indexes on storage's exclusive pins. See docs/btree.md for recovery.

mod key;
mod suffix;
mod node;
mod ops;
mod tree;
mod scan;
mod bulk;
mod unlink;
mod verify;

#[cfg(test)]
mod tests;

pub use key::{Column, Spec, encode};
pub use ops::{BtreeOp, apply};
pub use tree::{Append, Bound, Btree, Direction, InsertResult};
pub use unlink::Swept;
pub use storage::Tid;
use types::SqlError;

fn corrupt() -> SqlError {
    SqlError::new("XX001", "invalid btree page or operation".to_string())
}

fn invalid(message: &str) -> SqlError {
    SqlError::new("22023", message.to_string())
}

fn internal() -> SqlError {
    SqlError::new("XX000", "inconsistent btree state".to_string())
}
