//! The order of `tsquery` values and `ts_rewrite`, which both see a query as a tree whose `&` and
//! `|` nodes compare their operands in one canonical order.

use std::cmp::Ordering;
use std::collections::VecDeque;

use sqlbase::{codes, SqlError};

use crate::query::{operands, starts, Item, Query, MAX_ITEMS};
use crate::error;

/// The deepest tree that `ts_rewrite` takes, once `&` and `|` chains are flat.
const MAX_DEPTH: usize = 500;

/// PostgreSQL's order of operands: the checksum of the word comes before the word.
fn checksum(word: &str) -> i32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in word.as_bytes() {
        // The reflected table, indexed from the high byte as PostgreSQL's legacy CRC does.
        let mut entry = ((crc >> 24) ^ u32::from(byte)) & 0xff;
        for _ in 0..8 {
            entry = if entry & 1 != 0 { 0xedb8_8320 ^ (entry >> 1) } else { entry >> 1 };
        }
        crc = entry ^ (crc << 8);
    }
    (crc ^ 0xffff_ffff) as i32
}

/// PostgreSQL's numbers for the operators; the greater one sorts first.
fn code(item: &Item) -> u8 {
    match item {
        Item::Not => 1,
        Item::And => 2,
        Item::Or => 3,
        Item::Phrase(_) => 4,
        _ => 0,
    }
}

fn words(a: &str, b: &str) -> Ordering {
    checksum(b).cmp(&checksum(a)).then_with(|| a.cmp(b))
}

impl Query {
    /// The btree order of `tsquery`: size, then the trees.
    pub fn compare(&self, other: &Query) -> Ordering {
        let length = |q: &Query| q.items.iter().fold(0usize, |sum, item| match item {
            Item::Val { word, .. } => sum.saturating_add(word.len()).saturating_add(1),
            _ => sum,
        });
        let size = self.items.len().cmp(&other.items.len()).then(length(self).cmp(&length(other)));
        if size != Ordering::Equal || self.is_empty() {
            return size;
        }
        /// Two subtrees to compare, or the distances of two phrase nodes whose operands matched.
        enum Task {
            Nodes(usize, usize),
            Distance(u16, u16),
        }
        let (a_starts, b_starts) = (starts(&self.items), starts(&other.items));
        let mut tasks = vec![Task::Nodes(
            self.items.len().saturating_sub(1),
            other.items.len().saturating_sub(1),
        )];
        while let Some(task) = tasks.pop() {
            let order = match task {
                Task::Distance(a, b) => b.cmp(&a),
                Task::Nodes(i, j) => match (self.items.get(i), other.items.get(j)) {
                    (Some(Item::Val { word: a, .. }), Some(Item::Val { word: b, .. })) => words(a, b),
                    (Some(a), Some(b)) => {
                        let order = code(b).cmp(&code(a));
                        if order == Ordering::Equal {
                            if let (Item::Phrase(x), Item::Phrase(y)) = (a, b) {
                                tasks.push(Task::Distance(*x, *y));
                            }
                            if a.arity() == 2 {
                                let (a_left, a_right) = operands(&a_starts, i);
                                let (b_left, b_right) = operands(&b_starts, j);
                                tasks.push(Task::Nodes(a_left, b_left));
                                tasks.push(Task::Nodes(a_right, b_right));
                            } else {
                                tasks.push(Task::Nodes(i.saturating_sub(1), j.saturating_sub(1)));
                            }
                        }
                        order
                    }
                    _ => Ordering::Equal,
                },
            };
            if order != Ordering::Equal {
                return order;
            }
        }
        Ordering::Equal
    }

