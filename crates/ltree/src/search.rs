//! `ltxtquery`: words combined with `&`, `|` and `!`, each satisfied by any
//! label of a path. It is kept in postfix order, so that reading, printing and
//! testing it take no recursion.
use super::*;

/// Bytes of one word.
const MAX_WORD: usize = 255;
/// How far into the words, each with a byte to end it, one may start.
const MAX_OFFSET: usize = 0xffff;
/// `!` and `&` that may wait for their operand at one depth of parentheses.
const MAX_PENDING: usize = 32;
/// Open parentheses.
const MAX_DEPTH: usize = 6000;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Item {
    Word(String, Flags),
    Not,
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ltxtquery(Vec<Item>);

fn syntax(message: &str) -> SqlError { error("42601", message) }

fn space(c: char) -> bool { matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c') }

/// What waits at one depth of parentheses.
#[derive(Default)]
struct Frame {
    /// `!` and `&` whose operand has not ended, innermost last.
    pending: Vec<Item>,
    /// Whether an `|` waits for its right side.
    or: bool,
}

impl Frame {
    fn push(&mut self, op: Item) -> Result<()> {
        if self.pending.len() >= MAX_PENDING { return Err(error("XX000", "stack too short")); }
        self.pending.push(op);
        Ok(())
    }

    /// An operand has ended: what binds it tighter than `|` follows it.
    fn operand(&mut self, out: &mut Vec<Item>) {
        while let Some(op) = self.pending.pop() { out.push(op); }
    }

    fn close(&mut self, out: &mut Vec<Item>) {
        self.operand(out);
        if self.or { out.push(Item::Or); }
        self.or = false;
    }
}

impl Ltxtquery {
    pub fn parse(input: &str) -> Result<Ltxtquery> {
        let mut chars = input.chars().peekable();
        let mut out: Vec<Item> = Vec::new();
        let mut frames: Vec<Frame> = Vec::new();
        let mut frame = Frame::default();
        let mut offset = 0usize;
        let mut wants_operand = true;
        while let Some(c) = chars.next() {
            if space(c) { continue; }
            if wants_operand {
                if c == '!' {
                    frame.push(Item::Not)?;
                } else if c == '(' {
                    if frames.len() >= MAX_DEPTH { return Err(error("54001", "stack depth limit exceeded")); }
                    frames.push(std::mem::take(&mut frame));
                } else if label_char(c) {
                    let mut word = String::from(c);
                    let mut length = 1usize;
                    let mut flags = Flags::default();
                    let mut flagged = false;
                    while let Some(next) = chars.peek().copied() {
                        if label_char(next) {
                            if flagged { return Err(syntax("modifiers syntax error")); }
                            length = length.saturating_add(1);
                            if length <= MAX_WORD { word.push(next); }
                        } else if flags.read(next) {
                            flagged = true;
                        } else {
                            break;
                        }
                        chars.next();
                    }
                    if length > MAX_WORD { return Err(error("22023", "operand is too long")); }
                    if offset > MAX_OFFSET { return Err(error("22023", "value is too big")); }
                    offset = offset.saturating_add(length).saturating_add(1);
                    out.push(Item::Word(word, flags));
                    frame.operand(&mut out);
                    wants_operand = false;
                } else {
                    return Err(syntax("operand syntax error"));
                }
            } else if c == '&' {
                frame.push(Item::And)?;
                wants_operand = true;
            } else if c == '|' {
                if frame.or { out.push(Item::Or); }
                frame.or = true;
                wants_operand = true;
            } else if c == ')' {
                let Some(outer) = frames.pop() else { return Err(syntax("syntax error")); };
                frame.close(&mut out);
                frame = outer;
                frame.operand(&mut out);
            } else {
                return Err(syntax("syntax error"));
            }
        }
        if wants_operand { return Err(syntax("operand syntax error")); }
        if !frames.is_empty() { return Err(syntax("syntax error")); }
        frame.close(&mut out);
        Ok(Ltxtquery(out))
    }

    pub fn format(&self) -> String {
        // The items that each operator takes, by position.
        let mut operands: Vec<(usize, usize)> = Vec::with_capacity(self.0.len());
        let mut stack: Vec<usize> = Vec::new();
        for (at, item) in self.0.iter().enumerate() {
            let pair = match item {
                Item::Word(..) => (at, at),
                Item::Not => { let child = stack.pop().unwrap_or(at); (child, child) }
                Item::And | Item::Or => {
                    let right = stack.pop().unwrap_or(at);
                    (stack.pop().unwrap_or(at), right)
                }
            };
            operands.push(pair);
            stack.push(at);
        }
        enum Step { Node(usize, bool), Text(&'static str) }
        let mut out = String::new();
        let mut work: Vec<Step> = stack.pop().map(|root| Step::Node(root, false)).into_iter().collect();
        while let Some(step) = work.pop() {
            let (at, inner) = match step {
                Step::Text(text) => { out.push_str(text); continue; }
                Step::Node(at, inner) => (at, inner),
            };
            let (Some(item), Some((left, right))) = (self.0.get(at), operands.get(at).copied()) else { continue };
            // Pushed in reverse: the last is written first.
            match item {
                Item::Word(word, flags) => {
                    out.push_str(word);
                    flags.print(&mut out);
                }
                Item::Not => {
                    out.push('!');
                    if matches!(self.0.get(left), Some(Item::Word(..))) {
                        work.push(Step::Node(left, false));
                    } else {
                        work.push(Step::Text(" )"));
                        work.push(Step::Node(left, false));
                        work.push(Step::Text("( "));
                    }
                }
                Item::And => {
                    work.push(Step::Node(right, true));
                    work.push(Step::Text(" & "));
                    work.push(Step::Node(left, true));
                }
                Item::Or => {
                    if inner { work.push(Step::Text(" )")); }
                    work.push(Step::Node(right, true));
                    work.push(Step::Text(" | "));
                    work.push(Step::Node(left, true));
                    if inner { work.push(Step::Text("( ")); }
                }
            }
        }
        out
    }

    /// Whether the path's labels satisfy the query.
    pub fn matches(&self, path: &Ltree) -> bool {
        let labels: Vec<&str> = path.labels().collect();
        let mut stack: Vec<bool> = Vec::new();
        for item in &self.0 {
            let value = match item {
                Item::Word(word, flags) => labels.iter().any(|l| flags.matches(l, word)),
                Item::Not => !stack.pop().unwrap_or(false),
                Item::And => {
                    let right = stack.pop().unwrap_or(false);
                    stack.pop().unwrap_or(false) && right
                }
                Item::Or => {
                    let right = stack.pop().unwrap_or(false);
                    stack.pop().unwrap_or(false) || right
                }
            };
            stack.push(value);
        }
        stack.pop().unwrap_or(false)
    }

    pub fn send(&self) -> Vec<u8> { version_one(&self.format()) }

    pub fn recv(bytes: &[u8]) -> Result<Ltxtquery> { Ltxtquery::parse(versioned(bytes, "ltxtquery")?) }
}
