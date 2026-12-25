//! The session's open cursors. SQL `DECLARE` and PL/pgSQL `OPEN` share one
//! namespace. A cursor holds its whole result, materialized under the snapshot
//! of the statement that opened it, so it never touches the heap again. It
//! ends with its transaction unless it is `WITH HOLD`, and a rollback drops
//! what the rolled-back work opened. Positions are never undone.
use super::*;
use std::sync::{Arc, Mutex, MutexGuard};
use sql::{DeclareCursor, FetchDirection, Select};

/// A handle shared by the session, its engine and the frames of its routines.
#[derive(Clone, Default)]
pub struct Cursors(Arc<Mutex<State>>);

/// What a statement may have to restore when it reruns.
#[derive(Clone, Default)]
pub(super) struct State {
    open: BTreeMap<String, Cursor>,
    /// Numbers each open, so a savepoint can tell what came after it.
    made: u64,
    unnamed: u64,
}

struct Answer {
    columns: Vec<Column>,
    types: Vec<Type>,
    values: Vec<Row>,
    text: Vec<Vec<Option<String>>>,
    updatable: Option<Arc<current_of::Updatable>>,
}

#[derive(Clone)]
struct Cursor {
    answer: Arc<Answer>,
    at: Position,
    hold: bool,
    binary: bool,
    /// Opened by the transaction in progress.
    current: bool,
    made: u64,
    /// A fetch failed: PostgreSQL never runs that portal again.
    failed: bool,
    /// A loop runs over it, so it outlives the transaction and can't be closed.
    pinned: bool,
    statement: String,
    created: i64,
    /// Counts the rows against the server's memory until the cursor closes.
    _memory: Arc<crate::memory::Meter>,
}

/// What `OPEN` and `DECLARE` choose for a cursor.
struct Options {
    scroll: bool,
    hold: bool,
    binary: bool,
    statement: String,
    created: i64,
}

/// One row of `pg_cursors`.
pub(super) struct Listed {
    pub name: String,
    pub statement: String,
    pub hold: bool,
    pub binary: bool,
    pub scroll: bool,
    pub created: i64,
}

/// Where a cursor is: 0 is before the first of `len` rows, `len + 1` after
/// the last. The moves below follow PostgreSQL's `PortalRunSelect` and
/// `DoPortalRunFetch`, including which of them need `SCROLL`.
#[derive(Clone, Copy)]
struct Position {
    row: usize,
    len: usize,
    scroll: bool,
}

fn forward_only() -> SqlError {
    SqlError::new("55000", "cursor can only scan forward".to_string())
        .with_hint("Declare it with SCROLL option to enable backward scan.".to_string())
}

impl Position {
    fn after(&self) -> usize { self.len.saturating_add(1) }

    /// Move over `count` rows (`None` is all), collecting the indexes passed.
    fn run(&mut self, forward: bool, count: Option<usize>, out: &mut Option<&mut Vec<usize>>) -> Result<usize, SqlError> {
        if !forward && !self.scroll { return Err(forward_only()); }
        if count == Some(0) || (if forward { self.row >= self.after() } else { self.row == 0 }) { return Ok(0); }
        let available = if forward { self.len.saturating_sub(self.row) } else { self.row.saturating_sub(1) };
        let take = count.map_or(available, |n| n.min(available));
        let start = self.row;
        if let Some(out) = out {
            for step in 1..=take {
                let row = if forward { start.saturating_add(step) } else { start.saturating_sub(step) };
                out.push(row.saturating_sub(1));
            }
        }
        self.row = if count.map_or(true, |n| take < n) { if forward { self.after() } else { 0 } }
            else if forward { start.saturating_add(take) } else { start.saturating_sub(take) };
        Ok(take)
    }

    fn rewind(&mut self) -> Result<(), SqlError> {
        if self.row != 0 && !self.scroll { return Err(forward_only()); }
        self.row = 0;
        Ok(())
    }

