//! The system columns `ctid`, `xmin`, `cmin`, `xmax`, `cmax` and `tableoid`: hidden
//! slots after a table's own columns. A statement whose text names none of
//! them gets no slots, so it pays nothing for them.

use super::*;
use join::{Scope,Slot};

/// Names, types and the wire type where it differs, in attribute order -1, -2, ...
const COLUMNS: [(&str, Type, Option<u32>); 6] = [
    ("ctid",Type::Tid,None),("xmin",Type::Xid,None),("cmin",Type::Xid,Some(29)),
    ("xmax",Type::Xid,None),("cmax",Type::Xid,Some(29)),("tableoid",Type::Int8,Some(26))];

pub(crate) fn is_name(name: &str) -> bool { COLUMNS.iter().any(|c| c.0 == name) }

/// No table may have a column of its own with one of these names.
pub(crate) fn reserved(name: &str) -> Result<(),SqlError> {
    if !is_name(name) { return Ok(()); }
    Err(SqlError::new(codes::DUPLICATE_COLUMN,
        format!("column name \"{}\" conflicts with a system column name",name)))
}

/// Whether rows of `table` carry the slots, for a reference that asks `uses`.
/// Views have no system columns.
pub(crate) fn carried(table: &Table, uses: u8) -> bool {
    uses != 0 && table.view.as_ref().map_or(true,|v| v.materialized)
}

pub(crate) fn slots(table: u32, alias: &str) -> Vec<Slot> {
    COLUMNS.iter().zip([-1i16,-2,-3,-4,-5,-6]).map(move |(&(name,ty,wire),number)| Slot {
        wire, name: name.to_string(), table: alias.to_string(), ty, typmod: -1, origin: Some((table,number)),
    }).collect()
}

fn system(slot: &Slot) -> bool { slot.origin.map_or(false,|o| o.1 < 0) }

/// The slot of a system column that no ordinary column of the name hid,
/// looking outward one query level at a time.
pub(crate) fn find(scope: &Scope, table: Option<&str>, name: &str, at: usize) -> Result<Option<usize>,SqlError> {
    let mut level = Some(scope);
    let mut offset = 0usize;
    while let Some(scope) = level {
        let own = scope.columns.len().saturating_sub(scope.outer.as_ref().map_or(0,|o| o.columns.len()));
        let mut found = None;
        for (i,c) in scope.columns.iter().take(own).enumerate() {
            if !system(c) || c.name != name || table.map_or(false,|t| t != c.table) { continue; }
            if found.is_some() {
                return Err(SqlError::at(codes::AMBIGUOUS_COLUMN,
                    format!("column reference \"{}\" is ambiguous",name),at));
            }
            found = Some(i);
        }
        if let Some(i) = found { return Ok(Some(offset.saturating_add(i))); }
        offset = offset.saturating_add(own);
        level = scope.outer.as_deref();
    }
    Ok(None)
}

/// PostgreSQL counts line pointers from one.
fn address(tid: store::Tid) -> Value { Value::Tid(tid.0,tid.1.saturating_add(1)) }

fn push(row: &mut Row, table: &Table, address: Value, xmin: u32, xmax: u32) {
    row.extend([address,Value::Xid(xmin),Value::Xid(0),Value::Xid(xmax),Value::Xid(0),Value::Int8(i64::from(table.oid))]);
}

/// The slots of a row that has no stored identity, such as a transition row.
pub(crate) fn absent(row: &mut Row) { row.extend(std::iter::repeat(Value::Null).take(COLUMNS.len())); }

/// Catalog rows are computed: they are numbered as they come and count as frozen.
pub(crate) fn computed(table: &Table, rows: &mut [Row]) {
    for (n,row) in rows.iter_mut().enumerate() {
        push(row,table,address((0,u16::try_from(n).unwrap_or(u16::MAX))),2,0);
    }
}

/// Fill the slots of the stored row at `tid`, after its own columns.
pub(crate) fn extend(tx: &store::Txn, table: &Table, uses: u8, tid: store::Tid, row: &mut Row) -> Result<(),SqlError> {
    if !carried(table,uses) { return Ok(()); }
    if uses > 1 { tx.locator(table.oid,tid)?; }
    push(row,table,address(tid),tx.stamp(table.oid,tid)?,0);
    Ok(())
}

/// The slots RETURNING sees for a row this statement wrote at `tid`.
/// `deleted` holds the `xmin` of a removed row; `replaced` marks the row
/// that ON CONFLICT DO UPDATE made, whose `xmax` tells it from an insert.
pub(crate) fn written(tx: &store::Txn, table: &Table, uses: u8, tid: store::Tid, deleted: Option<u32>,
    replaced: bool, row: &mut Row) -> Result<(),SqlError> {
    if uses > 1 { tx.locator(table.oid,tid)?; }
    let xid = tx.row_xid()?;
    let xmax = if deleted.is_some() || replaced { xid } else { 0 };
    push(row,table,address(tid),deleted.unwrap_or(xid),xmax);
    Ok(())
}
