//! Each connection owns its statements, portals and store batch. Only
//! materialized values and metadata survive suspension, never a heap pin.
use crate::analyzing;
use crate::encoding;
use super::*;
use engine::{Column, Description, QueryResult};
use sql::Statement;
use types::Value;
use wire::Frontend;
use std::time::Duration;

/// How often an idle listening session looks at its mailbox.
const POLL_MS: u64 = 10;
/// How long a write of notifications may make no progress before the client
/// counts as not reading.
const DELIVERY_SECONDS: u64 = 30;
mod cursor;
mod fastpath;
mod procedures;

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
    if !b"QXSHBPDECdcfF".contains(&tag) {
        fatal(stream, "08P01", &format!("invalid frontend message type {}", tag))?;
        return Err(Failure::End);
    }
    let mut body = Vec::new();
    if stream.take(length as u64).read_to_end(&mut body)? != length { return Err(Failure::End); }
    Ok((tag, body))
}

fn error_notices(out:&mut Vec<u8>,db:&engine::Engine,text:&str) {
    for n in db.error_notices() {
        if db.settings.hears(n.severity) { wire::diagnostic(out,b'N',&diagnostic(n.severity,&n.error,text),n.error.context.as_deref()); }
    }
}

/// The grammar retains the READ ONLY flag but erases the isolation
/// clause. Use its own lexer for the command options and boundaries so
/// strings, quoted identifiers and comments cannot set a transaction mode.
fn sources(text: &str, count: usize) -> Result<Vec<String>, SqlError> {
    if count <= 1 { return Ok(vec![text.to_string()]); }
    let mut start = None;
    let mut out = Vec::new();
    for token in sql::lexer::tokenize(text)? {
        match token.kind {
            sql::lexer::TokenKind::Semicolon | sql::lexer::TokenKind::Eof => {
                if let Some(i) = start.take() {
                    out.push(text.get(i..token.start).unwrap_or_default().to_string());
                }
            }
            _ if start.is_none() => start = Some(token.start),
            _ => {}
        }
    }
    Ok(out)
}

fn words(text: &str) -> Result<Vec<String>,SqlError> {
    Ok(sql::lexer::tokenize(text)?.into_iter().filter_map(|t| match t.kind {
        sql::lexer::TokenKind::Word { text, quoted: false } => Some(text),
        sql::lexer::TokenKind::Eof | sql::lexer::TokenKind::Semicolon => None,
        _ => Some(String::new()),
    }).collect())
}

fn isolation(stmt: &Statement, text: &str) -> Result<Option<&'static str>,SqlError> {
    if !matches!(stmt,Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly |
        Statement::BeginReadWrite) { return Ok(None); }
    let terms = words(text)?;
    for (i,t) in terms.iter().enumerate() {
        let at = |n:usize| terms.get(i.saturating_add(n)).map_or("",String::as_str);
        if t == "isolation" && at(1) == "level" {
            return Ok(match (at(2),at(3)) {
                ("read","committed") => Some("read committed"),
                ("read","uncommitted") => Some("read uncommitted"),
                ("repeatable","read") => Some("repeatable read"),
                ("serializable",_) => Some("serializable"),
                _ => None,
            });
        }
    }
    Ok(None)
}

/// Whether `BEGIN` or `START TRANSACTION` says `DEFERRABLE`.
fn deferrable(stmt: &Statement, text: &str) -> Result<bool,SqlError> {
    if !matches!(stmt,Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly |
        Statement::BeginReadWrite) { return Ok(false); }
    let terms = words(text)?;
    Ok(terms.iter().enumerate().any(|(i,t)| t == "deferrable"
        && i.checked_sub(1).and_then(|p| terms.get(p)).map_or(true,|p| p != "not")))
}

/// Like PostgreSQL, which rejects a cross-database name only when it
/// reaches that statement, a simple Query runs the statements before
/// it and then fails. Returns those statements, their texts and the error.
fn leading(text: &str, database: &str, error: SqlError) -> Result<(Vec<Statement>, Vec<String>, SqlError), SqlError> {
    if !(error.code == "0A000" && error.message.starts_with("cross-database references")) { return Err(error); }
    let mut out = Vec::new();
    let mut texts = Vec::new();
    for src in sources(text, 2)? {
        let Ok(mut parsed) = sql::parse_in(&src, Some(database)) else { return Ok((out, texts, error)); };
        if parsed.len() != 1 { return Err(error); }
        out.append(&mut parsed);
        texts.push(src);
    }
    Err(error)
}

struct Prepared {
    text: String,
    statement: Option<Statement>,
    desc: Description,
    runs: Arc<std::sync::atomic::AtomicU64>,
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
            let mut e = SqlError::new("0A000", String::from("cached plan must not change result type"));
            // Rails and JDBC drop their statement by this field alone.
            e.object_mut().routine = "RevalidateCachedQuery".to_string();
            return Err(e);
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
    // Retain the source generation even if another portal refreshes RC.
    pin: Option<store::SnapshotGuard>,
    next: usize,
}

struct Session<'a> {
    registry: &'a Registry,
    stopped: Arc<AtomicBool>,
    batch: batch::Batch<'a>,
    skip: bool,
    /// The client was told ReadyForQuery and has sent nothing since.
    ready: bool,
    statements: BTreeMap<String, Arc<Prepared>>,
    portals: BTreeMap<String, Portal>,
    /// The characteristics that the block has from the one that it chained.
    chained: Option<(String,bool,bool)>,
    text: String,
    context: Option<String>,
    /// What of the output is in the client's encoding.
    border: encoding::Border,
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

