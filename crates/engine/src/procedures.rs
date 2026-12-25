//! `CALL` and `DO` that may end the transaction they run in, and `CALL` from
//! PL/pgSQL, which assigns the output parameters.
//!
//! Whoever owns the transaction lends a `Turn`. The top one is the server's,
//! which commits and begins again. A procedure that calls another one passes
//! on a `Frame`, which gives the transaction back to its own engine first.
//! Without a `Turn` the code runs inside of a transaction that isn't its to
//! end, as in a function or a transaction block.
use super::*;
use functions_user::{Plans, Runtime};
use plpgsql::{Nest, Rows, Spi, Utility, Var};

/// Ends the transaction in progress and begins the next one.
pub trait Turn {
    /// `db` holds the transaction. When this returns without an error, it
    /// holds a new one, and the definitions, settings and session state that
    /// go with it. After an error it may have none.
    fn turn(&mut self, db: &mut Engine, commit: bool, chain: bool) -> Result<(), SqlError>;
}

/// How often the running code is inside of something that must not see its
/// transaction end.
#[derive(Clone, Copy, Default)]
pub(super) struct Guard {
    subtransactions: usize,
    loops: usize,
}

/// The command name of a statement that begins or ends a transaction.
pub(super) fn control(stmt: &Statement) -> Option<&'static str> {
    Some(match stmt {
        Statement::Commit | Statement::Chain(true) => "COMMIT",
        Statement::Rollback | Statement::Chain(false) => "ROLLBACK",
        Statement::RollbackTo(_) => "ROLLBACK TO SAVEPOINT",
        Statement::Savepoint(_) => "SAVEPOINT",
        Statement::Release(_) => "RELEASE SAVEPOINT",
        Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly | Statement::BeginReadWrite => "BEGIN",
        Statement::TwoPhase(sql::TwoPhase::Prepare, _) => "PREPARE TRANSACTION",
        Statement::TwoPhase(sql::TwoPhase::Commit, _) => "COMMIT PREPARED",
        Statement::TwoPhase(sql::TwoPhase::Rollback, _) => "ROLLBACK PREPARED",
        _ => return None,
    })
}

/// What PL/pgSQL code runs against: the engine, and maybe the right to end
/// its transaction.
pub(super) struct Session<'a> {
    db: &'a mut Engine,
    turn: Option<&'a mut (dyn Turn + 'a)>,
    guard: Guard,
}

/// The turn of a procedure that another one called.
struct Frame<'a> {
    parent: &'a mut Engine,
    turn: &'a mut (dyn Turn + 'a),
}

impl Turn for Frame<'_> {
    fn turn(&mut self, db: &mut Engine, commit: bool, chain: bool) -> Result<(), SqlError> {
        self.parent.take_frame(db);
        turn_over(self.parent, self.turn, commit, chain)?;
        let mut next = self.parent.callee(db.stack);
        *next.batch.get_mut() = self.parent.batch.get_mut().take();
        *db = next;
        Ok(())
    }
}

/// End the transaction of `db`, keeping what belongs to the running code.
fn turn_over(db: &mut Engine, turn: &mut dyn Turn, commit: bool, chain: bool) -> Result<(), SqlError> {
    let kept = Kept { stack: db.stack, stmt_start: db.stmt_start, locals: std::mem::take(&mut db.locals),
        params: db.params.take(), runtime: db.runtime.clone(), plans: db.plans.clone() };
    let result = turn.turn(db, commit, chain);
    db.stack = kept.stack;
    db.stmt_start = kept.stmt_start;
    db.locals = kept.locals;
    db.params = kept.params;
    db.runtime = kept.runtime;
    db.plans = kept.plans;
    // The definitions may be older or newer ones than those of the plans.
    db.current();
    result
}

struct Kept {
    stack: functions_user::CallStack,
    stmt_start: i64,
    locals: Vec<String>,
    params: Option<params::Parameters>,
    runtime: Runtime,
    plans: Plans,
}

/// The program of a `DO` in the statement `src`, where an error has its position.
pub(super) fn program(body: &str, src: &str) -> Result<plpgsql::Program, SqlError> {
    plpgsql::parse(body).map_err(|mut e| {
        e.position = e.position.and_then(|p| src.find(body).and_then(|at| at.checked_add(p)));
        e
    })
}

