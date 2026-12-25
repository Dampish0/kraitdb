//! rattleDB's page, file and heap layer. The engine supplies WAL append and flush.

pub mod page;
pub mod heap_page;
pub mod ops;
pub mod file;
pub mod buffer;
pub mod heap;
mod free_space;

pub use heap::{Append, Heap, LoggedOp, Tid};

pub use buffer::{BufferPool, ReadGuard, WalFlush, WriteGuard};

pub use file::DataFiles;

pub use page::{Page, PAGE_SIZE};
pub use ops::{PageOp, apply};
use types::SqlError;

fn corrupt() -> SqlError {
    SqlError::new("XX001", "invalid page or page operation".to_string())
}

fn internal() -> SqlError {
    SqlError::new("XX000", "inconsistent storage state".to_string())
}

#[cfg(test)]
fn scratch(name: &str) -> String {
    let root = std::env::var("TEST_TMPDIR").unwrap();
    assert!(!root.is_empty());
    format!("{}/{}", root, name)
}