/// A binary array of `oid`, `reg*` or `name`. It's read as the array of
/// `integer` or `text` with the same layout; an `oid` has no sign.
fn builtin_array(element: u32, bytes: &[u8]) -> Result<Value, Failure> {
    let name = element == 19;
    let (header,array,held) = if name { (25u32,1009,types::Type::Text) } else { (23,1007,types::Type::Int8) };
    let mut copy = bytes.to_vec();
    match copy.get_mut(8..12) {
        Some(at) if *at == element.to_be_bytes() => at.copy_from_slice(&header.to_be_bytes()),
        _ => return Err(SqlError::new("42804", "binary data has a wrong array element type".to_string()).into()),
    }
    let ty = types::Type::extended(array).ok_or_else(|| SqlError::new("XX000", "no array type".to_string()))?;
    let value = types::receive(ty, &copy)?;
    let Value::Array(_,a) = &value else { return Ok(value); };
    Ok(types::arrays::map(a,held,|x| match x {
        Value::Int4(n) => Ok(Value::Int8(i64::from(*n as u32))),
        Value::Text(s) if s.len() > 63 => Err(SqlError::new("42622", "identifier too long".to_string())),
        other => Ok(other.clone()),
    })?)
}

/// Names the portal and the parameter that an error is about. PostgreSQL shows
/// nothing of a text value unless log_parameter_max_length_on_error is set.
fn placed(mut e: SqlError, portal: &str, i: usize, written: Option<&str>) -> SqlError {
    let portal = if portal.is_empty() { "unnamed portal".to_string() } else { format!("portal \"{}\"", portal) };
    let value = match written { None => "", Some("") => " = ''", Some(_) => " = '...'" };
    let place = format!("{} parameter ${}{}", portal, i.saturating_add(1), value);
    e.context = Some(match e.context { Some(inner) => format!("{}\n{}", inner, place), None => place });
    e
}

/// The error for a binary parameter with fewer or more bytes than its type has.
fn sized(e: SqlError, oid: u32, bytes: &[u8], format: i16, i: usize) -> SqlError {
    let width = match oid { 16 => 1usize, 21 => 2, 23 | 26 | 700 => 4, 20 | 701 => 8, 2950 => 16, _ => return e };
    if format != 1 || e.code != "22P03" { return e; }
    if bytes.len() > width {
        return SqlError::new("22P03", format!("incorrect binary data format in bind parameter {}", i.saturating_add(1)));
    }
    let what = if width == 1 { "no data" } else { "insufficient data" };
    SqlError::new("08P01", format!("{} left in message", what))
}

/// The binary form of an array of `oid`, `reg*` or `name`, the reverse of
/// `builtin_array`.
fn builtin_array_bytes(element: u32, value: &Value) -> Result<Vec<u8>, Failure> {
    let held = if element == 19 { types::Type::Text } else { types::Type::Int4 };
    let narrowed = match value {
        Value::Array(_,a) => types::arrays::map(a,held,|x| Ok(match x {
            Value::Int8(n) => Value::Int4(*n as u32 as i32),
            other => other.clone(),
        }))?,
        other => other.clone(),
    };
    let mut bytes = types::send(&narrowed)?;
    if let Some(at) = bytes.get_mut(8..12) { at.copy_from_slice(&element.to_be_bytes()); }
    Ok(bytes)
}