    fn go(&mut self, direction: FetchDirection, is_move: bool, mut out: Option<&mut Vec<usize>>) -> Result<usize, SqlError> {
        let size = |n: i64| usize::try_from(n.unsigned_abs()).unwrap_or(usize::MAX);
        let (forward, count) = match direction {
            FetchDirection::Forward(n) => (n.map_or(true, |n| n >= 0), n.map(size)),
            FetchDirection::Backward(n) => (n.map_or(false, |n| n < 0), n.map(size)),
            FetchDirection::Relative(0) => (true, Some(0)),
            FetchDirection::Relative(n) => {
                if size(n) > 1 { self.run(n > 0, Some(size(n).saturating_sub(1)), &mut None)?; }
                return self.run(n > 0, Some(1), &mut out);
            }
            FetchDirection::Absolute(0) => {
                self.rewind()?;
                return Ok(0);
            }
            FetchDirection::Absolute(n) if n > 0 => {
                let target = size(n);
                if target.saturating_sub(1) <= self.row.min(self.len) / 2 {
                    self.rewind()?;
                    if target > 1 { self.run(true, Some(target.saturating_sub(1)), &mut None)?; }
                } else if target <= self.row {
                    self.run(false, Some(self.row.saturating_sub(target).saturating_add(1)), &mut None)?;
                } else if target > self.row.saturating_add(1) {
                    self.run(true, Some(target.saturating_sub(self.row).saturating_sub(1)), &mut None)?;
                }
                return self.run(true, Some(1), &mut out);
            }
            FetchDirection::Absolute(n) => {
                self.run(true, None, &mut None)?;
                if size(n) > 1 { self.run(false, Some(size(n).saturating_sub(1)), &mut None)?; }
                return self.run(false, Some(1), &mut out);
            }
        };
        // A zero count fetches the current row again.
        if count == Some(0) {
            let on_row = self.row >= 1 && self.row <= self.len;
            if is_move { return Ok(usize::from(on_row)); }
            if on_row {
                self.run(false, Some(1), &mut None)?;
                return self.run(true, Some(1), &mut out);
            }
        }
        if is_move && !forward && count.is_none() {
            let passed = self.row.saturating_sub(1).min(self.len);
            self.rewind()?;
            return Ok(passed);
        }
        self.run(forward, count, &mut out)
    }
}

fn unknown(name: &str) -> SqlError {
    SqlError::new("34000", format!("cursor \"{}\" does not exist", name))
}

impl Cursors {
    fn lock(&self) -> MutexGuard<'_, State> { self.0.lock().unwrap_or_else(|e| e.into_inner()) }

    pub fn contains(&self, name: &str) -> bool { self.lock().open.contains_key(name) }

    pub fn columns(&self, name: &str) -> Option<Vec<Column>> {
        self.lock().open.get(name).map(|c| c.answer.columns.clone())
    }

    /// Whether `DECLARE BINARY` opened it.
    pub fn binary(&self, name: &str) -> bool { self.lock().open.get(name).map_or(false, |c| c.binary) }

    fn open(&self, name: &str, answer: Answer, options: Options) -> Result<(), SqlError> {
        let mut state = self.lock();
        if state.open.contains_key(name) {
            return Err(SqlError::new("42P03", format!("cursor \"{}\" already exists", name)));
        }
        let memory = Arc::<crate::memory::Meter>::default();
        memory.add(crate::memory::rows_bytes(&answer.values).saturating_add(crate::memory::text_bytes(&answer.text)))?;
        state.made = state.made.saturating_add(1);
        let made = state.made;
        let at = Position { row: 0, len: answer.values.len(), scroll: options.scroll };
        state.open.insert(name.to_string(), Cursor { answer: Arc::new(answer), at, hold: options.hold,
            binary: options.binary, current: true, made, failed: false, pinned: false, statement: options.statement, created: options.created, _memory: memory });
        Ok(())
    }

