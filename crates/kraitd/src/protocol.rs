//! Each connection owns its statements, portals and store batch. Only
//! materialized values and metadata survive suspension, never a heap pin.
use super::*;
use engine::{Column, Description, QueryResult};
use sql::Statement;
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

fn error_notices(out:&mut Vec<u8>,db:&engine::Engine,text:&str) {
    for n in db.error_notices() {
        wire::put_notice(out,&diagnostic(n.severity,&n.error,text));
    }
}

struct Prepared {
    text: String,
    statement: Option<Statement>,
    desc: Description,
}

impl Prepared {
    fn check_columns(&self, columns: &Option<Vec<Column>>) -> Result<(), SqlError> {
        let same = match (&self.desc.columns, columns) {
            (None, None) => true,
            (Some(old), Some(new)) => old.len() == new.len() && old.iter().zip(new).all(|(a, b)|
                a.type_oid == b.type_oid && a.type_modifier == b.type_modifier),
            _ => false,
        };
        if !same {
            return Err(SqlError::new("0A000", String::from("cached plan must not change result type")));
        }
        Ok(())
    }
}

struct Portal {
    columns: Option<Vec<Column>>,
    prepared: Arc<Prepared>,
    values: Vec<Value>,
    formats: Vec<i16>,
    result: Option<QueryResult>,
    next: usize,
}

struct Session<'a> {
    batch: batch::Batch<'a>,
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

fn parameter(oid: u32, bytes: &[u8], format: i16, clock: types::Clock) -> Result<Value, Failure> {
    if oid >= 16384 {
        if format == 1 { return Ok(Value::Bytea(bytes.to_vec())); }
        if format == 0 { return Ok(Value::Text(wire::binary::text(bytes)?)); }
    }
    if format == 1 {
        if let Some(ty) = types::Type::extended(oid) { return Ok(types::receive(ty, bytes)?); }
    }
    let text = match format {
        0 => wire::binary::text(bytes)?,
        1 => wire::binary::receive(oid, bytes)?,
        _ => return Err(SqlError::new("22023", format!("unsupported format code: {}", format)).into()),
    };
    let ty = engine::parameter_type(oid)?;
    let mut value = types::parse_in(ty, &text, clock)?;
    match &mut value {
        Value::Int8(n) if oid == 26 => {
            if *n < i32::MIN as i64 || *n > u32::MAX as i64 {
                return Err(SqlError::new("22003", format!("value \"{}\" is out of range for type oid", text)).into());
            }
            *n = (*n as u32) as i64;
        }
        Value::Text(s) if oid == 19 => {
            while s.len() > 63 { s.pop(); }
        }
        _ => {}
    }
    Ok(value)
}

fn row(out: &mut Vec<u8>, result: &QueryResult, index: usize, values: &[Option<String>], formats: &[i16]) -> Response {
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
            Some(s) if wire::format_at(formats, i) == 1 => {
                match result.typed_rows.get(index).and_then(|r| r.get(i)) {
                    Some(v) if oid >= 16384 || oid == 2249 || types::Type::extended(oid).is_some() => Some(types::send(v)?),
                    _ => Some(wire::binary::send(oid,s)?),
                }
            }
            Some(s) => Some(s.as_bytes().to_vec()),
        });
    }
    let fields: Vec<Option<&[u8]>> = encoded.iter().map(|v| v.as_deref()).collect();
    wire::put_data_row(out, &fields);
    Ok(())
}

impl<'a> Session<'a> {
    fn finish(&mut self, commit: bool, out: &mut Vec<u8>) -> Result<(), SqlError> {
        self.portals.clear();
        self.batch.finish(commit)?;
        if std::mem::take(&mut self.batch.canceled_wait) {
            let warning = SqlError::new("01000", "canceling wait for synchronous replication due to user request".to_string())
                .with_detail("The transaction has already committed locally, but might not have been replicated to the standby.".to_string());
            wire::put_notice(out, &diagnostic("WARNING", &warning, ""));
        }
        Ok(())
    }