pub(super) fn parameter(oid: u32, bytes: &[u8], format: i16, clock: types::Clock) -> Result<Value, Failure> {
    if oid >= 16384 {
        if format == 1 { return Ok(Value::Bytea(bytes.to_vec())); }
        if format == 0 { return Ok(Value::Text(wire::binary::text(bytes)?)); }
    }
    // The engine converts the text of an `oid` or `reg*` parameter, or of an
    // array of them; a binary one is four bytes.
    if let Some(array) = engine::converted_parameter(oid) {
        if format == 0 { return Ok(Value::Text(wire::binary::text(bytes)?)); }
        if format == 1 && !array { return Ok(Value::Text(wire::binary::receive(26, bytes)?)); }
    }
    if format == 1 {
        if let Some(element) = engine::element_parameter(oid) { return builtin_array(element,bytes); }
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

/// The binary form of the value whose text is `s`.
pub(super) fn binary_field(result: &QueryResult, index: usize, i: usize, oid: u32, s: &str) -> Result<Vec<u8>, Failure> {
    let typed = result.typed_rows.get(index).and_then(|r| r.get(i));
    // A `reg*` value prints as a name and is sent as its number.
    if let (Some(false),Some(types::Value::Int8(n))) = (engine::converted_parameter(oid),typed) {
        return Ok((*n as u32).to_be_bytes().to_vec());
    }
    Ok(match typed {
        Some(v) if oid >= 16384 || oid == 2249 || types::Type::extended(oid).is_some() => types::send(v)?,
        typed => match (engine::element_parameter(oid),typed) {
            (Some(element),Some(v)) => builtin_array_bytes(element,v)?,
            _ => wire::binary::send(oid,s)?,
        },
    })
}

fn row(out: &mut Vec<u8>, result: &QueryResult, index: usize, values: &[Option<String>], formats: &[i16], latin1: bool) -> Response {
    if !latin1 && (formats.is_empty() || formats == [0]) {
        let fields: Vec<Option<&[u8]>> = values.iter().map(|v| v.as_ref().map(|s| s.as_bytes())).collect();
        wire::put_data_row(out, &fields);
        return Ok(());
    }
    let mut encoded = Vec::new();
    for (i, v) in values.iter().enumerate() {
        let oid = result.columns.as_ref().and_then(|cols| cols.get(i)).map_or(0, |c| c.type_oid);
        encoded.push(match v {
            None => None,
            Some(s) if wire::format_at(formats, i) == 1 => Some(binary_field(result, index, i, oid, s)?),
            Some(s) => Some(s.as_bytes().to_vec()),
        });
    }
    if latin1 {
        for (i, v) in encoded.iter_mut().enumerate() {
            let Some(bytes) = v else { continue };
            let column = result.columns.as_ref().and_then(|cols| cols.get(i));
            let (oid, size) = column.map_or((0, 0), |c| (c.type_oid, c.type_size));
            *bytes = encoding::value(oid, size, wire::format_at(formats, i), bytes)?;
        }
    }
    let fields: Vec<Option<&[u8]>> = encoded.iter().map(|v| v.as_deref()).collect();
    wire::put_data_row(out, &fields);
    Ok(())
}

impl<'a> Session<'a> {
    /// What depends on the session's temporary objects is dropped durably
    /// when it ends, however it ends.
    fn leave(&mut self, stream:&mut Arc<TcpStream>) {
        if let Err(e) = self.batch.finish(false,None) { eprintln!("rattled: disconnect rollback: {}", e.message); return; }
        if !self.batch.leave() { return; }
        let mut out = Vec::new();
        let stmt = Statement::Discard(sql::Discard::All);
        let done = self.execute(stream, &mut out, &stmt, "DISCARD ALL", None, None, None)
            .and_then(|_| self.finish(stream, true, &mut out).map_err(Failure::from));
        if let Err(Failure::Sql(e)) = done { eprintln!("rattled: session end cleanup: {}", e.message); }
    }

    fn finish(&mut self, stream:&Arc<TcpStream>, commit: bool, out: &mut Vec<u8>) -> Result<(), SqlError> {
        self.portals.clear();
        let done = self.batch.finish(commit,Some(stream));
        if let Some(db) = self.batch.engine() { error_notices(out,db,&self.text); }
        done?;
        self.replication_warning(out);
        Ok(())
    }

    fn replication_warning(&mut self, out: &mut Vec<u8>) {
        if std::mem::take(&mut self.batch.canceled_wait) {
            let warning = SqlError::new("01000", "canceling wait for synchronous replication due to user request".to_string())
                .with_detail("The transaction has already committed locally, but might not have been replicated to the standby.".to_string());
            wire::put_notice(out, &diagnostic("WARNING", &warning, ""));
        }
    }

    /// Rebind SELECT against the current catalog for fresh origins and
    /// column names. A change to the promised wire types requires a new Parse.
    fn columns(&mut self, p: &Prepared) -> Result<Option<Vec<Column>>, SqlError> {
        if let Some(stmt @ (Statement::Select(_) | Statement::Insert(_) | Statement::Update(_) | Statement::Delete(_) | Statement::Merge(_) | Statement::Call(_) | Statement::Explain(_))) = &p.statement {
            let desc = self.batch.describe(stmt, &p.desc.parameters)?;
            p.check_columns(&desc.columns)?;
            return Ok(desc.columns);
        }
        // The cursor as it is now; there is no promised row type to keep.
        if let Some(Statement::Fetch { name, is_move: false, .. }) = &p.statement {
            return Ok(self.batch.cursors().columns(name));
        }
        Ok(p.desc.columns.clone())
    }

    fn check(&self, stmt: &Statement) -> Result<(), SqlError> {
        if self.batch.status == b'E' && !matches!(stmt, Statement::Commit | Statement::Rollback | Statement::Chain(_) | Statement::RollbackTo(_) | Statement::TwoPhase(sql::TwoPhase::Prepare, _)) {
            return Err(SqlError::new("25P02", String::from("current transaction is aborted, commands ignored until end of transaction block")));
        }
        Ok(())
    }

    fn prepare(&mut self, name: String, statement: Option<Statement>, types: &[u32], from_sql: bool) -> Result<(), SqlError> {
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
        let runs: Arc<std::sync::atomic::AtomicU64> = Default::default();
        self.batch.statements().insert(&name, engine::PreparedRow { statement: self.text.clone(),
            prepared: engine::micros().unwrap_or(0), parameters: desc.parameters.clone(),
            results: desc.columns.as_ref().map(|c| c.iter().map(|c| c.type_oid).collect()),
            from_sql, runs: Arc::clone(&runs) });
        self.statements.insert(name, Arc::new(Prepared { text: self.text.clone(), statement, desc, runs }));
        Ok(())
    }

    fn bind(&mut self, b: wire::Binding) -> Response {
        let p = self.statements.get(&b.statement).cloned().ok_or_else(|| absent(&b.statement))?;
        if let Some(stmt) = &p.statement { self.check(stmt)?; }
        if !b.portal.is_empty() && (self.portals.contains_key(&b.portal) || self.batch.cursors().contains(&b.portal)) {
            return Err(cursor::duplicate(&b.portal).into());
        }
        let oids = &p.desc.parameters;
        if b.values.len() != oids.len() {
            return Err(SqlError::new("08P01", format!("bind message supplies {} parameters, but prepared statement \"{}\" requires {}",
                b.values.len(), b.statement, oids.len())).into());
        }
        let columns = self.columns(&p)?;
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
                Some(bytes) => {
                    let format = wire::format_at(&b.formats, i);
                    let converted;
                    let bytes = if encoding::latin1(&self.batch.settings) {
                        converted = encoding::parameter(oid, format, bytes).map_err(|e| placed(e, &b.portal, i, None))?;
                        &converted
                    } else { bytes };
                    let clock = self.batch.settings.clock()?;
                    match parameter(oid, bytes, format, clock) {
                        Ok(value) => value,
                        Err(Failure::Sql(e)) => {
                            let written = std::str::from_utf8(bytes).ok().filter(|_| format == 0);
                            return Err(placed(sized(e, oid, bytes, format, i), &b.portal, i, written).into());
                        }
                        Err(e) => return Err(e),
                    }
                }
            });
        }
        self.portals.insert(b.portal, Portal { columns, prepared: p, formats: b.results, values, next: 0, result: None, pin: None });
        Ok(())
    }

    /// The statement that `EXECUTE id(args)` names, and the text that tells
    /// what running it may do.
    fn executed(&self, id: &str, args: &[sql::Expr], source: &str) -> Result<(Arc<Prepared>, String), SqlError> {
        use sql::lexer::TokenKind;
        let p = Arc::clone(self.statements.get(id).ok_or_else(|| absent(id))?);
        let count = p.desc.parameters.len();
        if args.len() != count {
            return Err(SqlError::new("42601", format!("wrong number of parameters for prepared statement \"{}\"", id))
                .with_detail(format!("Expected {} parameters but got {}.", count, args.len())));
        }
        // Include argument expressions in the effect check, but
        // omit the EXECUTE keyword itself (dynamic in PL/pgSQL).
        let start = sql::lexer::tokenize(source)?.into_iter()
            .skip_while(|t| !matches!(&t.kind,TokenKind::Word { text, .. } if text == "execute"))
            .find(|t| matches!(t.kind,TokenKind::LParen)).map_or(source.len(),|t|t.start);
        let sql = format!("{} {}",p.text,source.get(start..).unwrap_or_default());
        Ok((p, sql))
    }

    /// Utility statements and SQL PREPARE share this path with simple Query.
    /// Runs one statement and, while `pg_stat_statements` is installed, records
    /// it with its time and row count. Failed statements are not recorded.
    fn run(&mut self, stream: &mut Arc<TcpStream>, out: &mut Vec<u8>, stmt: &Statement,
           source: &str, params: Option<(&[u32], Vec<Value>)>) -> Result<QueryResult, Failure> {
        let started = if self.batch.statements_on() { Some(std::time::Instant::now()) } else { None };
        let prepared = match stmt { Statement::Execute(id, _) => self.statements.get(id).map(|p| p.text.clone()), _ => None };
        let mut result = self.run_statement(stream, out, stmt, source, params);
        // A concurrent index build commits its invalid index, then fails.
        if result.is_ok() {
            if let Some(e) = self.batch.failed_build() {
                self.finish(stream,true,out)?;
                result = Err(e.into());
            }
        }
        if let (Some(t), Ok(r)) = (started, &result) {
            let text = prepared.as_deref().unwrap_or(source);
            self.batch.record_statement(text, prepared.is_some(), &r.tag, t.elapsed().as_secs_f64() * 1000.0);
        }
        result
    }

    fn run_statement(&mut self, stream: &mut Arc<TcpStream>, out: &mut Vec<u8>, stmt: &Statement,
           source: &str, params: Option<(&[u32], Vec<Value>)>) -> Result<QueryResult, Failure> {
        self.check(stmt)?;
        self.batch.settings.start()?;
        let tag = match stmt {
            Statement::DeclareCursor(d) if self.portals.contains_key(&d.name) => {
                return Err(cursor::duplicate(&d.name).into());
            }
            Statement::Commit | Statement::Rollback => {
                if self.batch.status == b'I' {
                    let warning = SqlError::new("25P01", String::from("there is no transaction in progress"));
                    wire::put_notice(out, &diagnostic("WARNING", &warning, ""));
                }
                let commit = self.batch.status != b'E' && matches!(stmt, Statement::Commit);
                self.batch.status = b'I';
                self.finish(stream,commit, out)?;
                if commit { "COMMIT" } else { "ROLLBACK" }
            }
            Statement::TwoPhase(sql::TwoPhase::Prepare, gid) => {
                // PostgreSQL also prepares the implicit block of a query
                // string with several statements, after a warning.
                let implicit = self.batch.status == b'I' && self.batch.implicit_block;
                if implicit {
                    let warning = SqlError::new("25P01", String::from("there is no transaction in progress"));
                    wire::put_notice(out, &diagnostic("WARNING", &warning, ""));
                }
                if implicit || self.batch.status == b'T' {
                    self.batch.status = b'I';
                    self.portals.clear();
                    self.batch.prepare_transaction(gid, stream)?;
                    self.replication_warning(out);
                    "PREPARE TRANSACTION"
                } else {
                    // A failed block rolls back; no block at all only warns.
                    let commit = self.batch.status != b'E';
                    if commit {
                        let warning = SqlError::new("25P01", String::from("there is no transaction in progress"));
                        wire::put_notice(out, &diagnostic("WARNING", &warning, ""));
                    }
                    self.batch.status = b'I';
                    self.finish(stream,commit, out)?;
                    "ROLLBACK"
                }
            }
            Statement::TwoPhase(what, gid) => {
                let commit = *what == sql::TwoPhase::Commit;
                let tag = if commit { "COMMIT PREPARED" } else { "ROLLBACK PREPARED" };
                if self.batch.status != b'I' || self.batch.implicit_block || self.batch.pending() {
                    return Err(SqlError::new("25001", format!("{} cannot run inside a transaction block", tag)).into());
                }
                self.batch.finish_prepared(gid, commit, stream)?;
                self.replication_warning(out);
                tag
            }
            Statement::Chain(commit) => {
                if self.batch.status == b'I' {
                    let what = if *commit { "COMMIT" } else { "ROLLBACK" };
                    return Err(SqlError::new("25P01", format!("{} AND CHAIN can only be used in transaction blocks", what)).into());
                }
                let commit = *commit && self.batch.status != b'E';
                // A failure has undone what BEGIN and SET chose, but not
                // what the block inherited from the one that it chained.
                let characteristics = if self.batch.status != b'E' { self.batch.settings.characteristics() } else {
                    self.chained.clone().unwrap_or_else(|| self.batch.settings.default_characteristics())
                };
                let (mode, read_only, deferrable) = characteristics;
                self.batch.status = b'I';
                self.finish(stream,commit, out)?;
                let begin = if read_only { Statement::BeginReadOnly } else { Statement::BeginReadWrite };
                let (_,block) = self.execute(stream, out, &begin, "begin", Some(&mode), None, None)?;
                if block { self.batch.status = b'T'; }
                if deferrable { self.defer()?; }
                self.chained = Some((mode,read_only,deferrable));
                if commit { "COMMIT" } else { "ROLLBACK" }
            }
            Statement::Prepare(name, types, inner) => {
                let oids = self.batch.parameter_oids(types)?;
                self.prepare(name.clone(), Some((**inner).clone()), &oids, true)?;
                "PREPARE"
            }
            Statement::Deallocate(name) => {
                if let Some(id) = name {
                    self.statements.remove(id).ok_or_else(|| absent(id))?;
                    self.batch.statements().remove(id);
                    "DEALLOCATE"
                } else {
                    self.statements.retain(|name, _| name.is_empty());
                    self.batch.statements().clear();
                    "DEALLOCATE ALL"
                }
            }
            Statement::Discard(sql::Discard::All) => {
                if self.batch.status == b'I' && !self.batch.implicit_block && self.batch.pending() {
                    return Err(SqlError::new("25001", String::from("DISCARD ALL cannot be executed within a pipeline")).into());
                }
                let (result,_) = self.execute(stream, out, stmt, source, None, None, params)?;
                // Committed at once, so that a later error cannot bring back
                // part of the session that is already gone. Ends the portals.
                self.finish(stream,true,out)?;
                self.statements.retain(|name, _| name.is_empty());
                self.batch.statements().clear();
                return Ok(result);
            }
            // Plans of a prepared statement: of its execution with these values.
            Statement::Explain(e) if matches!(e.statement, Statement::Execute(..)) => {
                let Statement::Execute(id, args) = &e.statement else { return Err(absent("").into()); };
                let (p, sql) = self.executed(id, args, source)?;
                let inner = p.statement.clone().ok_or_else(|| absent(id))?;
                let explain = Statement::Explain(Box::new(sql::Explain { statement: inner, ..(**e).clone() }));
                let oids = p.desc.parameters.as_slice();
                let (result,_) = self.execute(stream, out, &explain, &sql, None, Some(args), Some((oids, Vec::new())))?;
                return Ok(result);
            }
            Statement::Maintenance { vacuum: false, spec, .. } if analyzing::beside_writers(&self.batch) => {
                return Ok(analyzing::command(&mut self.batch, stream, stmt, spec)?);
            }
            Statement::Execute(id, args) => {
                let (p, sql) = self.executed(id, args, source)?;
                p.runs.fetch_add(1,Ordering::Relaxed);
                let oids = &p.desc.parameters;
                let inner = p.statement.as_ref().ok_or_else(|| absent(id))?;
                if matches!(inner, Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly | Statement::BeginReadWrite | Statement::Commit | Statement::Rollback | Statement::Chain(_)) {
                    return Err(SqlError::new("0A000", String::from("cannot EXECUTE transaction control")).into());
                }
                let (result,_) = self.execute(stream, out, inner, &sql, None, Some(args), Some((oids.as_slice(), Vec::new())))?;
                p.check_columns(&result.columns)?;
                return Ok(result);
            }
            Statement::Copy(spec) => {
                let mode = isolation(stmt,source)?;
                self.batch.note_statement(stmt, stream, source, mode)?;
                if spec.input && self.batch.acquire()?.settings.read_only() {
                    return Err(SqlError::new("25006", "cannot execute COPY FROM in a read-only transaction".to_string()).into());
                }
                let mut context = None;
                let result = if spec.input {
                    self.copy_from(stream, out, stmt, source, mode, spec, &mut context)
                } else {
                    copy::output(socket(stream)?, out, &mut self.batch, spec)
                };
                // COPY converts what it frames, and flushes on the way.
                self.border.done(out);
                self.context = context;
                let count = result?;
                return Ok(command(format!("COPY {}", count)));
            }
            _ => {
                let mode = isolation(stmt,source)?;
                let (result,block) = self.execute(stream, out, stmt, source, mode, None, params)?;
                if block {
                    self.batch.status = b'T';
                    if matches!(stmt, Statement::Start(_) | Statement::Begin | Statement::BeginReadOnly | Statement::BeginReadWrite) {
                        self.chained = None;
                    }
                    if deferrable(stmt,source)? { self.defer()?; }
                }
                return Ok(result);
            }
        };
        Ok(command(String::from(tag)))
    }

    /// Make the transaction that has just begun deferrable.
    fn defer(&mut self) -> Result<(), SqlError> {
        self.batch.settings.set_deferrable();
        self.batch.acquire()?.settings.set_deferrable();
        Ok(())
    }

    /// Read the client's rows, then write them as one statement: on the
    /// newest snapshot, and again under the installer lease if that is refused.
    fn copy_from(&mut self, stream: &mut Arc<TcpStream>, out: &mut Vec<u8>, stmt: &Statement, text: &str,
                 mode: Option<&str>, spec: &sql::CopyStatement, context: &mut Option<String>) -> Result<usize, Failure> {
        let mut rows = copy::receive(socket(stream)?, out, &mut self.batch, spec, context)?;
        let mut retried = false;
        loop {
            if !retried { self.batch.rerun(); }
            self.batch.note_statement(stmt, stream, text, mode)?;
            *context = None;
            let result = copy::apply(&mut self.batch, spec, &mut rows, context);
            let db = self.batch.acquire()?;
            db.clear_probe();
            if result.is_err() && !retried && db.snapshot_denied() {
                drop(db.error_notices());
                retried = true;
                self.batch.force_lease();
                continue;
            }
            error_notices(out,db,&self.text);
            if result.is_ok() { self.batch.settings = db.settings.clone(); }
            return result;
        }
    }

    /// A snapshot reader that reached a write is never answered, even if
    /// a procedural handler caught the denial: the outcome is discarded
    /// and the statement reruns once under the installer lease. Results
    /// are materialized first, so nothing from the first run was sent.
    fn execute(&mut self, stream: &mut Arc<TcpStream>, out: &mut Vec<u8>, stmt: &Statement, text: &str,
               mode: Option<&str>, args: Option<&[sql::Expr]>, params: Option<(&[u32], Vec<Value>)>)
        -> Result<(QueryResult, bool), Failure> {
        if args.is_none() && self.turns(stmt) { return Ok((self.run_turning(stream, out, stmt, text, params)?, false)); }
        let mut retried = false;
        // Each rerun has one more of the names that it defines.
        let mut reruns = 0u32;
        loop {
            self.batch.note_statement(stmt, stream, text, mode)?;
            let db = self.batch.acquire()?;
            let result = match (&params, args) {
                (Some((oids, _)), Some(args)) =>
                    db.arguments(args, oids).and_then(|values| db.execute_params(stmt, oids, values)),
                (Some((oids, values)), None) => db.execute_params(stmt, oids, values.clone()),
                (None, _) => db.execute(stmt),
            };
            db.clear_probe();
            if result.is_err() && !retried && db.snapshot_denied() {
                drop(db.error_notices());
                if db.outdated() && reruns < 64 {
                    reruns = reruns.saturating_add(1);
                    db.again();
                    self.batch.rerun();
                } else {
                    retried = true;
                    self.batch.force_lease();
                }
                continue;
            }
            if result.is_err() { error_notices(out,db,&self.text); }
            let result = result?;
            let block = db.in_block();
            self.batch.settings = db.settings.clone();
            return Ok((result, block));
        }
    }

    fn emit(&mut self, stream: &mut Arc<TcpStream>, out: &mut Vec<u8>, result: &QueryResult, formats: &[i16],
            next: &mut usize, limit: i32, simple: bool, last: bool) -> Response {
        if *next == 0 {
            for notice in result.notices.iter().filter(|n| self.batch.settings.hears(n.severity)) {
                wire::put_notice(out, &diagnostic(notice.severity, &notice.error, &self.text));
            }
            if simple && result.columns.is_some() { describe(out, &result.columns, formats); }
        }
        // Before the commit below, so that an untranslatable message aborts.
        let latin1 = encoding::latin1(&self.batch.settings);
        self.border.seal(out, latin1)?;
        let max = if limit <= 0 { usize::MAX } else { limit as usize };
        let mut count = 0usize;
        for values in result.rows.iter().skip(*next).take(max) {
            self.batch.check_cancel()?;
            row(out, result, next.saturating_add(count), values, formats, latin1)?;
            self.border.done(out);
            flush_large(socket(stream)?, out)?;
            self.border.done(out);
            count = count.saturating_add(1);
        }
        // The last simple-query tag waits for commit. Delivery failures
        // before that point must still roll back earlier writes.
        if simple && last && self.batch.status == b'I' { self.finish(stream,true, out)?; }
        *next = next.saturating_add(count);
        if count == max {
            wire::put_empty(out, b's');
        } else if !simple && result.columns.is_some() && result.tag.starts_with("SELECT ") {
            wire::put_command_complete(out, &format!("SELECT {}", count));
        } else if !simple && result.tag.starts_with("FETCH ") {
            wire::put_command_complete(out, &format!("FETCH {}", count));
        } else {
            wire::put_command_complete(out, &result.tag);
        }
        Ok(())
    }

    /// The client's text as `standard_conforming_strings = on` would write it.
    fn conforming(&mut self, text: String, out: &mut Vec<u8>) -> Result<String, SqlError> {
        let settings = &self.batch.settings;
        if settings.value("standard_conforming_strings") != Some("off") { return Ok(text); }
        let found = sql::conforming::conforming(&text);
        let (new, warnings) = match found {
            Ok(found) => found,
            Err(e) => { self.text = text; return Err(e); }
        };
        if settings.value("escape_string_warning") != Some("off") && settings.hears("WARNING") {
            for w in &warnings { wire::put_notice(out, &diagnostic("WARNING", &w.error, &text)); }
        }
        Ok(new)
    }

    fn dispatch(&mut self, stream: &mut Arc<TcpStream>, out: &mut Vec<u8>, msg: Frontend) -> Response {
        match msg {
            Frontend::Query(text) => {
                self.statements.remove("");
                self.portals.remove("");
                self.registry.running(self.batch.settings.pid, &text);
                self.text = self.conforming(text, out)?;
                let (statements, texts, deferred) = match sql::parse_in(&self.text, Some(&self.batch.settings.database)) {
                    Ok(statements) => {
                        // Classify each statement by its own text. If the lexical
                        // split disagrees with the parser (BEGIN ATOMIC bodies),
                        // empty texts route every statement through the installer.
                        let texts = sources(&self.text,statements.len()).unwrap_or_default();
                        let texts = if texts.len() == statements.len() { texts }
                            else { vec![String::new(); statements.len()] };
                        (statements, texts, None)
                    }
                    Err(e) => {
                        let (statements, texts, error) = leading(&self.text, &self.batch.settings.database, e)?;
                        (statements, texts, Some(error))
                    }
                };
                if statements.is_empty() {
                    if let Some(error) = deferred { return Err(error.into()); }
                    if self.batch.status == b'I' { self.finish(stream,true, out)?; }
                    wire::put_empty_query_response(out);
                }
                let mut texts = texts.into_iter();
                let multi = statements.len() > 1 || deferred.is_some();
                let mut statements = statements.iter().peekable();
                while let Some(stmt) = statements.next() {
                    self.batch.implicit_block = multi;
                    let result = self.run(stream, out, stmt, &texts.next().unwrap_or_default(), None);
                    self.batch.implicit_block = false;
                    let result = result?;
                    let mut next = 0;
                    let formats = self.simple_formats(stmt);
                    self.emit(stream, out, &result, formats, &mut next, 0, true, statements.peek().is_none() && deferred.is_none())?;
                }
                if let Some(error) = deferred { return Err(error.into()); }
            }
            Frontend::Parse(name, text, types) => {
                self.registry.running(self.batch.settings.pid, &text);
                self.text = self.conforming(text, out)?;
                if name.is_empty() { self.statements.remove(""); }
                let mut stmts = sql::parse_in(&self.text, Some(&self.batch.settings.database))?;
                if stmts.len() > 1 {
                    return Err(SqlError::new("42601", String::from("cannot insert multiple commands into a prepared statement")).into());
                }
                self.prepare(name, stmts.pop(), &types, false)?;
                wire::put_empty(out, b'1');
            }
            Frontend::Bind(b) => {
                self.bind(b)?;
                wire::put_empty(out, b'2');
            }
            Frontend::Describe(statement, name) => {
                if statement {
                    let p = self.statements.get(&name).cloned().ok_or_else(|| absent(&name))?;
                    let columns = self.columns(&p)?;
                    wire::put_parameters(out, &p.desc.parameters);
                    describe(out, &columns, &[]);
                } else if let Some(p) = self.portals.get(&name) {
                    describe(out, &p.columns, &p.formats);
                } else {
                    self.describe_cursor(out, &name)?;
                }
            }
            Frontend::Execute(name, limit) => {
                let Some(mut p) = self.portals.remove(&name) else {
                    return self.execute_cursor(stream, out, &name, limit);
                };
                let prepared = &p.prepared;
                self.registry.running(self.batch.settings.pid, &prepared.text);
                self.text = prepared.text.clone();
                let mut keep = true;
                if let Some(stmt) = &prepared.statement {
                    if p.result.is_none() {
                        let params = (prepared.desc.parameters.as_slice(), std::mem::take(&mut p.values));
                        prepared.runs.fetch_add(1,Ordering::Relaxed);
                        self.batch.capture_portal = limit > 0;
                        let result = self.run(stream, out, stmt, &prepared.text, Some(params));
                        self.batch.capture_portal = false;
                        p.pin = self.batch.portal_pin.take();
                        let result = result?;
                        // DDL may also have run between Bind and Execute.
                        if !matches!(stmt, Statement::Fetch { .. }) { prepared.check_columns(&result.columns)?; }
                        p.result = Some(result);
                    }
                    if let Some(result) = &p.result {
                        self.emit(stream, out, result, &p.formats, &mut p.next, limit, false, false)?;
                        if limit == 0 || p.next >= result.rows.len() { p.pin = None; }
                    }
                    keep = !matches!(stmt, Statement::Commit | Statement::Rollback | Statement::Chain(_) | Statement::TwoPhase(sql::TwoPhase::Prepare, _));
                } else {
                    wire::put_empty_query_response(out);
                }
                if keep { self.portals.insert(name, p); }
            }
            Frontend::Close(statement, name) => {
                if statement { self.statements.remove(&name); self.batch.statements().remove(&name); }
                else if self.portals.remove(&name).is_none() { self.batch.cursors().close(&name); }
                wire::put_empty(out, b'3');
            }
            Frontend::FunctionCall(call) => self.function_call(stream, out, call)?,
            Frontend::Sync => {
                self.skip = false;
                if self.batch.status == b'I' { self.finish(stream,true, out)?; }
            }
            Frontend::Flush | Frontend::CopyDone | Frontend::CopyFail(_) | Frontend::CopyData(_) => {}
            Frontend::Terminate => return Err(Failure::End),
            Frontend::Unknown(tag) => {
                fatal(socket(stream)?, "08P01", &format!("invalid frontend message type {}", tag))?;
                return Err(Failure::End);
            }
        }
        Ok(())
    }

    fn exchange(&mut self, stream: &mut Arc<TcpStream>) -> Response {
        let mut out = socket(stream)?.batch();
        let mut reported = self.batch.settings.clone();
        self.border.done(&out);
        loop {
            if std::mem::take(&mut self.ready) { self.idle(stream)?; }
            let (tag, body) = frame(socket(stream)?)?;
            if self.skip && tag != b'S' && tag != b'X' { continue; }
            self.batch.cancel.store(false, Ordering::Relaxed);
            if self.stopped.load(Ordering::Acquire) { return Err(Failure::End); }
            self.context = None;
            let body = if encoding::latin1(&self.batch.settings) { encoding::request(tag, body) } else { body };
            let decoded = wire::decode(tag, &body);
            drop(body);
            let result = match decoded {
                Ok(msg) => self.dispatch(stream, &mut out, msg),
                Err(e) => Err(e.into()),
            };
            if self.stopped.load(Ordering::Acquire) { return Err(Failure::End); }
            let result = result.and_then(|()| {
                let latin1 = encoding::latin1(&self.batch.settings);
                Ok(self.border.seal(&mut out, latin1)?)
            });
            let failed = match result {
                Ok(()) => false,
                Err(Failure::Sql(error)) => {
                    let mut error = error;
                    if error.code == "57014" && self.batch.settings.transaction_expired().unwrap_or(false) {
                        socket(stream)?.flush_batch(&mut out,false)?;
                        self.border.done(&out);
                        let (code,message) = engine::TRANSACTION_TIMEOUT;
                        fatal(socket(stream)?,code,message)?;
                        return Err(Failure::End);
                    }
                    if error.code == "57014" && self.batch.settings.expired().unwrap_or(false) {
                        error.message = "canceling statement due to statement timeout".to_string();
                    }
                    let mut error = if self.batch.recoverable() { error } else {
                        self.finish(stream,false, &mut out).err().unwrap_or(error)
                    };
                    if let Some((detail,context)) = error.detail.as_deref().and_then(|d| d.split_once("\nCONTEXT:  ")) {
                        self.context = Some(context.to_string());
                        error.detail = Some(detail.to_string());
                    }
                    if self.batch.status == b'T' { self.batch.status = b'E'; }
                    wire::diagnostic(&mut out, b'E', &diagnostic("ERROR", &error, &self.text), error.context.as_deref().or(self.context.as_deref()));
                    let latin1 = encoding::latin1(&self.batch.settings);
                    if let Err(e) = self.border.seal(&mut out, latin1) {
                        wire::diagnostic(&mut out, b'E', &diagnostic("ERROR", &e, ""), None);
                        self.border.done(&out);
                    }
                    self.skip = !matches!(tag, b'Q' | b'S' | b'F');
                    true
                }
                Err(other) => return Err(other),
            };
            for (name, value) in self.batch.settings.changes(&reported) {
                wire::put_parameter_status(&mut out, name, &value);
            }
            reported = self.batch.settings.clone();
            // A setting that the client's encoding can't spell goes unreported.
            let latin1 = encoding::latin1(&self.batch.settings);
            let _ = self.border.seal(&mut out, latin1);
            let mut delivering = false;
            if matches!(tag, b'Q' | b'S' | b'F') {
                // Outside a transaction block, what has arrived goes out
                // before the client hears that the session is ready.
                if self.batch.status == b'I' { delivering = self.deliver(stream, &mut out)?; }
                self.registry.idle(self.batch.settings.pid, self.batch.status, self.batch.writer_xid(),
                    self.batch.settings.application_name());
                wire::put_ready_for_query(&mut out, self.batch.status);
                self.ready = true;
            }
            if failed || matches!(tag, b'Q' | b'S' | b'H' | b'F') || out.len() >= OUTPUT_LIMIT {
                if delivering { socket(stream)?.set_write_timeout(Some(Duration::from_secs(DELIVERY_SECONDS)))?; }
                socket(stream)?.flush_batch(&mut out,false)?;
                self.border.done(&out);
                if delivering { socket(stream)?.set_write_timeout(None)?; }
            }
        }
    }
}