    fn walk(&self, name: &str, direction: FetchDirection, is_move: bool) -> Result<(Arc<Answer>, Vec<usize>, usize), SqlError> {
        let mut state = self.lock();
        let cursor = state.open.get_mut(name).ok_or_else(|| unknown(name))?;
        if cursor.failed {
            return Err(SqlError::new("55000", format!("portal \"{}\" cannot be run", name)));
        }
        let mut rows = Vec::new();
        let out = if is_move { None } else { Some(&mut rows) };
        match cursor.at.go(direction, is_move, out) {
            Ok(count) => Ok((cursor.answer.clone(), rows, count)),
            Err(e) => {
                cursor.failed = true;
                Err(e)
            }
        }
    }

    /// `FETCH` and `MOVE`.
    pub fn fetch(&self, name: &str, direction: FetchDirection, is_move: bool) -> Result<QueryResult, SqlError> {
        let (answer, rows, count) = self.walk(name, direction, is_move)?;
        if is_move { return Ok(QueryResult::command(format!("MOVE {}", count))); }
        Ok(QueryResult {
            columns: Some(answer.columns.clone()),
            rows: rows.iter().filter_map(|&i| answer.text.get(i).cloned()).collect(),
            typed_rows: rows.iter().filter_map(|&i| answer.values.get(i).cloned()).collect(),
            tag: format!("FETCH {}", count),
            notices: Vec::new(),
        })
    }

    /// PL/pgSQL `FETCH` and `MOVE`: typed rows under their column types, and
    /// the number of rows passed.
    pub(super) fn step(&self, name: &str, direction: FetchDirection, is_move: bool) -> Result<plpgsql::Rows, SqlError> {
        let (answer, rows, count) = self.walk(name, direction, is_move)?;
        Ok(plpgsql::Rows {
            columns: answer.columns.iter().zip(&answer.types).map(|(c, t)| (c.name.clone(), *t)).collect(),
            rows: rows.iter().filter_map(|&i| answer.values.get(i).cloned()).collect(),
            count,
        })
    }

    /// Where `WHERE CURRENT OF` finds the cursor.
    pub(super) fn place(&self, name: &str) -> Result<current_of::Place, SqlError> {
        let state = self.lock();
        let c = state.open.get(name).ok_or_else(|| unknown(name))?;
        let row = c.at.row.checked_sub(1).filter(|&i| i < c.at.len);
        Ok(current_of::Place { held: c.hold && !c.current, row, updatable: c.answer.updatable.clone() })
    }

    pub fn close(&self, name: &str) -> bool { self.lock().open.remove(name).is_some() }

    /// A PL/pgSQL loop over the cursor starts or ends.
    pub(super) fn pin(&self, name: &str, on: bool) {
        if let Some(c) = self.lock().open.get_mut(name) { c.pinned = on; }
    }

    fn pinned(&self, name: &str) -> bool { self.lock().open.get(name).map_or(false, |c| c.pinned) }

    pub fn close_all(&self) { self.lock().open.clear(); }

    /// A cursor that nobody can name takes a number, too.
    pub(super) fn count_unnamed(&self) {
        let mut state = self.lock();
        state.unnamed = state.unnamed.saturating_add(1);
    }

    /// The next free `<unnamed portal n>`.
    fn unnamed(&self) -> String {
        let mut state = self.lock();
        loop {
            state.unnamed = state.unnamed.saturating_add(1);
            let name = format!("<unnamed portal {}>", state.unnamed);
            if !state.open.contains_key(&name) { return name; }
        }
    }

    pub(super) fn mark(&self) -> u64 { self.lock().made }

    /// Drop what was opened after `mark`.
    pub(super) fn rewind(&self, mark: u64) { self.lock().open.retain(|_, c| c.made <= mark); }

    /// Whether the transaction in progress declared a cursor WITH HOLD.
    pub(super) fn holding_current(&self) -> bool { self.lock().open.values().any(|c| c.hold && c.current) }

    /// The transaction is over.
    pub(super) fn end(&self, commit: bool) {
        self.lock().open.retain(|_, c| {
            let keep = c.pinned || if commit { c.hold } else { !c.current };
            c.current = false;
            keep
        });
    }

