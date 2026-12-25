//! A single opaque slot lets storage validate and evict index blocks.
//! The storage flags distinguish nodes (2) and metapages (3).

use storage::{heap_page, page, Page, PAGE_SIZE};
use types::SqlError;
use crate::corrupt;

const NODE: u8 = 2;
const META: u8 = 3;
pub(crate) const MAX_HEIGHT: u8 = 32;
pub(crate) const MAX_KEY: usize = 2700;
pub(crate) const CAPACITY: usize = heap_page::MAX_TUPLE_SIZE - 15;

pub(crate) struct Cursor<'a>(pub &'a [u8]);

impl<'a> Cursor<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], SqlError> {
        let data = self.0.get(..n).ok_or_else(corrupt)?;
        self.0 = self.0.get(n..).ok_or_else(corrupt)?;
        Ok(data)
    }

    pub fn byte(&mut self) -> Result<u8, SqlError> {
        self.take(1)?.first().copied().ok_or_else(corrupt)
    }

    pub fn short(&mut self) -> Result<u16, SqlError> {
        let mut buf = [0; 2];
        buf.copy_from_slice(self.take(2)?);
        Ok(u16::from_le_bytes(buf))
    }

    pub fn number(&mut self) -> Result<u32, SqlError> {
        let mut buf = [0; 4];
        buf.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(buf))
    }

    pub fn bytes(&mut self) -> Result<Vec<u8>, SqlError> {
        let n = self.short()? as usize;
        if n == 0 || n > MAX_KEY {
            return Err(corrupt());
        }
        Ok(self.take(n)?.to_vec())
    }

    pub fn end(&self) -> Result<(), SqlError> {
        if self.0.is_empty() { Ok(()) } else { Err(corrupt()) }
    }
}

pub(crate) fn put(data: &mut Vec<u8>, bytes: &[u8]) {
    data.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    data.extend_from_slice(bytes);
}

fn payload(p: &Page, kind: u8) -> Result<Cursor<'_>, SqlError> {
    let h = page::header(p)?;
    if h.flags != kind || h.lower != 32 {
        return Err(corrupt());
    }
    let bytes = heap_page::get(p, 0)?.ok_or_else(corrupt)?;
    if bytes.len() + h.upper as usize != PAGE_SIZE {
        return Err(corrupt());
    }
    Ok(Cursor(bytes))
}

fn pack(kind: u8, data: &[u8]) -> Result<Box<Page>, SqlError> {
    let mut p = Box::new([0; PAGE_SIZE]);
    heap_page::init(&mut p);
    if heap_page::insert(&mut p, data)? != Some(0) {
        return Err(corrupt());
    }
    *p.get_mut(13).ok_or_else(corrupt)? = kind;
    Ok(p)
}

/// The level of a page that waits to be used again.
const FREE: u8 = 255;

/// A page out of the tree. It names the next one, or 0 at the end.
pub(crate) fn free_page(next: u32) -> Result<Box<Page>, SqlError> {
    let mut data = vec![FREE];
    data.extend_from_slice(&next.to_le_bytes());
    pack(NODE, &data)
}

/// The page after this one in the list of free pages.
pub(crate) fn next_free(p: &Page) -> Result<u32, SqlError> {
    let mut c = payload(p, NODE)?;
    if c.byte()? != FREE {
        return Err(corrupt());
    }
    let next = c.number()?;
    c.end()?;
    Ok(next)
}

/// The durable split plan. A zero parent means the new root is already built.
pub(crate) struct Split {
    pub left: u32,
    pub right: u32,
    pub next: u32,
    pub parent: u32,
    pub keep: u16,
    pub slot: u16,
    pub separator: Vec<u8>,
}

/// Take an empty leaf out of the tree. It is not its parent's first child,
/// so its left neighbour is a child of the same parent and takes over its keys.
pub(crate) struct Unlink {
    pub leaf: u32,
    pub left: u32,
    pub right: u32,
    pub parent: u32,
    pub slot: u16,
    /// The free page that the leaf goes in front of.
    pub free: u32,
}

/// What a crash may have left half done.
pub(crate) enum Plan {
    Split(Split),
    Unlink(Unlink),
}

