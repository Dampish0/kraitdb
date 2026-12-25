//! Operator class parameters, `column opclass (name = value)`: which classes
//! take any, PostgreSQL's checks of them, and how an index keeps them. A
//! parameter is stored among the storage parameters under the name
//! `column:name`, which no storage parameter can have. None changes what an
//! index holds here; they are checked and reported.
use crate::methods::{Access, Class};
use types::SqlError;

#[derive(Clone, Copy)]
enum Kind { Whole(i64, i64), Real(f64, f64) }

fn accepted(class: &Class) -> &'static [(&'static str, Kind)] {
    match class.oid {
        // GiST tsvector_ops and gist_trgm_ops.
        10072 | 16101 | 16371 | 16373 => &[("siglen", Kind::Whole(1, 2024))],
        _ if class.method != 3580 => &[],
        _ if class.name.ends_with("_minmax_multi_ops") => &[("values_per_range", Kind::Whole(8, 256))],
        _ if class.name.ends_with("_bloom_ops") => &[("n_distinct_per_range", Kind::Real(-1.0, 2147483647.0)),
            ("false_positive_rate", Kind::Real(0.0001, 0.25))],
        _ => &[],
    }
}

fn invalid(message: String) -> SqlError { SqlError::new("22023", message) }

fn outside(name: &str, value: &str, lo: String, hi: String) -> SqlError {
    invalid(format!("value {} out of bounds for option \"{}\"", value, name))
        .with_detail(format!("Valid values are between \"{}\" and \"{}\".", lo, hi))
}

/// PostgreSQL's checks of the parameters written after `class`.
pub fn check(class: &Class, written: &[(String, String)]) -> Result<(), SqlError> {
    if written.is_empty() { return Ok(()); }
    let known = accepted(class);
    if known.is_empty() { return Err(invalid(format!("operator class {} has no options", class.name))); }
    let mut seen = Vec::new();
    for (name, value) in written {
        if seen.contains(&name) { return Err(invalid(format!("parameter \"{}\" specified more than once", name))); }
        seen.push(name);
        let Some(&(_, kind)) = known.iter().find(|k| k.0 == name.as_str()) else {
            return Err(invalid(format!("unrecognized parameter \"{}\"", name)));
        };
        match kind {
            Kind::Whole(lo, hi) => {
                let n = value.parse::<i64>().map_err(|_|
                    invalid(format!("invalid value for integer option \"{}\": {}", name, value)))?;
                if n < lo || n > hi { return Err(outside(name, value, lo.to_string(), hi.to_string())); }
            }
            Kind::Real(lo, hi) => {
                let n = value.parse::<f64>().ok().filter(|n| !n.is_nan()).ok_or_else(||
                    invalid(format!("invalid value for floating point option \"{}\": {}", name, value)))?;
                if n < lo || n > hi { return Err(outside(name, value, format!("{:.6}", lo), format!("{:.6}", hi))); }
            }
        }
    }
    Ok(())
}

/// The name a parameter of key column `column` is stored under.
pub fn stored_name(column: usize, name: &str) -> String { format!("{}:{}", column, name) }

impl Access {
    /// The `WITH (...)` parameters of the index itself.
    pub fn storage_options(&self) -> Vec<(String, String)> {
        self.options.iter().filter(|(name, _)| !name.contains(':')).cloned().collect()
    }

    /// The parameters of key column `column`'s class, in written order.
    pub fn class_options(&self, column: usize) -> Vec<(String, String)> {
        let prefix = stored_name(column, "");
        self.options.iter().filter_map(|(name, value)|
            name.strip_prefix(&prefix).map(|name| (name.to_string(), value.clone()))).collect()
    }
}
