//! COPY records may span any number of CopyData frames, including a split
//! UTF-8 sequence, escape, doubled quote or CRLF. Buffer one logical row.
use crate::encoding;
use super::*;
use batch::Batch;
use protocol::{Failure, Response};
use sql::{CopySource, CopyStatement};
use engine::encoding::Encoding;
use sql::CopyHeader;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use types::Value;

/// Read all of COPY FROM's data, before any of it is written. No lock that
/// keeps other writers out is needed while the client sends it, and the rows
/// can be applied again on the serialized path.
pub(super) fn receive(stream: &mut TcpStream, out: &mut Vec<u8>, batch: &mut Batch,
                      spec: &CopyStatement, context: &mut Option<String>) -> Result<Spool, Failure> {
    let (table, list) = source(spec)?;
    let latin1 = converts(batch,spec)?;
    let columns = batch.acquire()?.copy_names(table,list,spec)?;
    wire::put_copy_response(out, true, columns.len(), spec.binary);
    stream.flush_batch(out,false)?;
    let path = format!("{}/copy_spool.{}", batch.settings.value("data_directory").unwrap_or("."), batch.settings.pid);
    let mut input = Input {
        spec, batch, context, name: &table.name, raw: Vec::new(),
        // One name for each session that the process serves.
        spool: Spool { memory: Vec::new(), file: None, records: 0, path, crlf: false },
        latin1,
        quoted: false, escaped: false, cr: false, ended: false,
        columns, started: false, skip: 0,
    };
    input.read(stream)?;
    Ok(input.spool)
}

/// Whether the data is in LATIN1. The fields of the binary format have the
/// session's encoding, whatever the option says.
fn converts(batch: &Batch, spec: &CopyStatement) -> Result<bool, SqlError> {
    let Some((name, at)) = &spec.encoding else { return Ok(encoding::latin1(&batch.settings)) };
    let named = Encoding::parse(name).ok_or_else(||
        SqlError::at("22023", String::from("argument to option \"encoding\" must be a valid encoding name"), *at))?;
    Ok(if spec.binary { encoding::latin1(&batch.settings) } else { named == Encoding::Latin1 })
}

/// Text of the client's in a message, cut as PostgreSQL cuts it.
fn shown(text: &str) -> String {
    if text.len() <= 100 { return text.to_string(); }
    let mut end = 0usize;
    for (at, c) in text.char_indices() {
        let next = at.saturating_add(c.len_utf8());
        if next > 100 { break; }
        end = next;
    }
    format!("{}...", text.get(..end).unwrap_or(""))
}

fn source(spec: &CopyStatement) -> Result<(&sql::QualifiedName,&Option<Vec<sql::Ident>>), SqlError> {
    match &spec.source {
        CopySource::Table(t, l) => Ok((t, l)),
        _ => Err(SqlError::new("0A000", String::from("COPY FROM requires a table"))),
    }
}

/// Write the rows that `receive` read, and fire the statement's triggers.
/// A failure leaves nothing of them behind.
pub(super) fn apply(batch: &mut Batch, spec: &CopyStatement, spool: &mut Spool,
                    context: &mut Option<String>) -> Result<usize, Failure> {
    let (table, list) = source(spec)?;
    let mut target = batch.acquire()?.copy_target(table,list,spec)?;
    let result = rows(batch, spec, &table.name, &mut target, spool, context);
    if result.is_err() {
        batch.rollback_copy(&target)?;
    }
    result
}

/// The most bytes of COPY data kept in memory.
const MEMORY: usize = 8 << 20;

/// The records of one COPY, each after its length. What does not fit in
/// memory goes to a file that has no name, so it leaves nothing behind.
pub(super) struct Spool {
    memory: Vec<u8>,
    file: Option<File>,
    path: String,
    records: usize,
    /// Whether the lines end in a carriage return.
    crlf: bool,
}