/// In front of the first free page and a plan of any kind. Written only while
/// there is something of either, so other files stay as older versions know them.
const EXTENDED: u8 = 16;

pub(crate) struct Meta {
    pub root: u32,
    pub height: u8,
    pub signature: Vec<u8>,
    pub pending: Option<Plan>,
    /// The first free page, or 0.
    pub free: u32,
    pub lsn: u64,
}

impl Meta {
    pub fn read(p: &Page) -> Result<Meta, SqlError> {
        let mut c = payload(p, META)?;
        let root = c.number()?;
        let height = c.byte()?;
        let signature = c.bytes()?;
        if root == 0 || height == 0 || height > MAX_HEIGHT || signature.len() > 161 {
            return Err(corrupt());
        }
        let mut kind = c.byte()?;
        let mut free = 0;
        if kind == EXTENDED {
            free = c.number()?;
            kind = c.byte()?;
            if (free == 0 && kind != 2) || free == root {
                return Err(corrupt());
            }
        }
        let pending = match kind {
            0 => None,
            1 => {
                let s = Split {
                    left: c.number()?, right: c.number()?, next: c.number()?, parent: c.number()?,
                    keep: c.short()?, slot: c.short()?, separator: c.bytes()?,
                };
                if s.left == 0 || s.right == 0 || s.left == s.right || s.keep == 0
                    || s.parent == s.left || s.parent == s.right
                    || s.next == s.left || s.next == s.right
                    || (s.next != 0 && s.next == s.parent) {
                    return Err(corrupt());
                }
                Some(Plan::Split(s))
            }
            2 => {
                let u = Unlink {
                    leaf: c.number()?, left: c.number()?, right: c.number()?, parent: c.number()?,
                    slot: c.short()?, free,
                };
                let blocks = [u.leaf, u.left, u.parent, u.right, free];
                for (i, n) in blocks.iter().enumerate() {
                    // The neighbour on the right and the next free page may be missing.
                    if (*n == 0 && i < 3) || (*n != 0 && blocks.iter().skip(i + 1).any(|m| m == n)) {
                        return Err(corrupt());
                    }
                }
                if u.leaf == root || u.left == root {
                    return Err(corrupt());
                }
                Some(Plan::Unlink(u))
            }
            _ => return Err(corrupt()),
        };
        c.end()?;
        Ok(Meta { root, height, signature, pending, free, lsn: page::lsn(p) })
    }

    pub fn image(&self) -> Result<Box<Page>, SqlError> {
        let mut data = self.root.to_le_bytes().to_vec();
        data.push(self.height);
        put(&mut data, &self.signature);
        if self.free != 0 || matches!(self.pending, Some(Plan::Unlink(_))) {
            data.push(EXTENDED);
            data.extend_from_slice(&self.free.to_le_bytes());
        }
        match &self.pending {
            None => data.push(0),
            Some(Plan::Split(s)) => {
                data.push(1);
                for n in [s.left, s.right, s.next, s.parent] {
                    data.extend_from_slice(&n.to_le_bytes());
                }
                data.extend_from_slice(&s.keep.to_le_bytes());
                data.extend_from_slice(&s.slot.to_le_bytes());
                put(&mut data, &s.separator);
            }
            Some(Plan::Unlink(u)) => {
                data.push(2);
                for n in [u.leaf, u.left, u.right, u.parent] {
                    data.extend_from_slice(&n.to_le_bytes());
                }
                data.extend_from_slice(&u.slot.to_le_bytes());
            }
        }
        pack(META, &data)
    }
}

/// A physical leaf key includes its TID. An inner key has a right downlink.
pub(crate) struct Item {
    pub key: Vec<u8>,
    pub child: u32,
}

impl Item {
    pub fn size(&self) -> usize {
        self.key.len() + if self.child == 0 { 2 } else { 6 }
    }
}

pub(crate) struct Node {
    pub level: u8,
    pub left: u32,
    pub right: u32,
    pub first: u32,
    pub items: Vec<Item>,
}

impl Node {
    pub fn empty(level: u8, first: u32) -> Node {
        Node { level, first, left: 0, right: 0, items: Vec::new() }
    }

