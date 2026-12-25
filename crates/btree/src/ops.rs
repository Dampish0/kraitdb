//! Single-block physiological redo. The WAL envelope carries rel, block and end LSN.

use storage::{page, Page, PAGE_SIZE};
use types::SqlError;
use crate::corrupt;
use crate::node::{self, put, Cursor, Item, Meta, Node, Plan, Split, Unlink};

#[derive(Clone, Debug, PartialEq)]
pub enum BtreeOp {
    InitMeta(Box<Page>),
    InitLeaf(Box<Page>),
    InitInner(Box<Page>),
    Insert { slot: u16, key: Vec<u8>, child: u32 },
    Delete { slot: u16 },
    SplitRight(Box<Page>),
    BeginSplit(Box<Page>),
    SplitLeft { keep: u16, right: u32 },
    SetLeft { left: u32 },
    SetRoot { root: u32, height: u8 },
    FullImage(Box<Page>),
    BeginUnlink(Box<Page>),
    SetRight { right: u32 },
    FreePage { next: u32 },
    /// The first free page. Clears an unlink plan.
    SetFree { free: u32 },
}

fn image(out: &mut Vec<u8>, tag: u8, p: &Page) {
    out.push(tag);
    out.extend_from_slice(p);
}

impl BtreeOp {
    /// Append exactly one tagged payload. All integer fields are little-endian.
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::InitMeta(p) => image(out, 32, p),
            Self::InitLeaf(p) => image(out, 33, p),
            Self::InitInner(p) => image(out, 34, p),
            Self::Insert { slot, key, child } => {
                out.push(35);
                out.extend_from_slice(&slot.to_le_bytes());
                out.extend_from_slice(&child.to_le_bytes());
                put(out, key);
            }
            Self::Delete { slot } => {
                out.push(36);
                out.extend_from_slice(&slot.to_le_bytes());
            }
            Self::SplitRight(p) => image(out, 37, p),
            Self::BeginSplit(p) => image(out, 38, p),
            Self::SplitLeft { keep, right } => {
                out.push(39);
                out.extend_from_slice(&keep.to_le_bytes());
                out.extend_from_slice(&right.to_le_bytes());
            }
            Self::SetLeft { left } => {
                out.push(40);
                out.extend_from_slice(&left.to_le_bytes());
            }
            Self::SetRoot { root, height } => {
                out.push(41);
                out.extend_from_slice(&root.to_le_bytes());
                out.push(*height);
            }
            Self::FullImage(p) => image(out, 42, p),
            // 43 is the store's.
            Self::BeginUnlink(p) => image(out, 44, p),
            Self::SetRight { right } => {
                out.push(45);
                out.extend_from_slice(&right.to_le_bytes());
            }
            Self::FreePage { next } => {
                out.push(46);
                out.extend_from_slice(&next.to_le_bytes());
            }
            Self::SetFree { free } => {
                out.push(47);
                out.extend_from_slice(&free.to_le_bytes());
            }
        }
    }

    /// Reject truncated and overlong records. Validate image layouts during apply.
    pub fn decode(bytes: &[u8]) -> Result<BtreeOp, SqlError> {
        let mut c = Cursor(bytes);
        let tag = c.byte()?;
        let op = match tag {
            32 | 33 | 34 | 37 | 38 | 42 | 44 => {
                let mut p = Box::new([0; PAGE_SIZE]);
                p.copy_from_slice(c.take(PAGE_SIZE)?);
                match tag {
                    32 => Self::InitMeta(p),
                    33 => Self::InitLeaf(p),
                    34 => Self::InitInner(p),
                    37 => Self::SplitRight(p),
                    38 => Self::BeginSplit(p),
                    44 => Self::BeginUnlink(p),
                    _ => Self::FullImage(p),
                }
            }
            35 => Self::Insert { slot: c.short()?, child: c.number()?, key: c.bytes()? },
            36 => Self::Delete { slot: c.short()? },
            39 => Self::SplitLeft { keep: c.short()?, right: c.number()? },
            40 => Self::SetLeft { left: c.number()? },
            41 => Self::SetRoot { root: c.number()?, height: c.byte()? },
            45 => Self::SetRight { right: c.number()? },
            46 => Self::FreePage { next: c.number()? },
            47 => Self::SetFree { free: c.number()? },
            _ => return Err(corrupt()),
        };
        c.end()?;
        Ok(op)
    }

    /// Any of these records can repair a torn page from scratch.
    pub fn is_image(&self) -> bool {
        matches!(self, Self::InitMeta(_) | Self::InitLeaf(_) | Self::InitInner(_)
            | Self::SplitRight(_) | Self::BeginSplit(_) | Self::FullImage(_) | Self::BeginUnlink(_))
    }

    pub(crate) fn edit(&self, node: &mut Node) -> Result<(), SqlError> {
        match self {
            Self::Insert { slot, key, child } =>
                node.insert(*slot as usize, Item { key: key.clone(), child: *child })?,
            Self::Delete { slot } if (*slot as usize) < node.items.len() => {
                node.items.remove(*slot as usize);
            }
            Self::SplitLeft { keep, right } if *right != 0 && *keep > 0
                && (*keep as usize) < node.items.len() => {
                node.items.truncate(*keep as usize);
                if node.level == 0 {
                    node.right = *right;
                }
            }
            Self::SetLeft { left } if node.level == 0 => node.left = *left,
            Self::SetRight { right } if node.level == 0 => node.right = *right,
            _ => return Err(corrupt()),
        }
        Ok(())
    }

    pub(crate) fn stage(&self, p: &Page) -> Result<Box<Page>, SqlError> {
        match self {
            Self::InitMeta(data) | Self::BeginSplit(data) | Self::BeginUnlink(data) => {
                let fits = match Meta::read(data)?.pending {
                    None => matches!(self, Self::InitMeta(_)),
                    Some(Plan::Split(_)) => matches!(self, Self::BeginSplit(_)),
                    Some(Plan::Unlink(_)) => matches!(self, Self::BeginUnlink(_)),
                };
                if !fits {
                    return Err(corrupt());
                }
                Ok(data.clone())
            }
            Self::InitLeaf(data) | Self::InitInner(data) | Self::SplitRight(data) => {
                let level = Node::read(data)?.level;
                if (level != 0 && matches!(self, Self::InitLeaf(_)))
                    || (level == 0 && matches!(self, Self::InitInner(_))) {
                    return Err(corrupt());
                }
                Ok(data.clone())
            }
            Self::FullImage(data) => {
                if Meta::read(data).is_err() && node::next_free(data).is_err() {
                    Node::read(data)?;
                }
                Ok(data.clone())
            }
            Self::SetRoot { root, height } => {
                let mut m = Meta::read(p)?;
                if matches!(m.pending, Some(Plan::Unlink(_))) || *root == 0 || *height == 0 || *height > crate::node::MAX_HEIGHT {
                    return Err(corrupt());
                }
                m.root = *root;
                m.height = *height;
                m.pending = None;
                m.image()
            }
            Self::SetFree { free } => {
                let mut m = Meta::read(p)?;
                if matches!(m.pending, Some(Plan::Split(_))) || *free == m.root {
                    return Err(corrupt());
                }
                m.free = *free;
                m.pending = None;
                m.image()
            }
            Self::FreePage { next } => {
                let node = Node::read(p)?;
                if node.level != 0 || !node.items.is_empty() {
                    return Err(corrupt());
                }
                node::free_page(*next)
            }
            _ => {
                let mut node = Node::read(p)?;
                self.edit(&mut node)?;
                node.image()
            }
        }
    }
}

