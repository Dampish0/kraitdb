//! Give the leaves that deletions emptied back to the index. Only VACUUM
//! asks for it. See docs/btree.md "Pages used again".

use types::SqlError;
use crate::{corrupt, internal, Append, Btree, BtreeOp};
use crate::node::{Meta, Plan, Unlink};

/// What one step of a sweep did.
pub struct Swept {
    /// Leaves freed.
    pub freed: u32,
    /// Where to go on, None at the end of the index.
    pub next: Option<Vec<u8>>,
}

impl Btree {
    /// Free the empty leaves below one inner page: the first page, or the one
    /// for the key `from`, which an earlier step gave. An index with millions
    /// of rows takes many steps, and between them others can write to it.
    /// A page keeps its first child even when that is empty.
    pub fn sweep(&self, from: Option<&[u8]>, append: &mut Append<'_>) -> Result<Swept, SqlError> {
        let lock = self.structure.write().map_err(|_| internal())?;
        let mut meta = self.ready(*lock, append)?;
        let mut parent = meta.root;
        let mut next = None;
        for level in (0..meta.height).rev() {
            if level == 0 {
                // The root is a leaf.
                return Ok(Swept { freed: 0, next: None });
            }
            let mut node = self.read(&meta, parent)?;
            if node.level != level {
                return Err(corrupt());
            }
            if level > 1 {
                let slot = from.map_or(0, |k| node.items.iter().take_while(|i| i.key.as_slice() <= k).count());
                if let Some(item) = node.items.get(slot) {
                    next = Some(item.key.clone());
                }
                parent = node.child(slot)?;
                continue;
            }
            let mut freed = 0;
            for slot in (1..=node.items.len()).rev() {
                let block = node.child(slot)?;
                let leaf = self.read(&meta, block)?;
                if leaf.level != 0 {
                    return Err(corrupt());
                }
                if !leaf.items.is_empty() {
                    continue;
                }
                let left = node.child(slot - 1)?;
                if leaf.left != left {
                    return Err(corrupt());
                }
                let plan = Unlink {
                    leaf: block, left, right: leaf.right, parent, slot: (slot - 1) as u16, free: meta.free,
                };
                self.unlink(&mut meta, plan, *lock, append)?;
                node.items.remove(slot - 1);
                freed += 1;
            }
            return Ok(Swept { freed, next });
        }
        Err(corrupt())
    }

    /// The plan suffices to reconstruct every edit, as for a split.
    fn unlink(&self, meta: &mut Meta, plan: Unlink, horizon: u64, append: &mut Append<'_>)
        -> Result<(), SqlError> {
        meta.pending = Some(Plan::Unlink(plan));
        meta.lsn = self.write(0, BtreeOp::BeginUnlink(meta.image()?), horizon, append)?;
        self.complete(meta, horizon, append)
    }
}