/// Run the body of a `DO`.
pub(super) fn block(db: &mut Engine, program: &plpgsql::Program, turn: Option<&mut dyn Turn>, guard: Guard) -> Result<(), SqlError> {
    let mut session = Session::new(db, turn, guard);
    plpgsql::execute(&mut session, program, Vec::new(), &plpgsql::Routine::default(), "inline_code_block").map(|_| ())
}

impl<'a> Session<'a> {
    pub(super) fn new<'t: 'a>(db: &'a mut Engine, turn: Option<&'a mut (dyn Turn + 't)>, guard: Guard) -> Session<'a> {
        let turn = match turn { Some(t) => { let t: &'a mut (dyn Turn + 'a) = t; Some(t) } None => None };
        Session { db, turn, guard }
    }

    fn statement(&mut self, text: &str) -> Result<(Rows, Vec<String>), SqlError> {
        // Code called from an exception block can't end its transaction.
        let turn: Option<&mut dyn Turn> = match &mut self.turn {
            Some(t) if self.guard.subtransactions == 0 => Some(&mut **t),
            _ => None,
        };
        match sql::parse_in(text, Some(&self.db.settings.database))?.pop() {
            Some(Statement::Call(e)) => {
                self.db.settings.note_query();
                self.db.call_out(&e, turn, self.guard)
            }
            Some(Statement::Routine(src)) => {
                self.db.settings.note_query();
                self.db.do_block(&src, turn, self.guard)?;
                Ok((Rows::default(), Vec::new()))
            }
            _ => Err(SqlError::new("42601", "expected a procedure call".to_string())),
        }
    }
}

impl Engine {
    /// Take back the transaction and the state of the session from `child`,
    /// a routine that this engine called.
    fn take_frame(&mut self, child: &mut Engine) {
        *self.batch.get_mut() = child.batch.get_mut().take();
        child.settings.settle();
        self.settings.adopt(&child.settings, &[], false);
        self.settings.settle();
        child.absorb();
        self.take_back(child);
    }

    fn do_block(&mut self, src: &str, turn: Option<&mut dyn Turn>, guard: Guard) -> Result<(), SqlError> {
        let Utility::Do(body) = plpgsql::parse_utility(src)? else {
            return Err(SqlError::new("42601", "expected a DO block".to_string()));
        };
        let program = program(&body, src)?;
        let marker = 0u8;
        let saved = self.stack;
        self.stack = saved.enter(&marker)?;
        let result = block(self, &program, turn, guard);
        self.stack = saved;
        result
    }

    /// Run the procedure that `b` calls. It may end transactions if there is
    /// a `turn`, unless it changes settings or the role for its duration.
    fn perform(&mut self, b: &Bound, turn: Option<&mut dyn Turn>, guard: Guard) -> Result<Vec<Row>, SqlError> {
        let (id, values, types) = self.call_arguments(&Execution::new(self), b, &[], &[])?;
        let plain = self.objects.functions.get(&id).map_or(false, |f| f.config.is_empty() && !f.definer && f.language == "plpgsql");
        let Some(turn) = turn.filter(|_| plain) else { return self.invoke_with(id, values, types, Vec::new(), Default::default()); };
        let marker = 0u8;
        let stack = self.stack.enter(&marker)?;
        self.check_cancel()?;
        self.refresh()?;
        let mut child = self.callee(stack);
        *child.batch.get_mut() = self.batch.get_mut().take();
        let mut frame = Frame { parent: self, turn };
        let result = child.invoke_inner(id, values, types, Vec::new(), Some(&mut frame), guard, Vec::new());
        if result.is_ok() { self.take_frame(&mut child); } else { *self.batch.get_mut() = child.batch.get_mut().take(); }
        result
    }

