//! Cursors in the interpreter. The server holds them; a variable holds only
//! the name of its portal.
use super::*;
use parser::{Bound, Direction, Open};
use sql::FetchDirection;

impl<S: Spi> Frame<'_, S> {
    /// Where a cursor variable is among the variables.
    fn cursor_index(&mut self, name: &str) -> Result<usize> {
        let ty = Self::var(&mut self.vars, name)?.ty;
        if ty != Type::Text { return Err(err("42804", &format!("variable \"{}\" must be of type cursor or refcursor", name))); }
        let index = name.strip_prefix('$').and_then(|s| s.parse::<usize>().ok()).and_then(|i| i.checked_sub(1))
            .or_else(|| self.vars.iter().rposition(|v| v.name == name));
        index.ok_or_else(|| err("42601", &format!("\"{}\" is not a known variable", name)))
    }

    pub(super) fn bound_cursor(&self, index: usize) -> Option<Arc<Bound>> {
        self.bound.iter().rev().find(|b| b.0 == index).map(|b| b.1.clone())
    }

    fn portal(&mut self, name: &str) -> Result<String> {
        let index = self.cursor_index(name)?;
        self.vars.get(index).and_then(|v| types::format_text(&v.value))
            .ok_or_else(|| err("22004", &format!("cursor variable \"{}\" is null", name)))
    }

    /// Open the query of a cursor declared with one. It sees the variables of
    /// its declaration and its own arguments.
    fn open_bound(&mut self, name: &str, index: usize, cursor: &Bound, args: &[(Option<String>, String)]) -> Result<String> {
        if cursor.args.is_empty() && !args.is_empty() { return Err(err("42601", &format!("cursor \"{}\" has no arguments", name))); }
        if !cursor.args.is_empty() && args.is_empty() { return Err(err("42601", &format!("cursor \"{}\" has arguments", name))); }
        let mut values: Vec<Option<Var>> = cursor.args.iter().map(|_| None).collect();
        for (position, (named, text)) in args.iter().enumerate() {
            let slot = match named {
                Some(n) => cursor.args.iter().position(|a| a.0 == *n)
                    .ok_or_else(|| err("42601", &format!("cursor \"{}\" has no argument named \"{}\"", name, n)))?,
                None => position,
            };
            let Some((argument, spec)) = cursor.args.get(slot) else {
                return Err(err("42601", &format!("too many arguments for cursor \"{}\"", name)));
            };
            if values.get(slot).map_or(false, Option::is_some) {
                return Err(err("42601", &format!("value for parameter \"{}\" of cursor \"{}\" specified more than once", argument, name)));
            }
            let x = self.expr(text)?;
            let mut v = self.spi.declare(argument, spec)?;
            assign(self.spi, &mut v, x.ty, &x.value)?;
            if let Some(out) = values.get_mut(slot) { *out = Some(v); }
        }
        let mut scope: Vec<Var> = self.vars.iter().take(index.saturating_add(1)).cloned().collect();
        for value in values {
            scope.push(value.ok_or_else(|| err("42601", &format!("not enough arguments for cursor \"{}\"", name)))?);
        }
        let current = self.vars.get(index).and_then(|v| types::format_text(&v.value));
        let portal = self.spi.open(current.as_deref(), &cursor.query, &scope, false, cursor.scroll)?;
        self.store_portal(index, &portal)?;
        Ok(portal)
    }

    fn store_portal(&mut self, index: usize, portal: &str) -> Result<()> {
        if let Some(v) = self.vars.get_mut(index) {
            assign(self.spi, v, Type::Text, &Value::Text(portal.to_string()))?;
        }
        Ok(())
    }

    pub(super) fn open(&mut self, name: &str, open: &Open) -> Result<()> {
        let index = self.cursor_index(name)?;
        match (open, self.bound_cursor(index)) {
            (Open::Bound(args), Some(cursor)) => { self.open_bound(name, index, &cursor, args)?; }
            (Open::Bound(_), None) => return Err(err("42601", "syntax error at or near \";\"")),
            (Open::Query(..), Some(_)) => return Err(err("42601", "syntax error at or near \"for\"")),
            (Open::Query(scroll, q), None) => {
                let current = self.vars.get(index).and_then(|v| types::format_text(&v.value));
                let portal = if q.dynamic {
                    let text = types::format_text(&self.expr(&q.text)?.value)
                        .ok_or_else(|| err("22004", "query string argument of EXECUTE is null"))?;
                    let mut args = Vec::new();
                    for arg in &q.args { args.push(self.expr(arg)?); }
                    self.spi.open(current.as_deref(), &text, &args, true, *scroll)?
                } else {
                    self.spi.open(current.as_deref(), &q.text, &self.vars, false, *scroll)?
                };
                self.store_portal(index, &portal)?;
            }
        }
        Ok(())
    }

    fn position(&mut self, text: &str) -> Result<i64> {
        let v = self.expr(text)?;
        match self.spi.coerce(&v.value, v.ty, Type::Int8, None)? {
            Value::Int8(n) => Ok(n),
            _ => Err(err("22004", "relative or absolute cursor position is null")),
        }
    }

    /// `FETCH`, and `MOVE` when there are no targets.
    pub(super) fn fetch(&mut self, name: &str, direction: &Direction, into: &[String]) -> Result<()> {
        let portal = self.portal(name)?;
        let direction = match direction {
            Direction::Forward(n) => FetchDirection::Forward(n.as_ref().map(|n| self.position(n)).transpose()?),
            Direction::Backward(n) => FetchDirection::Backward(n.as_ref().map(|n| self.position(n)).transpose()?),
            Direction::Absolute(n) => FetchDirection::Absolute(self.position(n)?),
            Direction::Relative(n) => FetchDirection::Relative(self.position(n)?),
        };
        let rows = self.spi.fetch(&portal, direction, into.is_empty())?;
        self.count = rows.count;
        self.found(rows.count > 0);
        if !into.is_empty() {
            self.into(into, &rows.columns, rows.rows.first().map_or(&[], |r| r.as_slice()))?;
        }
        Ok(())
    }

    pub(super) fn close(&mut self, name: &str) -> Result<()> {
        let portal = self.portal(name)?;
        self.spi.close(&portal)
    }

    /// The cursor and arguments of `FOR r IN name [(args)]`, if the source of
    /// the loop names a variable rather than being a query.
    pub(super) fn loop_cursor(&mut self, text: &str) -> Result<Option<(String, usize, Vec<(Option<String>, String)>)>> {
        let mut p = parser::Cursor::new(text)?;
        if matches!(p.word(0), "select" | "with" | "values" | "table" | "insert" | "update" | "delete" | "merge" | "(") {
            return Ok(None);
        }
        let Ok(name) = p.id() else { return Ok(None); };
        let Some(index) = self.vars.iter().rposition(|v| v.name == name) else { return Ok(None); };
        if !matches!(p.word(0), "" | "(") { return Ok(None); }
        let args = p.cursor_arguments()?;
        if !p.word(0).is_empty() { return Err(p.bad()); }
        if self.bound_cursor(index).is_none() {
            return Err(err("42601", "cursor FOR loop must use a bound cursor variable"));
        }
        Ok(Some((name, index, args)))
    }

    /// `FOR r IN name`: open, fetch a row at a time, close. `r` is a record
    /// of the loop's own.
    pub(super) fn cursor_loop(&mut self, label: &str, names: &[String], body: &Body,
                              name: &str, index: usize, args: &[(Option<String>, String)]) -> Result<Flow> {
        let Some(cursor) = self.bound_cursor(index) else { return Ok(Flow::Next); };
        let unnamed = self.vars.get(index).map_or(true, |v| v.value.is_null());
        let portal = self.open_bound(name, index, &cursor, args).map_err(|mut e| {
            if e.context.is_none() {
                e.context = Some(format!("PL/pgSQL function {} line {} at FOR over cursor", self.signature, self.line));
            }
            e
        })?;
        if let Some(record) = names.first() {
            let v = self.spi.declare(record, "record")?;
            self.vars.push(v);
        }
        self.spi.pin(&portal, true);
        let done = self.fetch_loop(label, names, body, &portal);
        self.spi.pin(&portal, false);
        // After an error the cursor may be one that an earlier COMMIT kept.
        let closed = self.spi.close(&portal);
        let (result, ran) = done?;
        closed?;
        if unnamed {
            if let Some(v) = self.vars.get_mut(index) { v.value = Value::Null; }
        }
        self.found(ran);
        Ok(result)
    }

    /// Run `body` for each row of the cursor, and say whether there was one.
    fn fetch_loop(&mut self, label: &str, names: &[String], body: &Body, portal: &str) -> Result<(Flow, bool)> {
        let mut ran = false;
        loop {
            self.spi.check()?;
            let rows = self.spi.fetch(portal, FetchDirection::Forward(Some(1)), false)?;
            let Some(row) = rows.rows.first() else { break; };
            self.into(names, &rows.columns, row)?;
            ran = true;
            match self.body(body)? {
                Flow::Next => {}
                Flow::Jump(exit, l) if l.is_empty() || l == label => if exit { break; },
                flow => return Ok((flow, ran)),
            }
        }
        Ok((Flow::Next, ran))
    }
}
