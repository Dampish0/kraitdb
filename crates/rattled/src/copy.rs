//! COPY records may span any number of CopyData frames, including a split
//! UTF-8 sequence, escape, doubled quote or CRLF. Buffer one logical row.
use crate::encoding;
use super::*;
use batch::Batch;
use protocol::{Failure, Response};
use sql::{CopySource, CopyStatement};
use types::Value;

pub(super) fn run(stream: &mut TcpStream, out: &mut Vec<u8>, batch: &mut Batch,
                  spec: &CopyStatement, context: &mut Option<String>) -> Result<usize, Failure> {
    if spec.input {
        let (table, list) = match &spec.source {
            CopySource::Table(t, l) => (t, l),
            _ => return Err(SqlError::new("0A000", String::from("COPY FROM requires a table")).into()),
        };
        let target = batch.acquire()?.copy_target(table, list)?;
        wire::put_copy_response(out, true, target.columns.len());
        stream.flush_batch(out,false)?;
        let mut input = Input {
            spec, batch, target, context, name: &table.name, line: 0, count: 0, raw: Vec::new(),
            quoted: false, escaped: false, cr: false, ended: false,
        };
        let result = input.read(stream);
        if result.is_err() {
            input.batch.rollback_copy(&input.target)?;
        }
        result
    } else {
        output(stream, out, batch, spec)
    }
}

struct Input<'a, 'b> {
    spec: &'a CopyStatement,
    batch: &'a mut Batch<'b>,
    target: engine::CopyTarget,
    context: &'a mut Option<String>,
    name: &'a str,
    line: usize,
    count: usize,
    raw: Vec<u8>,
    quoted: bool,
    escaped: bool,
    cr: bool,
    ended: bool,
}

impl Input<'_, '_> {
    fn read(&mut self, stream: &mut TcpStream) -> Result<usize, Failure> {
        loop {
            let (tag, mut body) = protocol::frame(stream)?;
            self.batch.check_cancel()?;
            if matches!(tag, b'd' | b'f') && encoding::latin1(&self.batch.settings) {
                body = encoding::request(tag, body);
            }
            match tag {
                b'd' => {
                    for byte in body { self.byte(byte)?; }
                }
                b'c' if body.is_empty() => {
                    if !self.raw.is_empty() { self.record()?; }
                    *self.context = None;
                    self.batch.acquire()?.copy_finish(&mut self.target)?;
                    return Ok(self.count);
                }
                b'f' => {
                    if let wire::Frontend::CopyFail(message) = wire::decode(tag, &body)? {
                        *self.context = Some(format!("COPY {}, line {}", self.name, self.line.saturating_add(1)));
                        return Err(SqlError::new("57014", format!("COPY from stdin failed: {}", message)).into());
                    }
                }
                b'X' => return Err(Failure::End),
                b'H' | b'S' if body.is_empty() => {}
                _ => return Err(SqlError::new("08P01", format!("unexpected message type 0x{:02X} during COPY from stdin", tag)).into()),
            }
        }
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
        self.line = self.line.saturating_add(1);
        let prefix = format!("COPY {}, line {}", self.name, self.line);
        let text = wire::binary::text(&raw)?;
        let line = format!("{}: \"{}\"", prefix, text.chars().take(100).collect::<String>());
        *self.context = Some(line.clone());
        if self.quoted { return Err(bad("unterminated CSV quoted field").into()); }
        if self.spec.header && self.line == 1 { return Ok(()); }
        let columns = &self.target.columns;
        let values = fields(self.spec, &raw, columns.len())?;
        if let Some((name, _)) = columns.get(values.len()) {
            return Err(bad(&format!("missing data for column \"{}\"", name)).into());
        }
        let mut row = Vec::new();
        for (i, ((name, ty), field)) in columns.iter().zip(&values).enumerate() {
            row.push(match field {
                None => Value::Null,
                Some(value) if self.target.unparsed(i) => Value::Text(value.to_string()),
                Some(value) => match types::parse_in(*ty, &value, self.batch.settings.clock()?) {
                    Ok(v) => v,
                    Err(error) => {
                        *self.context = Some(format!("{}, column {}: \"{}\"", prefix, name, value.chars().take(100).collect::<String>()));
                        return Err(error.into());
                    }
                },
            });
        }
        // PostgreSQL reports only the line number during index insertion.
        match self.batch.acquire()?.copy_row(&mut self.target, row) {
            Err(e) => {
                if let Some(i) = self.target.invalid_field {
                    if let Some((name,_)) = self.target.columns.get(i) {
                        let value = values.get(i).and_then(|v| v.as_ref()).map_or_else(|| "null input".to_string(),
                            |s| format!("\"{}\"",s.chars().take(100).collect::<String>()));
                        *self.context = Some(format!("{}, column {}: {}",prefix,name,value));
                    }
                }
                if e.code == "23505" { *self.context = Some(prefix); }
                return Err(e.into());
            }
            Ok(true) => self.count = self.count.saturating_add(1),
            Ok(false) => {}
        }
        *self.context = None;
        Ok(())
    }
}

fn bad(message: &str) -> SqlError { SqlError::new("22P04", String::from(message)) }

/// Null markers are compared before de-escaping. CSV quotes always
/// distinguish literal data from a matching null representation.
fn fields(s: &CopyStatement, raw: &[u8], width: usize) -> Result<Vec<Option<String>>, Failure> {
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
            result.push(None);
        } else {
            result.push(Some(wire::binary::text(&bytes)?));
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

fn output(stream: &mut TcpStream, out: &mut Vec<u8>, batch: &mut Batch, s: &CopyStatement) -> Result<usize, Failure> {
    let result = batch.acquire()?.copy_source(&s.source)?;
    let columns = result.columns.as_deref().unwrap_or_default();
    let mut force = vec![false; columns.len()];
    if let Some(names) = &s.force {
        for id in names {
            let slot = columns.iter().position(|c| c.name == id.name).and_then(|i| force.get_mut(i))
                .ok_or_else(|| SqlError::new("42703", format!("column \"{}\" does not exist", id.name)))?;
            *slot = true;
        }
        if names.is_empty() { for f in &mut force { *f = true; } }
    }
    wire::put_copy_response(out, false, columns.len());
    let latin1 = encoding::latin1(&batch.settings);
    let mut line = Vec::new();
    if s.header {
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
