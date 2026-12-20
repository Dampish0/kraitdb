//! Thompson programs. Reversing concatenation gives a machine that finds all
//! viable starts of a suffix in one backwards pass, also used for lookahead.
use crate::parse::{word, Bounds, Expr, Flags, Test};
use crate::{complex, Result, Span, Work};

#[derive(Clone, Copy)]
enum Op {
    Done,
    Eat(usize, usize),
    Split(usize, usize),
    Anchor(char, usize),
    Look(usize, bool, usize),
    Save(usize, bool, usize),
    Back(usize, usize),
    BeginLoop(usize, usize),
    Continue(usize, usize, usize),
}

pub(crate) struct Program {
    code: Vec<Op>,
    start: usize,
    reverse: bool,
    remaining: usize,
    tagged: bool,
    guards: usize,
}

impl Program {
    fn new(reverse: bool, tagged: bool) -> Program {
        Program { code: vec![Op::Done], start: 0, reverse, remaining: 65536, tagged, guards: 0 }
    }

    pub fn size(&self) -> usize { self.code.len() }

    pub fn compile(expr: &Expr, reverse: bool, tagged: bool) -> Result<Program> {
        let mut p = Program::new(reverse, tagged);
        p.start = p.emit(expr, 0)?;
        Ok(p)
    }

    fn push(&mut self, op: Op) -> Result<usize> {
        let pc = self.code.len();
        if pc >= 16384 { return Err(complex()); }
        self.code.push(op);
        Ok(pc)
    }

    fn seq(&mut self, parts: &[Expr], mut next: usize) -> Result<usize> {
        if self.reverse {
            for part in parts { next = self.emit(part, next)?; }
        } else {
            for part in parts.iter().rev() { next = self.emit(part, next)?; }
        }
        Ok(next)
    }

    fn repeat(&mut self, e: &Expr, b: Bounds, next: usize) -> Result<usize> {
        // Preserve the last capturing copy when the earlier copies are optional.
        if self.tagged && b.min > 0 && b.max != Some(1) && e.captures() {
            let last = self.emit(e, next)?;
            let prefix = Bounds { min: b.min - 1, max: b.max.map(|n| n - 1), short: b.short };
            return self.copies(e, prefix, last);
        }
        self.copies(e, b, next)
    }

    fn copies(&mut self, e: &Expr, b: Bounds, mut next: usize) -> Result<usize> {
        if let Some(max) = b.max {
            let exit = next;
            for _ in b.min..max {
                let body = self.emit(e, next)?;
                next = self.push(if b.short { Op::Split(exit, body) } else { Op::Split(body, exit) })?;
            }
        } else {
            let loop_pc = self.push(Op::Done)?;
            let guard = self.guards;
            let back = if self.tagged {
                self.guards += 1;
                self.push(Op::Continue(guard, loop_pc, next))?
            } else { loop_pc };
            let body = self.emit(e, back)?;
            let op = if b.short { Op::Split(next, body) } else { Op::Split(body, next) };
            *self.code.get_mut(loop_pc).ok_or_else(complex)? = op;
            next = if self.tagged { self.push(Op::BeginLoop(guard, loop_pc))? } else { loop_pc };
        }
        for _ in 0..b.min { next = self.emit(e, next)?; }
        Ok(next)
    }

    fn emit(&mut self, e: &Expr, next: usize) -> Result<usize> {
        self.remaining = self.remaining.checked_sub(1).ok_or_else(complex)?;
        match e {
            Expr::Atom(i) => self.push(Op::Eat(*i, next)),
            Expr::Anchor(c) => self.push(Op::Anchor(*c, next)),
            Expr::Look(i, sign) => self.push(Op::Look(*i, *sign, next)),
            Expr::Ref(i) => self.push(Op::Back(*i, next)),
            Expr::Group(id, body) => {
                if !self.tagged || *id == 0 { return self.emit(body, next); }
                let end = self.push(Op::Save(*id, false, next))?;
                let start = self.emit(body, end)?;
                self.push(Op::Save(*id, true, start))
            }
            Expr::Seq(parts) => self.seq(parts, next),
            Expr::Alt(branches) => {
                let mut entry = None;
                for alt in branches.iter().rev() {
                    let pc = self.emit(alt, next)?;
                    entry = Some(match entry {
                        None => pc,
                        Some(other) => self.push(Op::Split(pc, other))?,
                    });
                }
                Ok(entry.unwrap_or(next))
            }
            Expr::Repeat(body, bounds, _) => self.repeat(body, *bounds, next),
        }
    }
}