fn spool_error(e: io::Error) -> SqlError {
    if e.kind() == io::ErrorKind::StorageFull {
        SqlError::new("53100", format!("could not write to temporary file: {}", e))
    } else {
        SqlError::new("58030", format!("could not access temporary file: {}", e))
    }
}

impl Spool {
    fn push(&mut self, record: &[u8]) -> Result<(), SqlError> {
        let length = u32::try_from(record.len()).map_err(|_| SqlError::new("54000", String::from("COPY row too long")))?;
        self.memory.extend_from_slice(&length.to_le_bytes());
        self.memory.extend_from_slice(record);
        self.records = self.records.saturating_add(1);
        if self.memory.len() >= MEMORY { self.spill()?; }
        Ok(())
    }

    fn spill(&mut self) -> Result<(), SqlError> {
        if self.file.is_none() {
            let file = OpenOptions::new().read(true).write(true).create(true).truncate(true)
                .open(&self.path).map_err(spool_error)?;
            fs::remove_file(&self.path).map_err(spool_error)?;
            self.file = Some(file);
        }
        let file = self.file.as_mut().ok_or_else(|| spool_error(io::Error::from(io::ErrorKind::Other)))?;
        file.write_all(&self.memory).map_err(spool_error)?;
        self.memory.clear();
        Ok(())
    }

    /// The records from the first.
    fn reader(&mut self) -> Result<Box<dyn Read + '_>, SqlError> {
        if self.file.is_some() { self.spill()?; }
        match &mut self.file {
            Some(file) => {
                file.seek(SeekFrom::Start(0)).map_err(spool_error)?;
                Ok(Box::new(BufReader::new(file)))
            }
            None => Ok(Box::new(self.memory.as_slice())),
        }
    }
}

struct Input<'a, 'b> {
    spec: &'a CopyStatement,
    batch: &'a mut Batch<'b>,
    context: &'a mut Option<String>,
    name: &'a str,
    spool: Spool,
    raw: Vec<u8>,
    quoted: bool,
    escaped: bool,
    cr: bool,
    ended: bool,
    columns: Vec<String>,
    latin1: bool,
    /// In the binary format: whether the header was read, and how much of
    /// its extension is still to come.
    started: bool,
    skip: usize,
}

/// What a binary file starts with. Four bytes of flags and the length of the
/// header's extension follow.
const SIGNATURE: &[u8] = b"PGCOPY\n\xff\r\n\0";
const HEADER: usize = 19;

/// The length of the header's extension, or `None` if not all of the header
/// is there.
fn header(raw: &[u8]) -> Result<Option<usize>, SqlError> {
    if raw.get(..SIGNATURE.len()).is_some_and(|s| s != SIGNATURE) { return Err(bad("COPY file signature not recognized")); }
    let Some(flags) = encoding::int(raw, 11) else { return Ok(None) };
    if flags & 0x1_0000 != 0 { return Err(bad("invalid COPY file header (WITH OIDS)")); }
    if flags & !0xffff != 0 { return Err(bad("unrecognized critical flags in COPY file header")); }
    let Some(length) = encoding::int(raw, 15) else { return Ok(None) };
    usize::try_from(length).map(Some).map_err(|_| bad("invalid COPY file header (missing length)"))
}

/// A field, `None` if it is null, and what follows it.
type Bytes<'a> = (Option<&'a [u8]>, &'a [u8]);

/// The binary field at the start of `raw`, or `None` if not all of it is there.
fn field(raw: &[u8]) -> Result<Option<Bytes<'_>>, SqlError> {
    let Some(length) = encoding::int(raw, 0) else { return Ok(None) };
    let rest = raw.get(4..).unwrap_or(&[]);
    if length == -1 { return Ok(Some((None, rest))); }
    let length = usize::try_from(length).map_err(|_| bad("invalid field size"))?;
    Ok(match (rest.get(..length), rest.get(length..)) {
        (Some(value), Some(after)) => Some((Some(value), after)),
        _ => None,
    })
}

