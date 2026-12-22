//! The FunctionCall message: one function called by its OID, with no
//! statement text. libpq's large object functions use nothing else. It runs
//! as a SELECT of the function, so it has the same privileges, transaction
//! states and admission.
use super::*;

/// The binary size of a fixed-width argument type.
fn width(oid: u32) -> Option<usize> {
    match oid { 16 => Some(1), 21 => Some(2), 23 | 26 => Some(4), 20 => Some(8), _ => None }
}

fn argument(oid: u32, n: usize, bytes: &[u8], format: i16, clock: types::Clock) -> Result<Value, Failure> {
    if format == 1 {
        if let Some(size) = width(oid) {
            if bytes.len() < size { return Err(SqlError::new("08P01", "insufficient data left in message".to_string()).into()); }
            if bytes.len() > size {
                return Err(SqlError::new("22P03", format!("incorrect binary data format in function argument {}", n)).into());
            }
        }
    }
    parameter(oid, bytes, format, clock)
}

fn format(code: i16) -> Result<i16, SqlError> {
    if code == 0 || code == 1 { Ok(code) }
    else { Err(SqlError::new("22023", format!("unsupported format code: {}", code))) }
}

/// The only value of the result, in the format asked for.
fn encode(result: &QueryResult, code: i16) -> Result<Option<Vec<u8>>, Failure> {
    let code = format(code)?;
    let oid = result.columns.as_ref().and_then(|c| c.first()).map_or(0, |c| c.type_oid);
    let Some(Some(text)) = result.rows.first().and_then(|r| r.first()) else { return Ok(None); };
    // void has no bytes in either format.
    if oid == 2278 { return Ok(Some(Vec::new())); }
    if code == 0 { return Ok(Some(text.as_bytes().to_vec())); }
    Ok(Some(match result.typed_rows.first().and_then(|r| r.first()) {
        Some(v) if oid >= 16384 || oid == 2249 || types::Type::extended(oid).is_some() => types::send(v)?,
        _ => wire::binary::send(oid, text)?,
    }))
}

impl Session<'_> {
    pub(super) fn function_call(&mut self, stream: &mut Arc<TcpStream>, out: &mut Vec<u8>, call: wire::FunctionCall) -> Response {
        self.text = String::new();
        if self.batch.status == b'E' {
            return Err(SqlError::new("25P02", String::from("current transaction is aborted, commands ignored until end of transaction block")).into());
        }
        let (text, types) = self.batch.function_target(call.oid)?;
        if call.values.len() != types.len() {
            return Err(SqlError::new("08P01", format!("function call message contains {} arguments but function requires {}",
                call.values.len(), types.len())).into());
        }
        let mut values = Vec::new();
        for (i, (&oid, bytes)) in types.iter().zip(&call.values).enumerate() {
            let code = format(wire::format_at(&call.formats, i))?;
            values.push(match bytes {
                None => Value::Null,
                Some(bytes) => argument(oid, i.saturating_add(1), bytes, code, self.batch.settings.clock()?)?,
            });
        }
        let statement = sql::parse_in(&text, Some(&self.batch.settings.database))?.pop()
            .ok_or_else(|| SqlError::new("XX000", "empty function call".to_string()))?;
        // The registry and the engine see the text; errors have no position in it.
        self.registry.running(self.batch.settings.pid, &text);
        let result = self.run_statement(stream, out, &statement, &text, Some((&types, values))).map_err(|e| match e {
            Failure::Sql(mut e) => { e.position = None; Failure::Sql(e) }
            other => other,
        })?;
        for notice in result.notices.iter().filter(|n| self.batch.settings.hears(n.severity)) {
            wire::put_notice(out, &diagnostic(notice.severity, &notice.error, &self.text));
        }
        let value = encode(&result, call.result)?;
        if self.batch.status == b'I' { self.finish(stream, true, out)?; }
        wire::put_function_response(out, value.as_deref());
        Ok(())
    }
}