    /// Rebind SELECT against the current catalog for fresh origins and
    /// column names. A change to the promised wire types requires a new Parse.
    fn columns(&self, p: &Prepared) -> Result<Option<Vec<Column>>, SqlError> {
        if let Some(stmt @ (Statement::Select(_) | Statement::Insert(_) | Statement::Update(_) | Statement::Delete(_) | Statement::Call(_) | Statement::Explain(_))) = &p.statement {
            let desc = self.batch.describe(stmt, &p.desc.parameters)?;
            p.check_columns(&desc.columns)?;
            return Ok(desc.columns);
        }
        Ok(p.desc.columns.clone())
    }

    fn check(&self, stmt: &Statement) -> Result<(), SqlError> {
        if self.batch.status == b'E' && !matches!(stmt, Statement::Commit | Statement::Rollback | Statement::RollbackTo(_)) {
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
                } else {
                    self.batch.describe(stmt, types)?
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
        let columns = self.columns(p)?;
        let count = columns.as_ref().map_or(0, |c| c.len());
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
                Some(bytes) => parameter(oid, bytes, wire::format_at(&b.formats, i), self.batch.settings.clock()?)?,
            });
        }
        self.portals.insert(b.portal, Portal { columns, prepared: Arc::clone(p), formats: b.results, values, next: 0, result: None });
        Ok(())
    }

    /// Utility statements and SQL PREPARE share this path with simple Query.
    fn run(&mut self, stream: &mut TcpStream, out: &mut Vec<u8>, stmt: &Statement,
           params: Option<(&[u32], Vec<Value>)>) -> Result<QueryResult, Failure> {
        self.check(stmt)?;
        self.batch.settings.start()?;
        let tag = match stmt {
            Statement::Commit | Statement::Rollback => {
                if self.batch.status == b'I' {
                    let warning = SqlError::new("25P01", String::from("there is no transaction in progress"));
                    wire::put_notice(out, &diagnostic("WARNING", &warning, ""));
                }
                let commit = self.batch.status != b'E' && matches!(stmt, Statement::Commit);
                self.batch.status = b'I';
                self.finish(commit, out)?;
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
                let inner = p.statement.as_ref().ok_or_else(|| absent(id))?;
                if matches!(inner, Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly | Statement::BeginReadWrite | Statement::Commit | Statement::Rollback) {
                    return Err(SqlError::new("0A000", String::from("cannot EXECUTE transaction control")).into());
                }
                self.batch.note_statement(inner);
                let mut writer = self.batch.acquire()?;
                let values = writer.engine.arguments(args, oids)?;
                let result = writer.engine.execute_params(inner, oids, values);
                if result.is_err() { error_notices(out,&writer.engine,&self.text); }
                let result=result?;
                self.batch.settings = writer.engine.settings.clone();
                p.check_columns(&result.columns)?;
                return Ok(result);
            }
            Statement::Copy(spec) => {
                self.batch.note_statement(stmt);
                if spec.input && self.batch.acquire()?.engine.settings.read_only() {
                    return Err(SqlError::new("25006", "cannot execute COPY FROM in a read-only transaction".to_string()).into());
                }
                let mut context = None;
                let result = copy::run(stream, out, &mut self.batch, spec, &mut context);
                self.context = context;
                let count = result?;
                return Ok(command(format!("COPY {}", count)));
            }
            _ => {
                self.batch.note_statement(stmt);
                let mut writer = self.batch.acquire()?;
                let result = match params {
                    Some((oids, values)) => writer.engine.execute_params(stmt, oids, values),
                    None => writer.engine.execute(stmt),
                };
                if result.is_err() { error_notices(out,&writer.engine,&self.text); }
                let result=result?;
                self.batch.settings = writer.engine.settings.clone();
                if writer.engine.in_block() { self.batch.status = b'T'; }
                return Ok(result);
            }
        };
        Ok(command(String::from(tag)))
    }

    fn emit(&mut self, stream: &mut TcpStream, out: &mut Vec<u8>, result: &QueryResult, formats: &[i16],
            next: &mut usize, limit: i32, simple: bool, last: bool) -> Response {
        if *next == 0 {
            for notice in &result.notices {
                wire::put_notice(out, &diagnostic(notice.severity, &notice.error, &self.text));
            }
            if simple && result.columns.is_some() { describe(out, &result.columns, formats); }
        }
        let max = if limit <= 0 { usize::MAX } else { limit as usize };
        let mut count = 0usize;
        for values in result.rows.iter().skip(*next).take(max) {
            self.batch.check_cancel()?;
            row(out, result, next.saturating_add(count), values, formats)?;
            flush_large(stream, out)?;
            count = count.saturating_add(1);
        }
        // The last simple-query tag waits for commit. Delivery failures
        // before that point must still roll back earlier writes.
        if simple && last && self.batch.status == b'I' { self.finish(true, out)?; }
        *next = next.saturating_add(count);
        if count == max {
            wire::put_empty(out, b's');
        } else if !simple && result.columns.is_some() && result.tag.starts_with("SELECT ") {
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
                if statements.is_empty() {
                    if self.batch.status == b'I' { self.finish(true, out)?; }
                    wire::put_empty_query_response(out);
                }
                let mut statements = statements.iter().peekable();
                while let Some(stmt) = statements.next() {
                    let result = self.run(stream, out, stmt, None)?;
                    let mut next = 0;
                    self.emit(stream, out, &result, &[], &mut next, 0, true, statements.peek().is_none())?;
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
                    let columns = self.columns(p)?;
                    wire::put_parameters(out, &p.desc.parameters);
                    describe(out, &columns, &[]);
                } else {
                    let p = self.portals.get(&name).ok_or_else(|| no_portal(&name))?;
                    describe(out, &p.columns, &p.formats);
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
                        let result = self.run(stream, out, stmt, Some(params))?;
                        // DDL may also have run between Bind and Execute.
                        prepared.check_columns(&result.columns)?;
                        p.result = Some(result);
                    }
                    if let Some(result) = &p.result {
                        self.emit(stream, out, result, &p.formats, &mut p.next, limit, false, false)?;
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
            Frontend::Sync => {
                self.skip = false;
                if self.batch.status == b'I' { self.finish(true, out)?; }
            }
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
        let mut reported = self.batch.settings.clone();
        loop {
            let (tag, body) = frame(stream)?;
            if self.skip && tag != b'S' && tag != b'X' { continue; }
            self.batch.cancel.store(false, Ordering::Relaxed);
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
                    let mut error = error;
                    if error.code == "57014" && self.batch.settings.expired().unwrap_or(false) {
                        error.message = "canceling statement due to statement timeout".to_string();
                    }
                    let mut error = if self.batch.recoverable() { error } else {
                        self.finish(false, &mut out).err().unwrap_or(error)
                    };
                    if let Some((detail,context)) = error.detail.as_deref().and_then(|d| d.split_once("\nCONTEXT:  ")) {
                        self.context = Some(context.to_string());
                        error.detail = Some(detail.to_string());
                    }
                    if self.batch.status == b'T' { self.batch.status = b'E'; }
                    wire::diagnostic(&mut out, b'E', &diagnostic("ERROR", &error, &self.text), error.context.as_deref().or(self.context.as_deref()));
                    self.skip = tag != b'Q' && tag != b'S';
                    true
                }
                Err(other) => return Err(other),
            };
            for (name, value) in self.batch.settings.changes(&reported) {
                wire::put_parameter_status(&mut out, name, &value);
            }
            reported = self.batch.settings.clone();
            if tag == b'Q' || tag == b'S' {
                wire::put_ready_for_query(&mut out, self.batch.status);
            }
            if failed || matches!(tag, b'Q' | b'S' | b'H') || out.len() >= OUTPUT_LIMIT {
                stream.write_all(&out)?;
                out.clear();
            }
        }
    }
}

fn command(tag: String) -> QueryResult {
    QueryResult { tag, typed_rows: Vec::new(), rows: Vec::new(), columns: None, notices: Vec::new() }
}

pub(super) fn messages(stream: &mut TcpStream, shared: &Shared, cancel: Arc<AtomicBool>, admin: bool, settings: engine::Settings, database: &str, pid: u32) -> io::Result<()> {
    let mut session = Session {
        batch: batch::Batch::new(shared, cancel, admin), skip: false,
        portals: BTreeMap::new(), statements: BTreeMap::new(), text: String::new(), context: None,
    };
    session.batch.settings = settings;
    session.batch.settings.database = database.to_string();
    session.batch.settings.pid = pid;
    session.batch.settings.port = stream.local_addr()?.port() as i32;
    session.batch.settings.begin(shared.node.standby());
    // Batch::drop aborts on Terminate, EOF and short writes, even in COPY.
    match session.exchange(stream) {
        Err(Failure::Connection(error)) => Err(error),
        _ => Ok(()),
    }
}