impl Input<'_, '_> {
    fn read(&mut self, stream: &mut TcpStream) -> Response {
        loop {
            let (tag, mut body) = protocol::frame(stream)?;
            self.batch.check_cancel()?;
            if (tag == b'd' && !self.spec.binary && self.latin1) || (tag == b'f' && encoding::latin1(&self.batch.settings)) {
                body = encoding::request(tag, body);
            }
            match tag {
                b'd' if self.spec.binary => {
                    self.raw.extend_from_slice(&body);
                    self.tuples()?;
                }
                b'c' if self.spec.binary && body.is_empty() => return self.finished(),
                b'd' => {
                    for byte in body { self.byte(byte)?; }
                }
                b'c' if body.is_empty() => {
                    if !self.raw.is_empty() { self.record()?; }
                    return Ok(());
                }
                b'f' => {
                    if let wire::Frontend::CopyFail(message) = wire::decode(tag, &body)? {
                        *self.context = Some(format!("COPY {}, line {}", self.name, self.spool.records.saturating_add(1)));
                        return Err(SqlError::new("57014", format!("COPY from stdin failed: {}", message)).into());
                    }
                }
                b'X' => return Err(Failure::End),
                b'H' | b'S' if body.is_empty() => {}
                _ => return Err(SqlError::new("08P01", format!("unexpected message type 0x{:02X} during COPY from stdin", tag)).into()),
            }
        }
    }

    /// Moves the whole rows at the start of `raw` to the spool.
    fn tuples(&mut self) -> Response {
        let raw = std::mem::take(&mut self.raw);
        let mut at = 0usize;
        if !self.started {
            if let Some(extension) = header(&raw)? {
                self.started = true;
                self.skip = extension;
                at = HEADER;
            }
        }
        if self.started {
            let skipped = self.skip.min(raw.len().saturating_sub(at));
            self.skip = self.skip.saturating_sub(skipped);
            at = at.saturating_add(skipped);
            while self.skip == 0 {
                let Some(length) = self.tuple(raw.get(at..).unwrap_or(&[]))? else { break };
                at = at.saturating_add(length);
            }
        }
        self.raw = if at == 0 { raw } else { raw.get(at..).unwrap_or(&[]).to_vec() };
        if self.raw.len() >= wire::MAX_MESSAGE_LENGTH as usize {
            return Err(SqlError::new("54000", String::from("COPY row too long")).into());
        }
        Ok(())
    }

    /// Spools the row at the start of `raw` and gives its length, or `None` if
    /// not all of it is there.
    fn tuple(&mut self, raw: &[u8]) -> Result<Option<usize>, Failure> {
        if self.ended {
            if raw.is_empty() { return Ok(None); }
            return Err(self.malformed("received copy data after EOF marker", None));
        }
        let (Some(&high), Some(&low)) = (raw.first(), raw.get(1)) else { return Ok(None) };
        let count = i16::from_be_bytes([high, low]);
        if count == -1 {
            self.ended = true;
            return Ok(Some(2));
        }
        let width = self.columns.len();
        if usize::try_from(count).ok() != Some(width) {
            return Err(self.malformed(&format!("row field count is {}, expected {}", count, width), None));
        }
        let start = raw.get(2..).unwrap_or(&[]);
        let mut rest = start;
        for i in 0..width {
            match field(rest) {
                Ok(Some((_, after))) => rest = after,
                Ok(None) => return Ok(None),
                Err(e) => return Err(self.malformed(&e.message, Some(i))),
            }
        }
        let length = start.len().saturating_sub(rest.len());
        self.spool.push(start.get(..length).unwrap_or(&[]))?;
        Ok(Some(length.saturating_add(2)))
    }

