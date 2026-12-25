//! `LOGGED` and `UNLOGGED` tables. An unlogged table's data is logged and
//! recovered like any other, which is safer than PostgreSQL; the flag only
//! changes what the catalogs show and which foreign keys are allowed.
use super::*;

/// How long a table's rows last in PostgreSQL: a foreign key may not point at
/// a table that lasts less long than its own.
fn lasting(t: &Table) -> u8 {
    if t.schema == temporary::TEMP { 0 } else if t.unlogged { 1 } else { 2 }
}

pub(super) fn reference_allowed(child: &Table, parent: &Table) -> Result<(), SqlError> {
    let refused = match lasting(child) {
        0 if lasting(parent) != 0 => "constraints on temporary tables may reference only temporary tables",
        1 if lasting(parent) == 0 => "constraints on unlogged tables may reference only permanent or unlogged tables",
        2 if lasting(parent) != 2 => "constraints on permanent tables may reference only permanent tables",
        _ => return Ok(()),
    };
    Err(SqlError::new("42P16", refused.to_string()))
}

impl Engine {
    /// `ALTER TABLE SET LOGGED` or `SET UNLOGGED`.
    pub(super) fn set_persistence(&self, t: &mut Table, unlogged: bool) -> Result<(), SqlError> {
        if t.schema == temporary::TEMP {
            return Err(SqlError::new("42P16", format!(
                "cannot change logged status of table \"{}\" because it is temporary", t.name)));
        }
        if t.unlogged == unlogged { return Ok(()); }
        let key = t.key();
        if unlogged {
            for (child, rule, _) in self.incoming(&key) {
                if child == key { continue; }
                let Some(other) = self.tables.get(&child).filter(|o| !o.unlogged) else { continue };
                return Err(SqlError::new("42P16", format!(
                    "could not change table \"{}\" to unlogged because it references logged table \"{}\"", t.name, other.name))
                    .with_constraint(self.space_name(other.schema), &other.name, &rule));
            }
        } else {
            for rule in &t.rules {
                let constraints::Test::Foreign(f) = &rule.test else { continue };
                if f.parent == key { continue; }
                let Some(other) = self.tables.get(&f.parent).filter(|o| o.unlogged) else { continue };
                return Err(SqlError::new("42P16", format!(
                    "could not change table \"{}\" to logged because it references unlogged table \"{}\"", t.name, other.name))
                    .with_constraint(self.space_name(t.schema), &t.name, &rule.name));
            }
        }
        t.unlogged = unlogged;
        Ok(())
    }
}