impl Session<'_> {
    /// Wait for the next request under the idle and transaction timeouts.
    /// Without one the read that follows does the waiting, unless the session
    /// listens: then it looks at its mailbox between short waits.
    ///
    /// No notification is lost when it arrives as the session goes idle: it
    /// stays in the mailbox, which is looked at again before every wait, so
    /// one that comes between a look and the wait after it is sent `POLL_MS`
    /// later.
    fn idle(&mut self, stream: &mut Arc<TcpStream>) -> Response {
        let patience = self.batch.settings.patience(self.batch.status != b'I')?;
        let poll = Duration::from_millis(POLL_MS);
        let mut waited = Duration::ZERO;
        loop {
            let pid = self.batch.settings.pid;
            let listening = match self.batch.hub().waiting(pid) {
                notify::Waiting::Never => false,
                notify::Waiting::Nothing => true,
                notify::Waiting::Queued if self.batch.status != b'I' => true,
                notify::Waiting::Queued | notify::Waiting::Overflowed => {
                    let mut out = socket(stream)?.batch();
                    self.border.done(&out);
                    self.deliver(stream, &mut out)?;
                    socket(stream)?.set_write_timeout(Some(Duration::from_secs(DELIVERY_SECONDS)))?;
                    socket(stream)?.flush_batch(&mut out,false)?;
                    socket(stream)?.set_write_timeout(None)?;
                    true
                }
            };
            let left = patience.map(|(limit,..)| limit.saturating_sub(waited));
            if !listening && left.is_none() { return Ok(()); }
            let slice = match left {
                Some(left) if !listening || left < poll => left,
                _ => poll,
            };
            if socket(stream)?.wait(slice)? { return Ok(()); }
            waited = waited.saturating_add(slice);
            if let Some((limit,code,message)) = patience {
                if waited < limit { continue; }
                fatal(socket(stream)?,code,message)?;
                return Err(Failure::End);
            }
        }
    }

    /// Append the queued notifications to `out`, and say whether there were
    /// any. A session whose queue overflowed is ended instead.
    fn deliver(&mut self, stream: &mut Arc<TcpStream>, out: &mut Vec<u8>) -> Result<bool,Failure> {
        let Some(queued) = self.batch.hub().drain(self.batch.settings.pid) else {
            socket(stream)?.set_write_timeout(Some(Duration::from_secs(DELIVERY_SECONDS)))?;
            socket(stream)?.flush_batch(out,false)?;
            fatal(socket(stream)?,"54000","terminating connection because its notification queue is full")?;
            return Err(Failure::End);
        };
        for n in &queued { wire::put_notification(out, n.sender, &n.channel, &n.payload); }
        let latin1 = encoding::latin1(&self.batch.settings);
        if let Err(e) = self.border.seal(out, latin1) {
            socket(stream)?.flush_batch(out,false)?;
            fatal(socket(stream)?,e.code,&e.message)?;
            return Err(Failure::End);
        }
        Ok(!queued.is_empty())
    }
}