    /// Appends bytes that sort as `compare` orders, and of which no key begins another.
    pub fn key(&self, out: &mut Vec<u8>) {
        let length = self.items.iter().fold(0u64, |sum, item| match item {
            Item::Val { word, .. } => sum.saturating_add(word.len() as u64).saturating_add(1),
            _ => sum,
        });
        out.extend_from_slice(&(self.items.len() as u32).to_be_bytes());
        out.extend_from_slice(&length.to_be_bytes());
        enum Task {
            Node(usize),
            Distance(u16),
        }
        let starts = starts(&self.items);
        let mut tasks = Vec::new();
        if !self.is_empty() {
            tasks.push(Task::Node(self.items.len().saturating_sub(1)));
        }
        while let Some(task) = tasks.pop() {
            match task {
                Task::Distance(n) => out.extend_from_slice(&(!n).to_be_bytes()),
                Task::Node(i) => match self.items.get(i) {
                    Some(Item::Val { word, .. }) => {
                        out.push(255);
                        out.extend_from_slice(&(!((checksum(word) as u32) ^ (1u32 << 31))).to_be_bytes());
                        out.extend_from_slice(word.as_bytes());
                        out.push(0);
                    }
                    Some(item) => {
                        out.push(16u8.saturating_sub(code(item)));
                        if let Item::Phrase(n) = item {
                            tasks.push(Task::Distance(*n));
                        }
                        if item.arity() == 2 {
                            let (left, right) = operands(&starts, i);
                            tasks.push(Task::Node(left));
                            tasks.push(Task::Node(right));
                        } else {
                            tasks.push(Task::Node(i.saturating_sub(1)));
                        }
                    }
                    None => {}
                },
            }
        }
    }

    /// The operands of `&` and of `|` in PostgreSQL's order, as `ts_rewrite` of a query leaves them.
    pub fn sorted(&self) -> Result<Query, SqlError> {
        let Some(mut root) = Node::of(self)? else { return Ok(self.clone()) };
        root.sort();
        let mut items = Vec::new();
        root.write(&mut items);
        Ok(Query { items })
    }

    /// `ts_rewrite`: replaces every subtree equal to `target` with `substitute`.
    pub fn rewrite(&self, target: &Query, substitute: &Query) -> Result<Query, SqlError> {
        if self.is_empty() || target.is_empty() {
            return Ok(self.clone());
        }
        let Some(mut root) = Node::of(self)? else { return Ok(self.clone()) };
        let Some(mut wanted) = Node::of(target)? else { return Ok(self.clone()) };
        root.sort();
        wanted.sort();
        // The substitute keeps the order it was written in.
        let replacement = Node::of(substitute)?;
        let mut budget = MAX_ITEMS;
        let result = replace(root, &wanted, replacement.as_ref(), &mut budget)?;
        let mut items = Vec::new();
        if let Some(node) = result {
            node.write(&mut items);
        }
        Ok(Query { items })
    }
}

/// A query as a tree. `children` are in PostgreSQL's order: a binary node's right operand first.
#[derive(Clone)]
struct Node {
    item: Item,
    children: VecDeque<Node>,
    depth: usize,
    /// Came from a substitution, which isn't searched again.
    done: bool,
}

impl Node {
    fn leaf(item: Item) -> Node {
        Node { item, children: VecDeque::new(), depth: 1, done: false }
    }

    /// Builds the tree with chains of `&` and of `|` flattened into one node.
    fn of(query: &Query) -> Result<Option<Node>, SqlError> {
        let mut stack: Vec<Node> = Vec::new();
        for item in &query.items {
            let mut node = Node::leaf(item.clone());
            if item.arity() == 1 {
                if let Some(child) = stack.pop() {
                    node.depth = child.depth.saturating_add(1);
                    node.children.push_back(child);
                }
            } else if item.arity() == 2 {
                let (right, left) = (stack.pop(), stack.pop());
                let flatten = matches!(item, Item::And | Item::Or);
                let mut children: VecDeque<Node> = VecDeque::new();
                let mut depth = 1usize;
                if let Some(mut left) = left {
                    if flatten && left.item == *item {
                        depth = depth.max(left.depth);
                        children.append(&mut left.children);
                    } else {
                        depth = depth.max(left.depth.saturating_add(1));
                        children.push_back(left);
                    }
                }
                if let Some(mut right) = right {
                    if flatten && right.item == *item {
                        depth = depth.max(right.depth);
                        while let Some(child) = right.children.pop_back() {
                            children.push_front(child);
                        }
                    } else {
                        depth = depth.max(right.depth.saturating_add(1));
                        children.push_front(right);
                    }
                }
                node.children = children;
                node.depth = depth;
            }
            if node.depth > MAX_DEPTH {
                return Err(error(codes::STATEMENT_TOO_COMPLEX, "stack depth limit exceeded"));
            }
            stack.push(node);
        }
        Ok(stack.pop())
    }