    /// The end of the data. The row count that ends a file may be missing.
    fn finished(&mut self) -> Response {
        if !self.started {
            return Err(bad(match self.raw.len() {
                0..=10 => "COPY file signature not recognized",
                11..=14 => "invalid COPY file header (missing flags)",
                _ => "invalid COPY file header (missing length)",
            }).into());
        }
        if self.skip != 0 { return Err(bad("invalid COPY file header (wrong length)").into()); }
        if self.raw.len() < 2 { return Ok(()); }
        let raw = std::mem::take(&mut self.raw);
        let mut rest = raw.get(2..).unwrap_or(&[]);
        let mut column = 0usize;
        while let Ok(Some((_, after))) = field(rest) {
            rest = after;
            column = column.saturating_add(1);
        }
        Err(self.malformed("unexpected EOF in COPY data", Some(column)))
    }

    /// An error in the row that comes after those in the spool.
    fn malformed(&mut self, message: &str, column: Option<usize>) -> Failure {
        let mut place = format!("COPY {}, line {}", self.name, self.spool.records.saturating_add(1));
        if let Some(name) = column.and_then(|i| self.columns.get(i)) { place.push_str(&format!(", column {}", name)); }
        *self.context = Some(place);
        bad(message).into()
    }

    fn byte(&mut self, b: u8) -> Response {
        if self.ended { return Ok(()); }
        if self.cr {
            self.cr = false;
            if b == b'\n' { return Ok(()); }
        }
        let s = self.spec;
        if self.escaped {
            self.escaped = false;
        } else if s.csv && b == s.quote {
            // Adjacent doubled quotes toggle twice, leaving the same state.
            self.quoted = !self.quoted;
        } else if (s.csv && self.quoted && b == s.escape) || (!s.csv && b == b'\\') {
            self.escaped = true;
        } else if !self.quoted && matches!(b, b'\n' | b'\r') {
            self.cr = b == b'\r';
            self.spool.crlf |= self.cr;
            return self.record();
        }
        if self.raw.len() >= wire::MAX_MESSAGE_LENGTH as usize {
            return Err(SqlError::new("54000", String::from("COPY row too long")).into());
        }
        self.raw.push(b);
        Ok(())
    }

    fn record(&mut self) -> Response {
        let raw = std::mem::take(&mut self.raw);
        if raw.as_slice() == b"\\." {
            self.ended = true;
            return Ok(());
        }
        self.spool.push(&raw)?;
        Ok(())
    }
}

fn rows(batch: &mut Batch, spec: &CopyStatement, name: &str, target: &mut engine::CopyTarget,
        spool: &mut Spool, context: &mut Option<String>) -> Result<usize, Failure> {
    let records = spool.records;
    let end = if spool.crlf { b'\r' } else { b'\n' };
    let mut reader = spool.reader()?;
    let mut raw = Vec::new();
    let mut count = 0usize;
    let mut skipped = 0usize;
    let mut line = 0usize;
    if records == 0 && spec.header == CopyHeader::Match {
        *context = Some(format!("COPY {}, line 1: \"\"", name));
        names(spec, &[], target)?;
    }
    for index in 0..records {
        batch.check_cancel()?;
        let mut length = [0u8;4];
        reader.read_exact(&mut length).map_err(spool_error)?;
        raw.resize(u32::from_le_bytes(length) as usize, 0);
        reader.read_exact(&mut raw).map_err(spool_error)?;
        line = line.saturating_add(1);
        // The lines in quotes count. PostgreSQL learns from the first row
        // how lines end, so it doesn't count those in it.
        if spec.csv && (index != 0 || end == b'\r') {
            line = line.saturating_add(raw.iter().filter(|&&b| b == end).count());
        }
        match row(batch, spec, name, target, (index == 0, line), &raw, context)? {
            Row::Written => count = count.saturating_add(1),
            Row::Skipped => skipped = skipped.saturating_add(1),
            Row::Dropped => {}
        }
    }
    *context = None;
    if skipped != 0 {
        batch.acquire()?.copy_notice(format!("{} {} skipped due to data type incompatibility", skipped,
            if skipped == 1 { "row was" } else { "rows were" }), None)?;
    }
    batch.acquire()?.copy_finish(target)?;
    Ok(count)
}