    /// The whole state, if any cursor is open, for a statement that may rerun.
    pub(super) fn save(&self) -> Option<State> {
        let state = self.lock();
        if state.open.is_empty() { None } else { Some(state.clone()) }
    }

    pub(super) fn restore(&self, saved: State) { *self.lock() = saved; }

    pub(super) fn list(&self) -> Vec<Listed> {
        self.lock().open.iter().map(|(name, c)| Listed { name: name.clone(), statement: c.statement.clone(),
            hold: c.hold, binary: c.binary, scroll: c.at.scroll, created: c.created }).collect()
    }
}

/// PostgreSQL scans `VALUES` as one list, which can be read backwards. A
/// single row is a SELECT of `column1`, …
pub(super) fn is_values(s: &Select) -> bool {
    if let Some(set) = &s.set { return set.rows.is_some(); }
    s.from.is_empty() && s.items.iter().enumerate().all(|(i, item)|
        matches!(item, SelectItem::Expr { alias: Some(a), .. } if a.strip_prefix("column")
            .and_then(|n| n.parse::<usize>().ok()) == i.checked_add(1)))
}

impl Engine {
    /// The handle the server keeps, to reach cursors without the engine.
    pub fn cursors(&self) -> Cursors { self.temporary.cursors.clone() }
    pub fn statements(&self) -> crate::PreparedList { self.temporary.statements.clone() }

    fn result_of(&self, s: &Select) -> Result<(Answer, bool), SqlError> {
        // A query that cannot also say where its rows are is not updatable.
        let found = self.updatable_query(s)?.and_then(|(augmented, tables, locked)| {
            let plan = self.plan(&augmented, None, None).ok()?;
            if !plan.scans_only() { return None; }
            Some((plan, tables, locked))
        });
        let (plan, extra) = match found {
            Some((plan, tables, locked)) => (plan, Some((tables, locked))),
            None => (self.plan(s, None, None)?, None),
        };
        let mut values = plan.execute(&query::Execution::new(self), &[])?;
        let mut columns = self.result_columns(&plan);
        let mut text = self.text_rows(&columns, &values);
        let mut types: Vec<Type> = plan.targets.iter().map(|t| t.bound.ty).collect();
        let backward = s.locks.is_empty() && (is_values(s) || plan.backward());
        let updatable = extra.map(|(tables, locked)| -> Result<_, SqlError> {
            let width = columns.len().saturating_sub(tables.len().saturating_mul(2));
            let rows: Vec<Vec<(Option<String>, Option<String>)>> = text.iter_mut().map(|r| {
                let hidden = r.split_off(width.min(r.len()));
                hidden.chunks(2).map(|p| (p.first().cloned().flatten(), p.get(1).cloned().flatten())).collect()
            }).collect();
            for r in &mut values { r.truncate(width); }
            columns.truncate(width);
            types.truncate(width);
            let sources: std::collections::BTreeSet<u32> = rows.iter().flatten()
                .filter_map(|(oid, _)| oid.as_ref()?.parse().ok()).collect();
            let db = self.tx()?;
            let files = sources.into_iter().map(|rel| (rel, db.relation_file(rel))).collect();
            Ok(Arc::new(current_of::Updatable { tables, locked, rows, files }))
        }).transpose()?;
        Ok((Answer { columns, types, values, text, updatable }, backward))
    }