    fn compare(&self, other: &Node) -> Ordering {
        match (&self.item, &other.item) {
            (Item::Val { word: a, .. }, Item::Val { word: b, .. }) => words(a, b),
            (a, b) => {
                // Operators sort before words.
                let kind = |i: &Item| u8::from(i.arity() != 0);
                let order = kind(b).cmp(&kind(a))
                    .then(code(b).cmp(&code(a)))
                    .then(other.children.len().cmp(&self.children.len()));
                if order != Ordering::Equal {
                    return order;
                }
                for (x, y) in self.children.iter().zip(&other.children) {
                    let order = x.compare(y);
                    if order != Ordering::Equal {
                        return order;
                    }
                }
                match (a, b) {
                    (Item::Phrase(x), Item::Phrase(y)) => y.cmp(x),
                    _ => Ordering::Equal,
                }
            }
        }
    }

    /// Orders the operands of `&` and `|` nodes.
    fn sort(&mut self) {
        for child in &mut self.children {
            child.sort();
        }
        if matches!(self.item, Item::And | Item::Or) {
            self.children.make_contiguous().sort_by(Node::compare);
        }
    }

    /// Back to postfix, pairing the operands as PostgreSQL does, which shows in what it prints.
    fn write(&self, out: &mut Vec<Item>) {
        let count = self.children.len();
        if count < 2 {
            for child in &self.children {
                child.write(out);
            }
            out.push(self.item.clone());
            return;
        }
        if count == 2 {
            for child in self.children.iter().rev() {
                child.write(out);
            }
        } else {
            for child in self.children.iter().skip(2) {
                child.write(out);
            }
            for child in self.children.iter().take(2).rev() {
                child.write(out);
            }
        }
        for _ in 1..count {
            out.push(self.item.clone());
        }
    }
}

/// Replaces matches of `target` in `node`; `None` means that nothing is left of it.
fn replace(
    mut node: Node,
    target: &Node,
    substitute: Option<&Node>,
    budget: &mut usize,
) -> Result<Option<Node>, SqlError> {
    let same_kind = node.item.arity() == target.item.arity() && code(&node.item) == code(&target.item);
    if same_kind && !node.done {
        if node.children.len() == target.children.len() {
            if node.compare(target) == Ordering::Equal {
                let size = substitute.map_or(0, |s| s.size());
                *budget = budget.checked_sub(size).ok_or_else(|| {
                    error(codes::PROGRAM_LIMIT_EXCEEDED, "tsquery is too large")
                })?;
                return Ok(substitute.map(|s| {
                    let mut copy = s.clone();
                    copy.done = true;
                    copy
                }));
            }
        } else if node.children.len() > target.children.len() && !target.children.is_empty()
            && matches!(node.item, Item::And | Item::Or)
        {
            // All of the target's operands among this node's, both in order.
            let mut matched = Vec::new();
            let mut wanted = target.children.iter().peekable();
            for child in &node.children {
                let Some(next) = wanted.peek() else { break };
                match child.compare(next) {
                    Ordering::Equal => {
                        matched.push(true);
                        wanted.next();
                    }
                    Ordering::Less => matched.push(false),
                    Ordering::Greater => break,
                }
            }
            if wanted.peek().is_none() {
                let mut flags = matched.into_iter();
                node.children.retain(|_| !flags.next().unwrap_or(false));
                if let Some(substitute) = substitute {
                    let mut copy = substitute.clone();
                    copy.done = true;
                    node.children.push_back(copy);
                }
                node.children.make_contiguous().sort_by(Node::compare);
            }
        }
    }
    if !node.done && node.item.arity() > 0 {
        let mut children = VecDeque::new();
        for child in std::mem::take(&mut node.children) {
            if let Some(child) = replace(child, target, substitute, budget)? {
                children.push_back(child);
            }
        }
        node.children = children;
        if node.children.is_empty() {
            return Ok(None);
        }
        if node.children.len() == 1 && node.item != Item::Not {
            return Ok(node.children.pop_front());
        }
    }
    Ok(Some(node))
}

impl Node {
    fn size(&self) -> usize {
        self.children.iter().fold(1usize, |sum, child| sum.saturating_add(child.size()))
    }
}