// Only a running statement shares the socket for a non-consuming
// disconnect probe. The protocol is its sole owner again before I/O.
fn socket(stream:&mut Arc<TcpStream>) -> Result<&mut TcpStream,Failure> {
    Arc::get_mut(stream).ok_or_else(||Failure::Connection(io::Error::from(io::ErrorKind::Other)))
}

fn command(tag: String) -> QueryResult {
    QueryResult { tag, typed_rows: Vec::new(), rows: Vec::new(), columns: None, notices: Vec::new() }
}

pub(super) fn messages(stream: &mut Arc<TcpStream>, shared: &Shared, space: Arc<spaces::Space>, cancel: Arc<AtomicBool>, admin: bool, settings: engine::Settings, database: &str, pid: u32, registry: &Registry, stopped: Arc<AtomicBool>) -> io::Result<()> {
    let mut session = Session { registry, stopped,
        batch: batch::Batch::new(shared, space, cancel, admin), skip: false, ready: true,
        portals: BTreeMap::new(), statements: BTreeMap::new(), chained: None, text: String::new(), context: None,
        border: encoding::Border::default(),
    };
    session.batch.settings = settings;
    session.batch.settings.database = database.to_string();
    session.batch.settings.pid = pid;
    session.batch.settings.port = stream.local_addr()?.port() as i32;
    // Batch::drop aborts on Terminate, EOF and short writes, even in COPY.
    let ended = session.exchange(stream);
    session.leave(stream);
    match ended {
        Err(Failure::Connection(error)) => Err(error),
        _ => Ok(()),
    }
}