    pub(super) fn declare_cursor(&mut self, d: &DeclareCursor) -> Result<QueryResult, SqlError> {
        let Statement::Select(s) = d.query.as_ref() else {
            return Err(SqlError::new("0A000", "DECLARE CURSOR must not contain data-modifying statements in WITH".to_string()));
        };
        if let Some(lock) = s.locks.first() {
            let clause = match lock.strength { 0 => "FOR KEY SHARE", 1 => "FOR SHARE", 2 => "FOR NO KEY UPDATE", _ => "FOR UPDATE" };
            let refused = if d.hold {
                Some(("0A000", "CURSOR WITH HOLD", "supported", "Holdable"))
            } else if d.scroll == Some(true) {
                Some(("0A000", "SCROLL CURSOR", "supported", "Scrollable"))
            } else if d.insensitive {
                Some(("42P11", "INSENSITIVE CURSOR", "valid", "Insensitive"))
            } else { None };
            if let Some((code, what, verdict, kind)) = refused {
                return Err(SqlError::new(code, format!("DECLARE {} ... {} is not {}", what, clause, verdict))
                    .with_detail(format!("{} cursors must be READ ONLY.", kind)));
            }
        }
        // Analysis errors come before the block check, execution errors after.
        self.plan(s, None, None)?;
        if !d.hold && !self.explicit && !self.implicit_block && !self.stack.nested() {
            return Err(SqlError::new("25P01", "DECLARE CURSOR can only be used in transaction blocks".to_string()));
        }
        if self.temporary.cursors.contains(&d.name) {
            return Err(SqlError::new("42P03", format!("cursor \"{}\" already exists", d.name)));
        }
        // The cursor counts its rows itself.
        let mark = self.memory.mark();
        let (answer, backward) = self.result_of(s)?;
        self.memory.release(mark);
        let options = Options { scroll: d.scroll.unwrap_or(backward), hold: d.hold, binary: d.binary,
            statement: d.source.clone(), created: self.stmt_start };
        self.temporary.cursors.open(&d.name, answer, options)?;
        Ok(QueryResult::command("DECLARE CURSOR".to_string()))
    }

    pub(super) fn close_cursor(&mut self, name: Option<&str>) -> Result<QueryResult, SqlError> {
        let Some(name) = name else {
            self.temporary.cursors.close_all();
            return Ok(QueryResult::command("CLOSE CURSOR ALL".to_string()));
        };
        if self.temporary.cursors.pinned(name) {
            return Err(SqlError::new("24000", format!("cannot drop pinned portal \"{}\"", name)));
        }
        if !self.temporary.cursors.close(name) { return Err(unknown(name)); }
        Ok(QueryResult::command("CLOSE CURSOR".to_string()))
    }

    pub(super) fn pin_cursor(&mut self, name: &str, on: bool) { self.temporary.cursors.pin(name, on); }

    /// PL/pgSQL `OPEN`. The query's variables are already the parameters.
    /// `None` picks an unnamed portal; the chosen name is returned.
    pub(super) fn open_query(&mut self, name: Option<&str>, text: &str, statement: &Statement,
                             scroll: Option<bool>) -> Result<String, SqlError> {
        if let Some(name) = name {
            if self.temporary.cursors.contains(name) {
                return Err(SqlError::new("42P03", format!("cursor \"{}\" already in use", name)));
            }
        }
        let (answer, backward) = match statement {
            Statement::Select(s) => {
                if scroll == Some(true) && !s.locks.is_empty() {
                    return Err(SqlError::new("0A000", "DECLARE SCROLL CURSOR ... FOR UPDATE is not supported".to_string())
                        .with_detail("Scrollable cursors must be READ ONLY.".to_string()));
                }
                self.result_of(s)?
            }
            other => {
                let rows = self.spi_statement(other)?;
                if rows.columns.is_empty() {
                    let command = text.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
                    return Err(SqlError::new("42P11", format!("cannot open {} query as cursor", command)));
                }
                let columns: Vec<Column> = rows.columns.iter().map(|(name, ty)| Column { name: name.clone(),
                    type_oid: ty.oid(), type_size: ty.size(), type_modifier: -1, table_oid: 0, column_number: 0 }).collect();
                let types = rows.columns.iter().map(|c| c.1).collect();
                let text = self.text_rows(&columns, &rows.rows);
                (Answer { columns, types, values: rows.rows, text, updatable: None }, false)
            }
        };
        let name = name.map_or_else(|| self.temporary.cursors.unnamed(), str::to_string);
        let options = Options { scroll: scroll.unwrap_or(backward), hold: false, binary: false,
            statement: text.to_string(), created: self.stmt_start };
        self.temporary.cursors.open(&name, answer, options)?;
        Ok(name)
    }
}
