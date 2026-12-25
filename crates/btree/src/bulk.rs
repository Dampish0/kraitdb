//! Write a new tree from the leaves up. Publish the metapage last.

use types::{SqlError, Value};
use crate::{internal, invalid, key, Append, Btree, BtreeOp, Tid};
use crate::node::{separator, Item, Node, CAPACITY, MAX_HEIGHT};

/// Extreme physical keys suffice to compute shortest separators at every level.
struct Edge {
    block: u32,
    low: Vec<u8>,
    high: Vec<u8>,
}

impl Btree {
    /// Build an empty index from entries sorted by encoded key then TID.
    /// The leaf fillfactor defaults to 90. Inner pages use a 70% target.
    pub fn bulk_build(&self, entries: &[(Vec<Value>, Tid)], fillfactor: Option<u8>,
        append: &mut Append<'_>) -> Result<(), SqlError> {
        // Only a key without NULL can clash with another.
        let encoded = entries.iter().map(|(values, tid)| {
            Ok((self.spec.key(values)?, *tid, !values.iter().any(|v| v.is_null())))
        });
        self.load(encoded, fillfactor, append)
    }

    /// The same from keys as `range` gives them, for a rewrite that moves
    /// the rows of an index that exists. Its keys were checked when they were
    /// first inserted, so equal keys are accepted.
    pub fn rebuild(&self, entries: Vec<(Vec<u8>, Tid)>, append: &mut Append<'_>) -> Result<(), SqlError> {
        self.load(entries.into_iter().map(|(key, tid)| Ok((key, tid, false))), None, append)
    }

    fn load<I>(&self, entries: I, fillfactor: Option<u8>, append: &mut Append<'_>) -> Result<(), SqlError>
    where I: Iterator<Item = Result<(Vec<u8>, Tid, bool), SqlError>> {
        let factor = fillfactor.unwrap_or(90);
        if factor < 10 || factor > 100 {
            return Err(invalid("btree fillfactor must be between 10 and 100"));
        }
        let lock = self.structure.write().map_err(|_| internal())?;
        let mut meta = self.meta()?;
        if meta.root != 0 && (meta.height != 1 || meta.pending.is_some()
            || !self.read(&meta, meta.root)?.items.is_empty()) {
            return Err(invalid("bulk build requires an empty index"));
        }
        self.reserve_meta()?;
        let target = CAPACITY * factor as usize / 100;
        let mut level = Vec::new();
        let mut block = self.allocate()?;
        let mut node = Node::empty(0, 0);
        let mut used = 0;
        for entry in entries {
            let (logical, tid, alone) = entry?;
            let k = key::physical(logical, tid);
            if let Some(prev) = node.items.last() {
                if self.spec.unique && alone && key::unpack(&prev.key)?.0 == key::unpack(&k)?.0 {
                    return Err(SqlError::new("23505", format!(
                        "could not create unique index \"{}\"", self.spec.name)));
                }
                if prev.key >= k {
                    return Err(invalid("bulk input must be strictly sorted by key and TID"));
                }
            }
            let item = Item { key: k, child: 0 };
            if used > 0 && used + item.size() > target {
                let next = self.allocate()?;
                node.right = next;
                level.push(self.store_leaf(block, &node, *lock, append)?);
                node = Node::empty(0, 0);
                node.left = block;
                block = next;
                used = 0;
            }
            used += item.size();
            node.items.push(item);
        }
        level.push(self.store_leaf(block, &node, *lock, append)?);
        meta.height = 1;
        while level.len() > 1 {
            if meta.height >= MAX_HEIGHT {
                return Err(SqlError::new("54000", "btree height limit exceeded".to_string()));
            }
            level = self.parents(level, meta.height, *lock, append)?;
            meta.height += 1;
        }
        meta.root = level.first().ok_or_else(internal)?.block;
        self.write(0, BtreeOp::InitMeta(meta.image()?), *lock, append)?;
        Ok(())
    }

    fn store_leaf(&self, block: u32, node: &Node, horizon: u64, append: &mut Append<'_>)
        -> Result<Edge, SqlError> {
        self.write(block, BtreeOp::InitLeaf(node.image()?), horizon, append)?;
        let low = node.items.first().map(|i| i.key.clone()).unwrap_or_default();
        let high = node.items.last().map(|i| i.key.clone()).unwrap_or_default();
        Ok(Edge { block, low, high })
    }

    fn parents(&self, children: Vec<Edge>, level: u8, horizon: u64, append: &mut Append<'_>)
        -> Result<Vec<Edge>, SqlError> {
        let mut parents = Vec::new();
        let mut iter = children.into_iter();
        let mut edge = iter.next().ok_or_else(internal)?;
        let mut node = Node::empty(level, edge.block);
        let mut used = 0;
        for child in iter {
            let item = Item { key: separator(&edge.high, &child.low)?, child: child.block };
            if used + item.size() > CAPACITY * 70 / 100 {
                edge.block = self.allocate()?;
                self.write(edge.block, BtreeOp::InitInner(node.image()?), horizon, append)?;
                parents.push(edge);
                edge = child;
                node = Node::empty(level, edge.block);
                used = 0;
            } else {
                used += item.size();
                node.items.push(item);
                edge.high = child.high;
            }
        }
        edge.block = self.allocate()?;
        self.write(edge.block, BtreeOp::InitInner(node.image()?), horizon, append)?;
        parents.push(edge);
        Ok(parents)
    }
}