/// What became of one record.
enum Row {
    Written,
    /// The header, or a row that WHERE or a trigger dropped.
    Dropped,
    /// Left out by ON_ERROR ignore.
    Skipped,
}

impl Row {
    fn of(written: bool) -> Row { if written { Row::Written } else { Row::Dropped } }
}

/// Whether ON_ERROR ignore covers an error in a value: the type refuses it,
/// or a domain's constraint does.
fn soft(e: &SqlError, checked: bool) -> bool {
    match e.code.get(..2) {
        _ if checked => matches!(e.code, "23502" | "23514"),
        Some("22" | "42") => true,
        _ => false,
    }
}

/// Reports the value that ON_ERROR ignore skips a row for.
fn skip(batch: &mut Batch, spec: &CopyStatement, name: &str, line: usize, column: &str, value: Option<&str>) -> Result<Row, Failure> {
    if spec.verbose {
        let value = value.map_or_else(|| String::from("null input"), |v| format!("\"{}\"", shown(v)));
        batch.acquire()?.copy_notice(format!("skipping row due to data type incompatibility at line {} for column \"{}\": {}", line, column, value),
            Some(format!("COPY {}", name)))?;
    }
    Ok(Row::Skipped)
}

/// Checks a header against the names of the columns.
fn names(spec: &CopyStatement, raw: &[u8], target: &engine::CopyTarget) -> Response {
    let given = fields(spec, raw, usize::MAX)?;
    let width = target.columns.len();
    if given.len() != width {
        return Err(bad(&format!("wrong number of fields in header line: got {}, expected {}", given.len(), width)).into());
    }
    for (i, (got, (column, _))) in given.iter().zip(&target.columns).enumerate() {
        let got = match got {
            Field::Value(v) if v == column => continue,
            Field::Value(v) => format!("\"{}\"", v),
            Field::Null => format!("null value (\"{}\")", spec.null),
            Field::Default => format!("\"{}\"", spec.default.as_deref().unwrap_or("")),
        };
        return Err(bad(&format!("column name mismatch in header line field {}: got {}, expected \"{}\"", i.saturating_add(1), got, column)).into());
    }
    Ok(())
}