pub(crate) struct Input<'a, F: FnMut() -> bool> {
    pub text: Vec<char>,
    pub tests: &'a [Test],
    pub flags: Flags,
    pub looks: Vec<Vec<bool>>,
    pub work: Work<F>,
}

fn anchor(text: &[char], f: Flags, at: usize, code: char) -> bool {
    let prev = at.checked_sub(1).and_then(|i| text.get(i)).copied();
    let next = text.get(at).copied();
    let left = prev.map(word).unwrap_or(false);
    let right = next.map(word).unwrap_or(false);
    match code {
        'A' => at == 0,
        'Z' => at == text.len(),
        '^' => at == 0 || (f.lines && prev == Some('\n')),
        '$' => at == text.len() || (f.lines && next == Some('\n')),
        'm' => !left && right,
        'M' => left && !right,
        'y' => left != right,
        'Y' => left == right,
        _ => false,
    }
}

fn better(best: Option<Span>, start: usize, end: usize, short: bool) -> bool {
    match best {
        None => true,
        Some((a, b)) => start < a || (start == a && if short { end < b } else { end > b }),
    }
}

/// A tie on the overall span still has to respect greedy subexpressions,
/// even if an earlier alternative reached the accepting state first.
fn prefer_groups(candidate: &[Option<Span>], old: &[Option<Span>], prefs: &[bool]) -> bool {
    for (i, short) in prefs.iter().enumerate() {
        let a = candidate.get(i + 1).copied().flatten();
        let b = old.get(i + 1).copied().flatten();
        if a == b { continue; }
        return match (a, b) {
            (Some((x, y)), Some((u, v))) => {
                let left = y.saturating_sub(x);
                let right = v.saturating_sub(u);
                if *short { left < right } else { left > right }
            }
            _ => false,
        };
    }
    false
}

impl<'a, F: FnMut() -> bool> Input<'a, F> {
    fn accepts(&self, id: usize, pos: usize) -> bool {
        match (self.tests.get(id), self.text.get(pos)) {
            (Some(test), Some(c)) => test.accepts(*c, self.flags),
            _ => false,
        }
    }

    fn look(&self, id: usize, at: usize, positive: bool) -> bool {
        self.looks.get(id).and_then(|v| v.get(at)).copied() == Some(positive)
    }

    /// Keep threads in order of start. A later thread at the same (pc, position)
    /// has exactly the same future and can be discarded even on an epsilon cycle.
    fn scan(&mut self, p: &Program, range: Span, restart: bool, short: bool,
        allowed: &[bool], mut marks: Option<&mut Vec<bool>>) -> Result<Option<Span>> {
        let (lo, hi) = range;
        if lo > hi || hi > self.text.len() { return Ok(None); }
        let all = marks.is_some();
        let mut seen = vec![usize::MAX; p.size()];
        let mut current = Vec::new();
        let mut next = Vec::new();
        let mut best = None;
        for offset in 0..=hi - lo {
            let pos = if p.reverse { hi - offset } else { lo + offset };
            if offset == 0 || (restart && (all || best.is_none())) {
                current.push((p.start, pos));
            }
            current.reverse();
            while let Some((pc, start)) = current.pop() {
                self.work.tick()?;
                let last = seen.get_mut(pc).ok_or_else(complex)?;
                if *last == pos { continue; }
                *last = pos;
                let op = p.code.get(pc).copied().ok_or_else(complex)?;
                match op {
                    Op::Done => {
                        if let Some(ref mut v) = marks {
                            if let Some(bit) = v.get_mut(pos - lo) { *bit = true; }
                        } else if (allowed.is_empty() || allowed.get(pos - lo).copied() == Some(true))
                            && better(best, start, pos, short) {
                            best = Some((start, pos));
                            if short && start == lo { return Ok(best); }
                        }
                    }
                    Op::Split(a, b) => { current.push((b, start)); current.push((a, start)); }
                    Op::Eat(id, to) => {
                        if offset < hi - lo && self.accepts(id, if p.reverse { pos - 1 } else { pos }) {
                            next.push((to, start));
                        }
                    }
                    Op::Anchor(c, to) => {
                        if anchor(&self.text, self.flags, pos, c) { current.push((to, start)); }
                    }
                    Op::Look(id, sign, to) => {
                        if self.look(id, pos, sign) { current.push((to, start)); }
                    }
                    _ => return Err(complex()),
                }
            }
            if next.is_empty() && (!restart || (!all && best.is_some())) { break; }
            std::mem::swap(&mut current, &mut next);
        }
        Ok(best)
    }

