//! One session owns the statement and portal namespaces. The M1 engine
//! serializes batches, so retain its guard until Sync or explicit commit.
use super::*;
use engine::{Column, Description, QueryResult};
use sql::Statement;
use std::sync::MutexGuard;
use types::Value;
use wire::Frontend;

pub(super) enum Failure {
    Sql(SqlError),
    Connection(io::Error),
    End,
}

impl From<SqlError> for Failure {
    fn from(error: SqlError) -> Failure { Failure::Sql(error) }
}
impl From<wire::WireError> for Failure {
    fn from(error: wire::WireError) -> Failure { Failure::Sql(SqlError::new(error.code, error.message)) }
}
impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Failure { Failure::Connection(error) }
}

pub(super) type Response = Result<(), Failure>;

/// Validate lengths before allocating. Grow only as bytes arrive.
pub(super) fn frame(stream: &mut TcpStream) -> Result<(u8, Vec<u8>), Failure> {
    let mut header = [0u8; 5];
    stream.read_exact(&mut header)?;
    let (tag, length) = match wire::message_header(header) {
        Ok(frame) => frame,
        Err(e) => {
            fatal(stream, e.code, &e.message)?;
            return Err(Failure::End);
        }
    };
    if !b"QXSHBPDECdcf".contains(&tag) {
        fatal(stream, "08P01", &format!("invalid frontend message type {}", tag))?;
        return Err(Failure::End);
    }
    let mut body = Vec::new();
    if stream.take(length as u64).read_to_end(&mut body)? != length { return Err(Failure::End); }
    Ok((tag, body))
}

struct Prepared {
    text: String,
    statement: Option<Statement>,
    desc: Description,
}

struct Portal {
    prepared: Arc<Prepared>,
    values: Vec<Value>,
    formats: Vec<i16>,
    result: Option<QueryResult>,
    next: usize,
}

pub(super) struct Shared {
    data: Mutex<Engine>,
    schema: Mutex<engine::Schema>,
}

impl Shared {
    pub(super) fn new() -> Shared {
        let engine = Engine::new();
        Shared { schema: Mutex::new(engine.schema()), data: Mutex::new(engine) }
    }
}

struct Session<'a> {
    ddl: bool,
    shared: &'a Shared,
    batch: Option<MutexGuard<'a, Engine>>,
    cancel: Arc<AtomicBool>,
    status: u8,
    skip: bool,
    statements: BTreeMap<String, Arc<Prepared>>,
    portals: BTreeMap<String, Portal>,
    text: String,
    context: Option<String>,
}

fn absent(name: &str) -> SqlError {
    SqlError::new("26000", format!("prepared statement \"{}\" does not exist", name))
}

fn no_portal(name: &str) -> SqlError {
    SqlError::new("34000", format!("portal \"{}\" does not exist", name))
}

fn describe(out: &mut Vec<u8>, columns: &Option<Vec<Column>>, formats: &[i16]) {
    match columns {
        None => wire::put_empty(out, b'n'),
        Some(columns) => {
            let fields: Vec<wire::Field> = columns.iter().map(|c| wire::Field {
                name: &c.name, table_oid: c.table_oid, column: c.column_number,
                type_oid: c.type_oid, type_size: c.type_size, type_modifier: c.type_modifier,
            }).collect();
            wire::put_description(out, &fields, formats);
        }
    }
}

fn parameter(oid: u32, bytes: &[u8], format: i16) -> Result<Value, Failure> {
    let text = match format {
        0 => wire::binary::text(bytes)?,
        1 => wire::binary::receive(oid, bytes)?,
        _ => return Err(SqlError::new("22023", format!("unsupported format code: {}", format)).into()),
    };
    let ty = engine::parameter_type(oid)?;
    let mut value = types::parse_text(ty, &text)?;
    match &mut value {
        Value::Int4(n) if oid == 21 && i16::try_from(*n).is_err() =>
            return Err(SqlError::new("22003", format!("value \"{}\" is out of range for type smallint", text)).into()),
        Value::Int8(n) if oid == 26 => {
            if *n < i32::MIN as i64 || *n > u32::MAX as i64 {
                return Err(SqlError::new("22003", format!("value \"{}\" is out of range for type oid", text)).into());
            }
            *n = (*n as u32) as i64;
        }
        Value::Text(s) if oid == 19 => {
            while s.len() > 63 { s.pop(); }
        }
        Value::Float8(f) if oid == 700 => *f = (*f as f32) as f64,
        _ => {}
    }
    Ok(value)
}