/// Parse and write one record. `place` says whether it is the first, and its line.
fn row(batch: &mut Batch, spec: &CopyStatement, name: &str, target: &mut engine::CopyTarget,
       place: (bool, usize), raw: &[u8], context: &mut Option<String>) -> Result<Row, Failure> {
    let (first, number) = place;
    let prefix = format!("COPY {}, line {}", name, number);
    if spec.binary {
        let row = received(batch, target, raw, &prefix, context)?;
        return match batch.acquire()?.copy_row(target, row) {
            Err(e) => {
                if let Some((name, _)) = target.invalid_field.and_then(|i| target.columns.get(i)) {
                    *context = Some(format!("{}, column {}", prefix, name));
                }
                Err(e.into())
            }
            Ok(written) => Ok(Row::of(written)),
        };
    }
    let text = wire::binary::text(raw)?;
    let line = format!("{}: \"{}\"", prefix, shown(&text));
    *context = Some(line);
    // An unfinished quoted field runs to the end of the data.
    if spec.csv && unterminated(spec, raw) { return Err(bad("unterminated CSV quoted field").into()); }
    if first && spec.header != CopyHeader::No {
        if spec.header == CopyHeader::Match { names(spec, raw, target)?; }
        return Ok(Row::Dropped);
    }
    let columns = &target.columns;
    let values = fields(spec, raw, columns.len())?;
    // The fields before a missing one are read first.
    let missing = columns.get(values.len()).map(|(column, _)| bad(&format!("missing data for column \"{}\"", column)));
    let mut row = Vec::new();
    let mut texts = Vec::new();
    for (i, ((column, ty), field)) in columns.iter().zip(values).enumerate() {
        let text = match field {
            Field::Default if !target.defaulted(i) => return Err(bad("unexpected default marker in COPY data")
                .with_detail(format!("Column \"{}\" has no default value.", column)).into()),
            Field::Default => {
                row.push(None);
                texts.push(None);
                continue;
            }
            Field::Null if target.force_not_null.get(i) == Some(&true) => Some(spec.null.clone()),
            Field::Null => None,
            Field::Value(v) if v == spec.null && target.force_null.get(i) == Some(&true) => None,
            Field::Value(v) => Some(v),
        };
        row.push(Some(match &text {
            None => Value::Null,
            Some(value) if target.unparsed(i) => Value::Text(value.to_string()),
            Some(value) => match types::parse_in(*ty, value, batch.settings.clock()?).and_then(|v| target.fit(i, v)) {
                Ok(v) => v,
                Err(e) if spec.ignore && soft(&e, false) => {
                    *context = None;
                    return skip(batch, spec, name, number, column, Some(value));
                }
                Err(error) => {
                    *context = Some(format!("{}, column {}: \"{}\"", prefix, column, shown(value)));
                    return Err(error.into());
                }
            },
        }));
        texts.push(text);
    }
    if let Some(e) = missing { return Err(e.into()); }
    // PostgreSQL reports only the line number during index insertion.
    let written = match batch.acquire()?.copy_row(target, row) {
        Err(e) => {
            if let Some(i) = target.invalid_field {
                if let Some((column,_)) = target.columns.get(i) {
                    let value = texts.get(i).and_then(|v| v.as_deref());
                    if spec.ignore && soft(&e, !target.unparsed(i)) {
                        *context = None;
                        let skipped = skip(batch, spec, name, number, column, value);
                        target.invalid_field = None;
                        return skipped;
                    }
                    let value = value.map_or_else(|| "null input".to_string(), |s| format!("\"{}\"",shown(s)));
                    *context = Some(format!("{}, column {}: {}",prefix,column,value));
                }
            }
            if e.code == "23505" { *context = Some(prefix); }
            return Err(e.into());
        }
        Ok(written) => written,
    };
    *context = None;
    Ok(Row::of(written))
}

/// The values of a row in the binary format.
fn received(batch: &mut Batch, target: &engine::CopyTarget, raw: &[u8], prefix: &str,
            context: &mut Option<String>) -> Result<Vec<Option<Value>>, Failure> {
    let latin1 = encoding::latin1(&batch.settings);
    let mut row = Vec::new();
    let mut rest = raw;
    for (i, (name, _)) in target.columns.iter().enumerate() {
        *context = Some(format!("{}, column {}", prefix, name));
        let Some((value, after)) = field(rest)? else { return Err(bad("unexpected EOF in COPY data").into()) };
        rest = after;
        let Some(bytes) = value else {
            row.push(Some(Value::Null));
            continue;
        };
        let oid = target.wire(i);
        let bytes = if latin1 { encoding::parameter(oid, 1, bytes)? } else { bytes.to_vec() };
        let value = protocol::parameter(oid, &bytes, 1, batch.settings.clock()?)?;
        let value = batch.acquire()?.client_value(oid, &value)?;
        row.push(Some(target.fit(i, value)?));
    }
    *context = Some(prefix.to_string());
    Ok(row)
}

/// Whether a CSV record ends inside quotes.
fn unterminated(s: &CopyStatement, raw: &[u8]) -> bool {
    let (mut quoted,mut escaped) = (false,false);
    for &b in raw {
        if escaped { escaped = false; }
        else if b == s.quote { quoted = !quoted; }
        else if quoted && b == s.escape { escaped = true; }
    }
    quoted
}