impl Split {
    /// Both virtual reads and logged completion use these same transformations.
    pub fn step(&self, n: u32) -> Option<BtreeOp> {
        if n == self.left {
            Some(BtreeOp::SplitLeft { keep: self.keep, right: self.right })
        } else if n == self.next {
            Some(BtreeOp::SetLeft { left: self.right })
        } else if n == self.parent {
            Some(BtreeOp::Insert { slot: self.slot, key: self.separator.clone(), child: self.right })
        } else {
            None
        }
    }
}

impl Unlink {
    /// The leaf itself is under no parent once the plan stands, so no reader
    /// meets its step.
    pub fn step(&self, n: u32) -> Option<BtreeOp> {
        if n == self.parent {
            Some(BtreeOp::Delete { slot: self.slot })
        } else if n == self.left {
            Some(BtreeOp::SetRight { right: self.right })
        } else if n == self.right {
            Some(BtreeOp::SetLeft { left: self.left })
        } else if n == self.leaf {
            Some(BtreeOp::FreePage { next: self.free })
        } else {
            None
        }
    }
}

impl Plan {
    pub fn step(&self, n: u32) -> Option<BtreeOp> {
        match self {
            Plan::Split(s) => s.step(n),
            Plan::Unlink(u) => u.step(n),
        }
    }

    /// The blocks it changes, 0 for one that is missing, and the record that
    /// ends it.
    pub fn targets(&self, meta: &Meta) -> ([u32; 4], BtreeOp) {
        match self {
            Plan::Split(s) => ([s.left, s.next, s.parent, 0],
                BtreeOp::SetRoot { root: meta.root, height: meta.height }),
            Plan::Unlink(u) => ([u.parent, u.left, u.right, u.leaf], BtreeOp::SetFree { free: u.leaf }),
        }
    }
}

/// Redo in LSN order on a verified page, or start with zero and a covering image.
pub fn apply(p: &mut Page, op: &BtreeOp, lsn: u64) -> Result<(), SqlError> {
    if page::lsn(p) < lsn {
        let data = op.stage(p)?;
        p.copy_from_slice(data.as_slice());
        page::set_lsn(p, lsn);
    }
    Ok(())
}
