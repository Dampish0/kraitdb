//! Check inherited half-open bounds and sibling links independently of search.

use std::collections::BTreeSet;
use types::SqlError;
use crate::{corrupt, internal, Btree};
use crate::node::{self, Plan};

struct Visit {
    block: u32,
    level: u8,
    low: Option<Vec<u8>>,
    high: Option<Vec<u8>>,
}

impl Btree {
    /// Verify the reachable tree in one stable, in-order depth-first walk, and
    /// that no page is both in it and free.
    /// Empty leaves retain their routing interval and both sibling links.
    pub fn check(&self) -> Result<(), SqlError> {
        let _lock = self.structure.write().map_err(|_| internal())?;
        let meta = self.meta()?;
        if meta.root == 0 {
            return Ok(());
        }
        let mut stack = vec![Visit {
            block: meta.root, level: meta.height - 1, low: None, high: None,
        }];
        let mut seen = BTreeSet::new();
        let mut last = 0;
        let mut next = 0;
        let mut previous: Option<Vec<u8>> = None;
        while let Some(v) = stack.pop() {
            if v.block == 0 || !seen.insert(v.block) {
                return Err(corrupt());
            }
            let node = self.read(&meta, v.block)?;
            if node.level != v.level {
                return Err(corrupt());
            }
            // Node::read already verified strict local order.
            for item in &node.items {
                if v.low.as_ref().map_or(false, |lo| item.key < *lo)
                    || v.high.as_ref().map_or(false, |hi| item.key >= *hi) {
                    return Err(corrupt());
                }
            }
            if v.level == 0 {
                if node.left != last || (last != 0 && next != v.block) {
                    return Err(corrupt());
                }
                if let Some(first) = node.items.first() {
                    if previous.as_ref().map_or(false, |k| *k >= first.key) {
                        return Err(corrupt());
                    }
                    previous = node.items.last().map(|item| item.key.clone());
                }
                last = v.block;
                next = node.right;
            } else {
                // An inner page may be down to its first child: pages of these
                // levels stay when the leaves below them go.
                let mut high = v.high;
                for item in node.items.into_iter().rev() {
                    stack.push(Visit {
                        block: item.child, level: v.level - 1, low: Some(item.key.clone()), high,
                    });
                    high = Some(item.key);
                }
                stack.push(Visit { block: node.first, level: v.level - 1, low: v.low, high });
            }
        }
        if next != 0 || last == 0 {
            return Err(corrupt());
        }
        if matches!(meta.pending, Some(Plan::Unlink(_))) {
            // The page to free is in neither place yet.
            return Ok(());
        }
        let mut free = meta.free;
        while free != 0 {
            if !seen.insert(free) {
                return Err(corrupt());
            }
            let g = self.pool.pin_read(self.rel, free)?;
            free = node::next_free(g.page()?)?;
        }
        Ok(())
    }
}