    pub fn assertions(&mut self, programs: &[Program]) -> Result<()> {
        let len = self.text.len();
        if programs.len().saturating_mul(len + 1) > 67108864 { return Err(complex()); }
        for p in programs {
            let mut marks = vec![false; len + 1];
            self.scan(p, (0, len), true, false, &[], Some(&mut marks))?;
            self.looks.push(marks);
        }
        Ok(())
    }

    pub fn find(&mut self, p: &Program, from: usize, short: bool) -> Result<Option<Span>> {
        self.scan(p, (from, self.text.len()), true, short, &[], None)
    }

    fn viable(&mut self, p: &Program, range: Span) -> Result<Vec<bool>> {
        let mut bits = vec![false; range.1 - range.0 + 1];
        self.scan(p, range, false, false, &[], Some(&mut bits))?;
        Ok(bits)
    }

    /// The span is already known to match. Resolve each concatenation left to right,
    /// taking the preferred boundary among those where the remainder can finish.
    pub fn dissect(&mut self, e: &Expr, range: Span, groups: &mut [Option<Span>]) -> Result<()> {
        let (lo, hi) = range;
        match e {
            Expr::Group(id, body) => {
                if *id > 0 { *groups.get_mut(*id).ok_or_else(complex)? = Some(range); }
                self.dissect(body, range, groups)?;
            }
            Expr::Seq(parts) => {
                let mut at = lo;
                for (i, part) in parts.iter().enumerate() {
                    let rest = parts.get(i + 1..).ok_or_else(complex)?;
                    let end = if rest.is_empty() { hi }
                        else if matches!(part, Expr::Atom(_)) { at + 1 }
                        else if matches!(part, Expr::Anchor(_) | Expr::Look(_, _)) { at }
                        else {
                            let mut suffix = Program::new(true, false);
                            suffix.start = suffix.seq(rest, 0)?;
                            let ok = self.viable(&suffix, (at, hi))?;
                            let prefix = Program::compile(part, false, false)?;
                            self.scan(&prefix, (at, hi), false, part.short(), &ok, None)?
                                .ok_or_else(complex)?.1
                        };
                    if part.captures() { self.dissect(part, (at, end), groups)?; }
                    at = end;
                }
            }
            Expr::Alt(branches) => {
                for branch in branches {
                    let p = Program::compile(branch, false, false)?;
                    if self.scan(&p, range, false, false, &[], None)? == Some(range) {
                        return self.dissect(branch, range, groups);
                    }
                }
            }
            Expr::Repeat(body, bounds, _) if body.captures() && bounds.max != Some(0) => {
                if let Some(last) = self.last_iteration(body, *bounds, range)? {
                    self.dissect(body, last, groups)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn last_iteration(&mut self, body: &Expr, b: Bounds, range: Span) -> Result<Option<Span>> {
        let (lo, hi) = range;
        if b.min > 0 {
            if b.max == Some(1) { return Ok(Some(range)); }
            // Required repetitions split as a prefix and one final capturing copy.
            let mut prefix = Program::new(false, false);
            let earlier = Bounds { min: b.min - 1, max: b.max.map(|n| n - 1), short: b.short };
            prefix.start = prefix.repeat(body, earlier, 0)?;
            let ok = self.viable(&Program::compile(body, true, false)?, range)?;
            let at = self.scan(&prefix, range, false, b.short, &ok, None)?.ok_or_else(complex)?.1;
            return Ok(Some((at, hi)));
        }
        if lo == hi && body.short() { return Ok(None); }
        if b.max == Some(1) || lo == hi {
            let p = Program::compile(body, false, false)?;
            return self.scan(&p, range, false, false, &[], None);
        }
        // Zero minimum uses successive preferred, nonempty iterations. An
        // unbounded tail has identical viability at every iteration.
        let p = Program::compile(body, false, false)?;
        let mut at = lo;
        let mut remaining = b.max;
        let mut ok = Vec::new();
        loop {
            if remaining == Some(1) { return Ok(Some((at, hi))); }
            if remaining.is_some() || ok.is_empty() {
                remaining = remaining.map(|v| v.saturating_sub(1));
                let mut tail = Program::new(true, false);
                tail.start = tail.repeat(body, Bounds { min: 0, max: remaining, short: false }, 0)?;
                ok = self.viable(&tail, range)?;
            }
            if let Some(bit) = ok.get_mut(at - lo) { *bit = false; }
            let valid = ok.get(at - lo..).ok_or_else(complex)?;
            let end = self.scan(&p, (at, hi), false, body.short(), valid, None)?.ok_or_else(complex)?.1;
            if end == hi { return Ok(Some((at, hi))); }
            if end <= at { return Err(complex()); }
            at = end;
        }
    }

    /// Backreferences are the one case where (pc, position) does not determine
    /// the future. Charge alternatives, saved registers and comparisons to the
    /// same budget, shared by every search in one function invocation.
    pub fn backtrack(&mut self, p: &Program, from: usize, short: bool, prefs: &[bool])
        -> Result<Option<Vec<Option<Span>>>> {
        let slots = prefs.len() + 1;
        let registers = slots + p.guards;
        let mut stack = Vec::new();
        for start in from..=self.text.len() {
            self.work.spend(registers)?;
            stack.push((p.start, start, vec![None; registers]));
            let mut best = None;
            let mut result: Option<Vec<Option<Span>>> = None;
            while let Some((mut pc, mut pos, mut groups)) = stack.pop() {
                loop {
                    self.work.spend(1)?;
                    pc = match p.code.get(pc).copied().ok_or_else(complex)? {
                        Op::Done => {
                            self.work.spend(slots)?;
                            let tied = best == Some((start, pos)) && result.as_ref()
                                .map(|old| prefer_groups(&groups, old, prefs)).unwrap_or(false);
                            if tied || better(best, start, pos, short) {
                                best = Some((start, pos));
                                *groups.get_mut(0).ok_or_else(complex)? = best;
                                groups.truncate(slots);
                                result = Some(groups);
                            }
                            break;
                        }
                        Op::Split(a, b) => {
                            self.work.spend(registers)?;
                            stack.push((b, pos, groups.clone()));
                            a
                        }
                        Op::BeginLoop(guard, to) => {
                            *groups.get_mut(slots + guard).ok_or_else(complex)? = Some((pos, pos));
                            to
                        }
                        Op::Continue(guard, again, exit) => {
                            // Permit an empty first iteration for captures, but never
                            // follow another zero-width traversal around the cycle.
                            let slot = groups.get_mut(slots + guard).ok_or_else(complex)?;
                            let (first, last) = (*slot).ok_or_else(complex)?;
                            if pos == first { exit }
                            else if pos == last { break; }
                            else { *slot = Some((first, pos)); again }
                        }
                        Op::Save(id, open, to) => {
                            let slot = groups.get_mut(id).ok_or_else(complex)?;
                            let left = if open { pos } else { slot.map(|span| span.0).unwrap_or(pos) };
                            *slot = Some((left, pos));
                            to
                        }
                        Op::Eat(id, to) => {
                            if !self.accepts(id, pos) { break; }
                            pos += 1;
                            to
                        }
                        Op::Anchor(c, to) => {
                            if !anchor(&self.text, self.flags, pos, c) { break; }
                            to
                        }
                        Op::Look(id, sign, to) => {
                            if !self.look(id, pos, sign) { break; }
                            to
                        }
                        Op::Back(id, to) => {
                            let (a, b) = match groups.get(id).copied().flatten() {
                                Some(span) => span,
                                None => break,
                            };
                            let mut equal = true;
                            for i in a..b {
                                self.work.spend(1)?;
                                match (self.text.get(i), self.text.get(pos)) {
                                    (Some(x), Some(y)) if x == y || (self.flags.fold &&
                                        x.to_ascii_lowercase() == y.to_ascii_lowercase()) => pos += 1,
                                    _ => { equal = false; break; }
                                }
                            }
                            if !equal { break; }
                            to
                        }
                    };
                }
            }
            if result.is_some() { return Ok(result); }
        }
        Ok(None)
    }
}