fn bad(message: &str) -> SqlError { SqlError::new("22P04", String::from(message)) }

/// A field of the text formats.
enum Field {
    Null,
    Default,
    Value(String),
}

/// The markers of null and default are compared before de-escaping. CSV
/// quotes always distinguish literal data from a marker.
fn fields(s: &CopyStatement, raw: &[u8], width: usize) -> Result<Vec<Field>, Failure> {
    let mut result = Vec::new();
    if width == 0 && raw.is_empty() { return Ok(result); }
    let mut pos = 0usize;
    loop {
        if result.len() >= width { return Err(bad("extra data after last expected column").into()); }
        let start = pos;
        let mut bytes = Vec::new();
        let mut quoted = false;
        let mut literal = false;
        while let Some(&b) = raw.get(pos) {
            if !quoted && b == s.delimiter { break; }
            pos = pos.saturating_add(1);
            if s.csv {
                let next = raw.get(pos).copied();
                if quoted && b == s.escape && (next == Some(s.escape) || next == Some(s.quote)) {
                    if let Some(ch) = next { bytes.push(ch); }
                    pos = pos.saturating_add(1);
                } else if b == s.quote {
                    literal = true;
                    quoted = !quoted;
                } else {
                    bytes.push(b);
                }
            } else if b == b'\\' {
                bytes.push(unescape(raw, &mut pos)?);
            } else {
                bytes.push(b);
            }
        }
        if quoted { return Err(bad("unterminated CSV quoted field").into()); }
        if !literal && raw.get(start..pos) == Some(s.null.as_bytes()) {
            result.push(Field::Null);
        } else if !literal && s.default.as_ref().is_some_and(|d| raw.get(start..pos) == Some(d.as_bytes())) {
            result.push(Field::Default);
        } else {
            result.push(Field::Value(wire::binary::text(&bytes)?));
        }
        if pos >= raw.len() { break; }
        pos = pos.saturating_add(1);
    }
    Ok(result)
}

fn unescape(raw: &[u8], pos: &mut usize) -> Result<u8, SqlError> {
    let b = *raw.get(*pos).ok_or_else(|| bad("end-of-copy marker corrupt"))?;
    *pos = pos.saturating_add(1);
    Ok(match b {
        b'b' => 8, b'f' => 12, b'n' => 10, b'r' => 13, b't' => 9, b'v' => 11,
        b'x' | b'0'..=b'7' => {
            let base = if b == b'x' { 16 } else { 8 };
            let mut value = if b == b'x' { 0u8 } else { b - b'0' };
            let mut found = false;
            for _ in 0..2 {
                match raw.get(*pos).and_then(|c| (*c as char).to_digit(base)) {
                    Some(digit) => {
                        value = value.wrapping_mul(base as u8).wrapping_add(digit as u8);
                        *pos = pos.saturating_add(1);
                        found = true;
                    }
                    None => break,
                }
            }
            if b == b'x' && !found { b } else { value }
        }
        _ => b,
    })
}

fn encode(s: &CopyStatement, out: &mut Vec<u8>, value: &str, force: bool, single: bool) {
    if s.csv {
        let quote = force || value == s.null || (single && value == "\\.") ||
            value.bytes().any(|b| b == s.delimiter || b == s.quote || b == b'\n' || b == b'\r');
        if quote { out.push(s.quote); }
        for b in value.bytes() {
            if quote && (b == s.quote || b == s.escape) { out.push(s.escape); }
            out.push(b);
        }
        if quote { out.push(s.quote); }
    } else {
        for b in value.bytes() {
            let escaped = match b {
                8 => b'b', 12 => b'f', 10 => b'n', 13 => b'r', 9 => b't', 11 => b'v',
                _ if b == s.delimiter || b == b'\\' => b,
                _ => { out.push(b); continue; }
            };
            out.push(b'\\');
            out.push(escaped);
        }
    }
}