    /// `CALL` from PL/pgSQL. Every output parameter needs a variable.
    fn call_out(&mut self, e: &sql::Expr, turn: Option<&mut dyn Turn>, guard: Guard) -> Result<(Rows, Vec<String>), SqlError> {
        let b = self.procedure(e)?;
        let f = self.called(&b)?;
        let columns = f.outputs.clone();
        let sources = match &e.kind { ExprKind::Function { args, .. } => args.as_slice(), _ => &[] };
        let mut targets = Vec::new();
        for (i, a) in f.args.iter().enumerate().filter(|(_, a)| a.mode == "out" || a.mode == "inout") {
            let named = sources.iter().find_map(|s| match &s.kind {
                ExprKind::Function { name, args, .. } if name.strip_prefix("\0named:") == Some(a.name.as_str()) => args.first(),
                _ => None,
            });
            let source = named.or_else(|| sources.get(i));
            // A variable of another type would need a cast, and isn't a target.
            let target = source.and_then(|s| self.variable(s)).filter(|(_,ty)| a.declared.poly != 0 || ty.map_or(true,|oid| oid == a.ty.oid()));
            targets.push(target.map(|(name,_)| name).ok_or_else(|| {
                let label = if a.name.is_empty() { i.saturating_add(1).to_string() } else { format!("\"{}\"", a.name) };
                SqlError::new("42601", format!("procedure parameter {} is an output parameter but corresponding argument is not writable", label))
            })?);
        }
        let rows = self.perform(&b, turn, guard)?;
        Ok((Rows { columns, count: rows.len(), rows }, targets))
    }

    /// The name of the PL/pgSQL variable, or field of one, that `e` is, and
    /// the OID of its type.
    fn variable(&self, e: &sql::Expr) -> Option<(String,Option<u32>)> {
        let name = match &e.kind {
            ExprKind::Column { table: Some(t), name } => format!("{}.{}", t, name),
            ExprKind::Column { table: None, name } => name.clone(),
            ExprKind::Param(n) => format!("${}", n),
            _ => return None,
        };
        let place = match &e.kind {
            ExprKind::Param(n) => Some((*n as usize).checked_sub(1)?),
            _ => Some(self.locals.iter().position(|l| l == &name)?),
        };
        let ty = place.and_then(|i| self.params.as_ref()?.oid(i));
        Some((name,ty))
    }

    /// Whether `statement` may end transactions, if the server lets it.
    pub fn turns(statement: &Statement) -> bool {
        match statement {
            Statement::Call(_) => true,
            Statement::Routine(src) => plpgsql::Cursor::new(src).map_or(false, |c| c.word(0) == "do"),
            _ => false,
        }
    }

    /// Run a statement for which `turns` is true, outside of a transaction
    /// block. It can't be undone as a whole: after an error the caller rolls
    /// back the transaction that is open by then.
    pub fn execute_turning(&mut self, statement: &Statement, params: Option<(&[u32], Vec<Value>)>, turn: &mut dyn Turn)
        -> Result<QueryResult, SqlError> {
        self.runtime.take_notices();
        self.stmt_start = micros()?;
        self.patterns = std::sync::Mutex::new(regex::Cache::new(32));
        self.zone_memo = std::sync::Mutex::new(None);
        self.memory.clear();
        self.begin_batch()?;
        self.dirty = true;
        self.params = params.map(|(oids, values)| params::Parameters::new(oids.to_vec(), values));
        let result = self.turning(statement, turn).and_then(|mut result| {
            self.check_cancel()?;
            self.finish_turn()?;
            result.notices.extend(self.runtime.take_notices());
            Ok(result)
        });
        self.params = None;
        self.memory.clear();
        if result.is_ok() { self.settings.settle(); } else {
            self.settings.discard_live();
            self.stale = true;
        }
        result
    }

    /// An engine with the same definitions and nothing else, to stand in
    /// while this one is elsewhere.
    pub fn hollow(&self) -> Engine { self.schema().0 }

    /// Before the transaction ends: the definitions are the ones to publish.
    pub fn finish_turn(&mut self) -> Result<(), SqlError> {
        self.dirty = true;
        self.runtime.changed();
        self.refresh()
    }

    fn turning(&mut self, statement: &Statement, turn: &mut dyn Turn) -> Result<QueryResult, SqlError> {
        self.settings.note_query();
        let e = match statement {
            Statement::Call(e) => e,
            Statement::Routine(src) => {
                self.do_block(src, Some(turn), Guard::default())?;
                return Ok(QueryResult::command("DO".to_string()));
            }
            _ => return Err(SqlError::new("42601", "expected a procedure call".to_string())),
        };
        let b = self.procedure(e)?;
        let columns = self.call_columns(e)?;
        let rows = self.perform(&b, Some(turn), Guard::default())?;
        let mut result = QueryResult::command("CALL".to_string());
        if columns.is_some() {
            result.rows = rows.iter().map(|r| format_row(r, &self.settings)).collect();
            result.typed_rows = rows;
            result.columns = columns;
        }
        Ok(result)
    }
}

impl Spi for Session<'_> {
    type Mark = <Engine as Spi>::Mark;