fn row(out: &mut Vec<u8>, result: &QueryResult, values: &[Option<String>], formats: &[i16]) -> Response {
    if formats.is_empty() || formats == [0] {
        let fields: Vec<Option<&[u8]>> = values.iter().map(|v| v.as_ref().map(|s| s.as_bytes())).collect();
        wire::put_data_row(out, &fields);
        return Ok(());
    }
    let mut encoded = Vec::new();
    for (i, v) in values.iter().enumerate() {
        let oid = result.columns.as_ref().and_then(|cols| cols.get(i)).map_or(0, |c| c.type_oid);
        encoded.push(match v {
            None => None,
            Some(s) if wire::format_at(formats, i) == 1 => Some(wire::binary::send(oid, s)?),
            Some(s) => Some(s.as_bytes().to_vec()),
        });
    }
    let fields: Vec<Option<&[u8]>> = encoded.iter().map(|v| v.as_deref()).collect();
    wire::put_data_row(out, &fields);
    Ok(())
}

impl<'a> Session<'a> {
    fn engine(&mut self) -> &mut Engine {
        let shared = self.shared;
        let cancel = Arc::clone(&self.cancel);
        self.batch.get_or_insert_with(|| {
            let mut guard = shared.data.lock().unwrap_or_else(|e| e.into_inner());
            guard.begin_batch();
            guard.set_cancel(Some(cancel));
            guard
        })
    }

    fn finish(&mut self, commit: bool) {
        if let Some(mut engine) = self.batch.take() {
            engine.end_batch(commit);
            engine.set_cancel(None);
            if commit && self.ddl {
                *self.shared.schema.lock().unwrap_or_else(|e| e.into_inner()) = engine.schema();
            }
        }
        self.ddl = false;
        self.portals.clear();
    }

    fn check(&self, stmt: &Statement) -> Result<(), SqlError> {
        if self.status == b'E' && !matches!(stmt, Statement::Commit | Statement::Rollback) {
            return Err(SqlError::new("25P02", String::from("current transaction is aborted, commands ignored until end of transaction block")));
        }
        Ok(())
    }

    fn prepare(&mut self, name: String, statement: Option<Statement>, types: &[u32]) -> Result<(), SqlError> {
        if !name.is_empty() && self.statements.contains_key(&name) {
            return Err(SqlError::new("42P05", format!("prepared statement \"{}\" already exists", name)));
        }
        let desc = match &statement {
            Some(stmt) => {
                self.check(stmt)?;
                if let Statement::Execute(id, _) = stmt {
                    let p = self.statements.get(id).ok_or_else(|| absent(id))?;
                    Description { parameters: types.to_vec(), columns: p.desc.columns.clone() }
                } else if let Some(engine) = &mut self.batch {
                    engine.describe(stmt, types)?
                } else {
                    self.shared.schema.lock().unwrap_or_else(|e| e.into_inner()).describe(stmt, types)?
                }
            }
            None => Description { parameters: types.to_vec(), columns: None },
        };
        self.statements.insert(name, Arc::new(Prepared { text: self.text.clone(), statement, desc }));
        Ok(())
    }

    fn bind(&mut self, b: wire::Binding) -> Response {
        let p = self.statements.get(&b.statement).ok_or_else(|| absent(&b.statement))?;
        if let Some(stmt) = &p.statement { self.check(stmt)?; }
        if !b.portal.is_empty() && self.portals.contains_key(&b.portal) {
            return Err(SqlError::new("42P03", format!("cursor \"{}\" already exists", b.portal)).into());
        }
        let oids = &p.desc.parameters;
        if b.values.len() != oids.len() {
            return Err(SqlError::new("08P01", format!("bind message supplies {} parameters, but prepared statement \"{}\" requires {}",
                b.values.len(), b.statement, oids.len())).into());
        }
        let count = p.desc.columns.as_ref().map_or(0, |c| c.len());
        if b.results.len() > 1 && b.results.len() != count {
            return Err(SqlError::new("08P01", format!("bind message has {} result formats but query has {} columns", b.results.len(), count)).into());
        }
        for &code in &b.results {
            if code != 0 && code != 1 {
                return Err(SqlError::new("22023", format!("unsupported format code: {}", code)).into());
            }
        }
        let mut values = Vec::new();
        for (i, (&oid, bytes)) in oids.iter().zip(&b.values).enumerate() {
            values.push(match bytes {
                None => Value::Null,
                Some(bytes) => parameter(oid, bytes, wire::format_at(&b.formats, i))?,
            });
        }
        self.portals.insert(b.portal, Portal { prepared: Arc::clone(p), formats: b.results, values, next: 0, result: None });
        Ok(())
    }

