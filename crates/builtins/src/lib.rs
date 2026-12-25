//! PostgreSQL scalar semantics independent of the expression and storage layers.
use sqlbase::SqlError;

pub mod numbers;
pub mod math;
pub mod bytea;
pub mod encoding;
pub mod bits;
pub mod hstore;
pub mod money;
pub mod geo;
pub mod hash;
pub mod uuid;
pub mod text;
pub mod escape;
pub mod aes;
pub mod trgm;
pub mod dmetaphone;
pub mod fuzzy;
pub mod unaccent;
pub mod crypt;

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod tests;

pub type Result<T> = std::result::Result<T, SqlError>;
const MAX: usize = 1_073_741_819;

fn error(code: &'static str, message: &str) -> SqlError {
    SqlError::new(code, message.to_string())
}

fn check(n: usize) -> Result<()> {
    if n > MAX { return Err(error("54000", "requested length too large")); }
    Ok(())
}

fn substring_error() -> SqlError {
    error("22011", "negative substring length not allowed")
}

/// Both bytea and text use 1-based positions. Negative lengths can repeat a prefix.
fn overlay_bounds(start: i32, len: i32) -> Result<(usize, usize)> {
    if start <= 0 { return Err(substring_error()); }
    let end = start.checked_add(len).ok_or_else(|| error("22003", "integer out of range"))?;
    Ok(((start - 1) as usize, (end.max(1) - 1) as usize))
}
