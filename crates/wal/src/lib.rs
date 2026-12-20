//! Write-ahead log for a single cluster. All paths name the data directory.
//! Append, transaction links and page LSNs use exclusive record ends.

mod control;
mod reader;
mod record;
mod recovery;
mod segment;
mod writer;

pub use control::Control;
pub use reader::Reader;
pub use record::{Kind, Record, MAX_RECORD};
pub use recovery::{checkpoint, checkpoint_and_prune, recover, recover_with_segment_size, RecoveryHandler, RecoveryReport};
pub use segment::DEFAULT_SEGMENT_SIZE;
pub use writer::Wal;

use types::SqlError;

/// Byte position. Zero is both the start of the log and the null transaction link.
pub type Lsn = u64;

fn io_error(error: std::io::Error) -> SqlError {
    SqlError::new("58030", format!("WAL I/O error: {}", error))
}

fn corrupt(message: &str) -> SqlError {
    SqlError::new("XX001", message.to_string())
}

fn invalid(message: &str) -> SqlError {
    SqlError::new("22023", message.to_string())
}

fn no_memory() -> SqlError {
    SqlError::new("53200", "out of memory for WAL".to_string())
}

fn advance(pos: Lsn, count: usize) -> Result<Lsn, SqlError> {
    pos.checked_add(count as u64).ok_or_else(|| corrupt("WAL position overflow"))
}

#[cfg(test)]
mod tests;