    fn turn(&mut self, commit: bool, chain: bool) -> Result<(), SqlError> {
        let refused = |code: &'static str, message: &str| Err(SqlError::new(code, message.to_string()));
        let Some(turn) = &mut self.turn else { return refused("2D000", "invalid transaction termination"); };
        if self.guard.subtransactions > 0 {
            return refused("2D000", if commit { "cannot commit while a subtransaction is active" }
                else { "cannot roll back while a subtransaction is active" });
        }
        if self.guard.loops > 0 {
            return refused("55000", "cannot perform transaction commands inside a cursor loop that is not read-only");
        }
        turn_over(self.db, &mut **turn, commit, chain)
    }

    fn call(&mut self, text: &str, vars: &[Var]) -> Result<(Rows, Vec<String>), SqlError> {
        let params = self.db.params.take();
        let names = std::mem::take(&mut self.db.locals);
        self.db.parameters(vars);
        let mut result = self.statement(text);
        if result.is_ok() {
            self.db.settings.settle();
            if let Err(e) = self.db.refresh() { result = Err(e); }
        } else { self.db.settings.discard_live(); }
        self.db.params = params;
        self.db.locals = names;
        result
    }

    fn nest(&mut self, what: Nest, enter: bool) {
        let depth = match what { Nest::Subtransaction => &mut self.guard.subtransactions, Nest::WritingLoop => &mut self.guard.loops };
        *depth = if enter { depth.saturating_add(1) } else { depth.saturating_sub(1) };
    }

    fn hold(&mut self, rows: &[Vec<Value>]) -> Result<usize, SqlError> { Spi::hold(self.db, rows) }
    fn release(&mut self, bytes: usize) { Spi::release(self.db, bytes) }
    fn pin(&mut self, name: &str, on: bool) { self.db.pin_cursor(name, on); }
    fn portal(&mut self) { Spi::portal(self.db); }

    fn query(&mut self, text: &str, vars: &[Var], dynamic: bool) -> Result<Rows, SqlError> { Spi::query(self.db, text, vars, dynamic) }
    fn place(&mut self, base: &str, path: &str, value: &str, vars: &[Var]) -> Result<Rows, SqlError> {
        Spi::place(self.db, base, path, value, vars)
    }
    fn declare(&self, name: &str, spec: &str) -> Result<Var, SqlError> { Spi::declare(self.db, name, spec) }
    fn assign_row(&self, var: &mut Var, from: Type, value: &Value) -> Result<(), SqlError> { Spi::assign_row(self.db, var, from, value) }
    fn fields(&self, ty: Type) -> Option<Vec<Var>> { Spi::fields(self.db, ty) }
    fn open(&mut self, name: Option<&str>, text: &str, vars: &[Var], dynamic: bool, scroll: Option<bool>) -> Result<String, SqlError> {
        Spi::open(self.db, name, text, vars, dynamic, scroll)
    }
    fn fetch(&mut self, name: &str, direction: sql::FetchDirection, is_move: bool) -> Result<Rows, SqlError> {
        Spi::fetch(self.db, name, direction, is_move)
    }
    fn close(&mut self, name: &str) -> Result<(), SqlError> { Spi::close(self.db, name) }
    fn domain(&self, id: u32, value: &Value) -> Result<(), SqlError> { Spi::domain(self.db, id, value) }
    fn input(&self, id: u32, array: bool, value: &Value) -> Result<Option<Value>, SqlError> { Spi::input(self.db, id, array, value) }
    fn coerce(&self, value: &Value, from: Type, to: Type, modifier: Option<usize>) -> Result<Value, SqlError> {
        Spi::coerce(self.db, value, from, to, modifier)
    }
    fn format(&self, value: &Value) -> Option<String> { Spi::format(self.db, value) }
    fn mark(&self) -> Result<Self::Mark, SqlError> { Spi::mark(self.db) }
    fn rollback(&mut self, mark: Self::Mark) -> Result<(), SqlError> { Spi::rollback(self.db, mark) }
    fn check(&self) -> Result<(), SqlError> { Spi::check(self.db) }
    fn notice(&mut self, severity: &'static str, error: SqlError) { Spi::notice(self.db, severity, error) }
}
