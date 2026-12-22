//! Which rows `ON DELETE` and `ON UPDATE` actions change, when other
//! transactions write at the same time.
//!
//! The parent row is locked by now, so that nobody can add a row that refers
//! to it: that takes a KEY SHARE lock. Rows that do refer to it can still be
//! changed or removed until they are locked here.
use super::*;
use partitions::Spot;

impl Engine {
    /// The rows of `t` whose `columns` are `key`, locked for an action that
    /// writes the columns `written`, or that deletes them.
    pub(super) fn referrers(&mut self,t:&Table,columns:&[String],key:&[Value],written:Option<&[String]>)
        -> Result<Vec<(Spot,Row)>,SqlError> {
        if !self.tx()?.private_writer() { return self.matches_key(t,columns,key,false); }
        // Rows that were added before the parent was locked are committed.
        self.renew()?;
        let fixed = self.settings.isolation() != "read committed" && self.settings.isolation() != "read uncommitted";
        if fixed {
            for ((oid,tid),_) in self.matches_key(t,columns,key,false)? {
                if !self.tx()?.sees_latest(oid,tid)? { return Err(locks::stale()); }
            }
        }
        let mut rows = Vec::new();
        for ((oid,tid),row) in self.matches_from(t,columns,key,false,false)? {
            self.check_cancel()?;
            let part = self.trigger_table(oid)?;
            let mode = match written { Some(names) if !unique(part,names)? => locks::NO_KEY,_ => locks::UPDATE };
            let Some((id,newer)) = self.tx()?.lock_row(oid,tid,mode,locks::WAIT,&part.name)? else { continue; };
            match newer {
                Some(now) => if constraints::same(&constraints::project(part,columns,&now)?,key)? { rows.push(((oid,id),now)); },
                None => rows.push(((oid,id),row)),
            }
        }
        // A row that changed before it was locked has its new place there.
        self.renew()?;
        Ok(rows)
    }
}

/// Whether one of the columns is part of a key that others may refer to.
fn unique(t:&Table,names:&[String]) -> Result<bool,SqlError> {
    let slots = constraints::slots(t,names)?;
    Ok(t.indexes.iter().any(|x| x.unique() && x.eligible() && slots.iter().any(|i| x.keys.contains(i))))
}