    pub fn read(p: &Page) -> Result<Node, SqlError> {
        let mut c = payload(p, NODE)?;
        let level = c.byte()?;
        let left = c.number()?;
        let right = c.number()?;
        let first = c.number()?;
        let count = c.short()? as usize;
        if level >= MAX_HEIGHT || (level == 0) != (first == 0)
            || (level > 0 && (left != 0 || right != 0)) || count > CAPACITY / 7 {
            return Err(corrupt());
        }
        let mut items: Vec<Item> = Vec::with_capacity(count);
        for _ in 0..count {
            let key = c.bytes()?;
            let child = if level == 0 { 0 } else { c.number()? };
            if (level == 0 && key.len() <= 6) || (level > 0 && child == 0)
                || items.last().map_or(false, |prev| prev.key >= key) {
                return Err(corrupt());
            }
            items.push(Item { key, child });
        }
        c.end()?;
        Ok(Node { level, left, right, first, items })
    }

    pub fn used(&self) -> usize {
        self.items.iter().map(|i| i.size()).sum()
    }

    pub fn image(&self) -> Result<Box<Page>, SqlError> {
        let mut data = Vec::with_capacity(PAGE_SIZE);
        data.push(self.level);
        for n in [self.left, self.right, self.first] {
            data.extend_from_slice(&n.to_le_bytes());
        }
        data.extend_from_slice(&(self.items.len() as u16).to_le_bytes());
        for item in &self.items {
            put(&mut data, &item.key);
            if self.level > 0 {
                data.extend_from_slice(&item.child.to_le_bytes());
            }
        }
        pack(NODE, &data)
    }

    /// The child to the left of slot i covers keys strictly below separator i.
    pub fn child(&self, slot: usize) -> Result<u32, SqlError> {
        if slot == 0 { Ok(self.first) }
        else { Ok(self.items.get(slot - 1).ok_or_else(corrupt)?.child) }
    }

    pub fn insert(&mut self, slot: usize, item: Item) -> Result<(), SqlError> {
        if slot > self.items.len() || item.key.is_empty() || item.key.len() > MAX_KEY
            || (self.level == 0) != (item.child == 0) || (self.level == 0 && item.key.len() <= 6)
            || self.items.get(slot).map_or(false, |r| r.key <= item.key)
            || (slot > 0 && self.items.get(slot - 1).map_or(false, |l| l.key >= item.key))
            || self.used() + item.size() > CAPACITY {
            return Err(corrupt());
        }
        self.items.insert(slot, item);
        Ok(())
    }

    /// Balance bytes, keeping at least one key on either side. An inner
    /// pivot moves up and its downlink becomes the new leftmost downlink.
    pub fn split(&self, block: u32) -> Result<(usize, Vec<u8>, Node), SqlError> {
        let total = self.used();
        let mut best = total;
        let mut used = 0;
        let mut cut = 0;
        for (i, item) in self.items.iter().enumerate() {
            if i > 0 && (self.level == 0 || i + 1 < self.items.len()) {
                let right = total - used - if self.level == 0 { 0 } else { item.size() };
                let cost = used.max(right);
                if cost < best {
                    cut = i;
                    best = cost;
                }
            }
            used += item.size();
        }
        if cut == 0 {
            return Err(corrupt());
        }
        let pivot = self.items.get(cut).ok_or_else(corrupt)?;
        let mut right = Node::empty(self.level, pivot.child);
        let sep = if self.level == 0 {
            right.left = block;
            right.right = self.right;
            separator(&self.items.get(cut - 1).ok_or_else(corrupt)?.key, &pivot.key)?
        } else {
            pivot.key.clone()
        };
        for item in self.items.iter().skip(cut + (self.level > 0) as usize) {
            right.items.push(Item { key: item.key.clone(), child: item.child });
        }
        Ok((cut, sep, right))
    }
}

/// Any shorter prefix of right is also a prefix of left.
pub(crate) fn separator(left: &[u8], right: &[u8]) -> Result<Vec<u8>, SqlError> {
    if left >= right {
        return Err(corrupt());
    }
    let common = left.iter().zip(right.iter()).take_while(|(a, b)| a == b).count();
    Ok(right.get(..common + 1).ok_or_else(corrupt)?.to_vec())
}