    /// Utility statements and SQL PREPARE share this path with simple Query.
    fn run(&mut self, stream: &mut TcpStream, out: &mut Vec<u8>, stmt: &Statement,
           params: Option<(&[u32], Vec<Value>)>) -> Result<QueryResult, Failure> {
        self.check(stmt)?;
        let tag = match stmt {
            Statement::Begin => {
                if self.status == b'T' {
                    let warning = SqlError::new("25001", String::from("there is already a transaction in progress"));
                    wire::put_notice(out, &diagnostic("WARNING", &warning, ""));
                }
                self.status = b'T';
                "BEGIN"
            }
            Statement::Commit | Statement::Rollback => {
                if self.status == b'I' {
                    let warning = SqlError::new("25P01", String::from("there is no transaction in progress"));
                    wire::put_notice(out, &diagnostic("WARNING", &warning, ""));
                }
                let commit = self.status != b'E' && matches!(stmt, Statement::Commit);
                self.finish(commit);
                self.status = b'I';
                if commit { "COMMIT" } else { "ROLLBACK" }
            }
            Statement::Prepare(name, types, inner) => {
                let mut oids = Vec::new();
                for t in types { oids.push(engine::parameter_oid(t)?); }
                self.prepare(name.clone(), Some((**inner).clone()), &oids)?;
                "PREPARE"
            }
            Statement::Deallocate(name) => {
                if let Some(id) = name {
                    self.statements.remove(id).ok_or_else(|| absent(id))?;
                    "DEALLOCATE"
                } else {
                    self.statements.retain(|name, _| name.is_empty());
                    "DEALLOCATE ALL"
                }
            }
            Statement::Execute(id, args) => {
                let p = Arc::clone(self.statements.get(id).ok_or_else(|| absent(id))?);
                let oids = &p.desc.parameters;
                if args.len() != oids.len() {
                    return Err(SqlError::new("42601", String::from("wrong number of parameters for prepared statement"))
                        .with_detail(format!("Expected {} parameters but got {}.", oids.len(), args.len())).into());
                }
                let values = self.engine().arguments(args, oids)?;
                let inner = p.statement.as_ref().ok_or_else(|| absent(id))?;
                return Ok(self.engine().execute_params(inner, oids, values)?);
            }
            Statement::Copy(spec) => {
                let mut context = None;
                let result = copy::run(stream, out, self.engine(), spec, &mut context);
                self.context = context;
                let count = result?;
                return Ok(command(format!("COPY {}", count)));
            }
            _ => {
                if matches!(stmt, Statement::CreateTable(_) | Statement::DropTable(_) | Statement::Alter(..)) {
                    self.ddl = true;
                }
                let engine = self.engine();
                return Ok(match params {
                    Some((oids, values)) => engine.execute_params(stmt, oids, values)?,
                    None => engine.execute(stmt)?,
                });
            }
        };
        Ok(command(String::from(tag)))
    }

    fn emit(&self, stream: &mut TcpStream, out: &mut Vec<u8>, result: &QueryResult, formats: &[i16],
            next: &mut usize, limit: i32, simple: bool) -> Response {
        if *next == 0 {
            for notice in &result.notices {
                wire::put_notice(out, &diagnostic(notice.severity, &notice.error, &self.text));
            }
            if simple && result.columns.is_some() { describe(out, &result.columns, formats); }
        }
        let max = if limit <= 0 { usize::MAX } else { limit as usize };
        let mut count = 0usize;
        for values in result.rows.iter().skip(*next).take(max) {
            if let Some(engine) = &self.batch { engine.check_cancel()?; }
            row(out, result, values, formats)?;
            flush_large(stream, out)?;
            count = count.saturating_add(1);
        }
        *next = next.saturating_add(count);
        if count == max {
            wire::put_empty(out, b's');
        } else if !simple && result.columns.is_some() {
            wire::put_command_complete(out, &format!("SELECT {}", count));
        } else {
            wire::put_command_complete(out, &result.tag);
        }
        Ok(())
    }