pub(super) fn output(stream: &mut TcpStream, out: &mut Vec<u8>, batch: &mut Batch, s: &CopyStatement) -> Result<usize, Failure> {
    let latin1 = converts(batch, s)?;
    let result = batch.acquire()?.copy_source(&s.source, s.binary)?;
    let columns = result.columns.as_deref().unwrap_or_default();
    let force = batch.acquire()?.copy_quoted(s, columns)?;
    wire::put_copy_response(out, false, columns.len(), s.binary);
    let mut line = Vec::new();
    if s.binary {
        line.extend_from_slice(SIGNATURE);
        line.extend_from_slice(&[0; 8]);
        for (index, row) in result.rows.iter().enumerate() {
            batch.check_cancel()?;
            line.extend_from_slice(&i16::try_from(row.len()).unwrap_or(i16::MAX).to_be_bytes());
            for (i, (value, c)) in row.iter().zip(columns).enumerate() {
                let Some(text) = value else {
                    line.extend_from_slice(&(-1i32).to_be_bytes());
                    continue;
                };
                let mut bytes = protocol::binary_field(&result, index, i, c.type_oid, text)?;
                if latin1 { bytes = encoding::value(c.type_oid, c.type_size, 1, &bytes)?; }
                line.extend_from_slice(&i32::try_from(bytes.len()).unwrap_or(i32::MAX).to_be_bytes());
                line.extend_from_slice(&bytes);
            }
            wire::put_copy_data(out, &line);
            line.clear();
            flush_large(stream, out)?;
        }
        line.extend_from_slice(&(-1i16).to_be_bytes());
        wire::put_copy_data(out, &line);
        wire::put_empty(out, b'c');
        return Ok(result.rows.len());
    }
    if s.header != CopyHeader::No {
        for (i,c) in columns.iter().enumerate() {
            if i != 0 { line.push(s.delimiter); }
            encode(s, &mut line, &c.name, false, columns.len() == 1);
        }
        line.push(b'\n');
        if latin1 { line = encoding::encode(&line)?; }
        wire::put_copy_data(out, &line);
    }
    for row in &result.rows {
        batch.check_cancel()?;
        line.clear();
        for (i,(field,&forced)) in row.iter().zip(&force).enumerate() {
            if i != 0 { line.push(s.delimiter); }
            match field {
                None => line.extend_from_slice(s.null.as_bytes()),
                Some(value) => encode(s, &mut line, value, forced, columns.len() == 1),
            }
        }
        line.push(b'\n');
        if latin1 {
            wire::put_copy_data(out, &encoding::encode(&line)?);
        } else {
            wire::put_copy_data(out, &line);
        }
        flush_large(stream, out)?;
    }
    wire::put_empty(out, b'c');
    Ok(result.rows.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_header_as_far_as_it_came() {
        let whole = b"PGCOPY\n\xff\r\n\0\0\0\0\0\0\0\0\x03";
        assert!(header(whole).is_ok_and(|n| n == Some(3)));
        assert!(header(whole.get(..18).unwrap_or(&[])).is_ok_and(|n| n.is_none()));
        assert!(header(b"PGCOPY\n\xff\n\n\0").is_err());
        assert!(header(b"PGCOPY\n\xff\r\n\0\0\x01\0\0").is_err());
    }

    #[test]
    fn splits_fields() {
        assert!(field(b"\0\0\0\x02abc").is_ok_and(|f| f == Some((Some(b"ab".as_slice()), b"c".as_slice()))));
        assert!(field(b"\xff\xff\xff\xffc").is_ok_and(|f| f == Some((None, b"c".as_slice()))));
        assert!(field(b"\0\0\0\x02a").is_ok_and(|f| f.is_none()));
        assert!(field(b"\xff\xff\xff\xfe").is_err());
    }
}