    fn dispatch(&mut self, stream: &mut TcpStream, out: &mut Vec<u8>, msg: Frontend) -> Response {
        match msg {
            Frontend::Query(text) => {
                self.statements.remove("");
                self.portals.remove("");
                self.text = text;
                let statements = sql::parse(&self.text)?;
                if statements.is_empty() { wire::put_empty_query_response(out); }
                for stmt in &statements {
                    let result = self.run(stream, out, stmt, None)?;
                    let mut next = 0;
                    self.emit(stream, out, &result, &[], &mut next, 0, true)?;
                }
            }
            Frontend::Parse(name, text, types) => {
                self.text = text;
                if name.is_empty() { self.statements.remove(""); }
                let mut stmts = sql::parse(&self.text)?;
                if stmts.len() > 1 {
                    return Err(SqlError::new("42601", String::from("cannot insert multiple commands into a prepared statement")).into());
                }
                self.prepare(name, stmts.pop(), &types)?;
                wire::put_empty(out, b'1');
            }
            Frontend::Bind(b) => {
                self.bind(b)?;
                wire::put_empty(out, b'2');
            }
            Frontend::Describe(statement, name) => {
                if statement {
                    let p = self.statements.get(&name).ok_or_else(|| absent(&name))?;
                    wire::put_parameters(out, &p.desc.parameters);
                    describe(out, &p.desc.columns, &[]);
                } else {
                    let p = self.portals.get(&name).ok_or_else(|| no_portal(&name))?;
                    describe(out, &p.prepared.desc.columns, &p.formats);
                }
            }
            Frontend::Execute(name, limit) => {
                let mut p = self.portals.remove(&name).ok_or_else(|| no_portal(&name))?;
                let prepared = &p.prepared;
                self.text = prepared.text.clone();
                let mut keep = true;
                if let Some(stmt) = &prepared.statement {
                    if p.result.is_none() {
                        let params = (prepared.desc.parameters.as_slice(), std::mem::take(&mut p.values));
                        p.result = Some(self.run(stream, out, stmt, Some(params))?);
                    }
                    if let Some(result) = &p.result {
                        self.emit(stream, out, result, &p.formats, &mut p.next, limit, false)?;
                    }
                    keep = !matches!(stmt, Statement::Commit | Statement::Rollback);
                } else {
                    wire::put_empty_query_response(out);
                }
                if keep { self.portals.insert(name, p); }
            }
            Frontend::Close(statement, name) => {
                if statement { self.statements.remove(&name); } else { self.portals.remove(&name); }
                wire::put_empty(out, b'3');
            }
            Frontend::Sync => self.skip = false,
            Frontend::Flush | Frontend::CopyDone | Frontend::CopyFail(_) | Frontend::CopyData(_) => {}
            Frontend::Terminate => return Err(Failure::End),
            Frontend::Unknown(tag) => {
                fatal(stream, "08P01", &format!("invalid frontend message type {}", tag))?;
                return Err(Failure::End);
            }
        }
        Ok(())
    }

    fn exchange(&mut self, stream: &mut TcpStream) -> Response {
        let mut out = Vec::new();
        loop {
            let (tag, body) = frame(stream)?;
            if self.skip && tag != b'S' && tag != b'X' { continue; }
            self.cancel.store(false, Ordering::Relaxed);
            self.context = None;
            let decoded = wire::decode(tag, &body);
            drop(body);
            let result = match decoded {
                Ok(msg) => self.dispatch(stream, &mut out, msg),
                Err(e) => Err(e.into()),
            };
            let failed = match result {
                Ok(()) => false,
                Err(Failure::Sql(error)) => {
                    self.finish(false);
                    if self.status == b'T' { self.status = b'E'; }
                    wire::diagnostic(&mut out, b'E', &diagnostic("ERROR", &error, &self.text), self.context.as_deref());
                    self.skip = tag != b'Q' && tag != b'S';
                    true
                }
                Err(other) => return Err(other),
            };
            if tag == b'Q' || tag == b'S' {
                if self.status == b'I' { self.finish(true); }
                wire::put_ready_for_query(&mut out, self.status);
            }
            if failed || matches!(tag, b'Q' | b'S' | b'H') || out.len() >= OUTPUT_LIMIT {
                stream.write_all(&out)?;
                out.clear();
            }
        }
    }
}

fn command(tag: String) -> QueryResult {
    QueryResult { tag, rows: Vec::new(), columns: None, notices: Vec::new() }
}

pub(super) fn messages(stream: &mut TcpStream, shared: &Shared, cancel: Arc<AtomicBool>) -> io::Result<()> {
    let mut session = Session {
        shared, cancel, batch: None, ddl: false, status: b'I', skip: false,
        portals: BTreeMap::new(), statements: BTreeMap::new(), text: String::new(), context: None,
    };
    let result = session.exchange(stream);
    // Includes Terminate, EOF and short writes, even in the middle of COPY.
    session.finish(false);
    match result {
        Err(Failure::Connection(error)) => Err(error),
        _ => Ok(()),
    }
}
