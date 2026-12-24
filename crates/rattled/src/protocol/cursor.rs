//! SQL and PL/pgSQL cursors as the protocol sees them. PostgreSQL keeps them
//! and protocol portals in one namespace, so Describe, Execute and Close
//! Portal work on a cursor, which is how some drivers read one.
use super::*;
use sql::FetchDirection;

pub(super) fn duplicate(name: &str) -> SqlError {
    SqlError::new("42P03", format!("cursor \"{}\" already exists", name))
}

impl Session<'_> {
    /// The result formats of a simple-query `FETCH`: binary for a `DECLARE
    /// BINARY` cursor. The extended protocol's Bind chooses its own.
    pub(super) fn simple_formats(&self, stmt: &Statement) -> &'static [i16] {
        match stmt {
            Statement::Fetch { name, is_move: false, .. } if self.batch.cursors().binary(name) => &[1],
            _ => &[],
        }
    }

    pub(super) fn describe_cursor(&mut self, out: &mut Vec<u8>, name: &str) -> Response {
        let columns = self.batch.cursors().columns(name).ok_or_else(|| no_portal(name))?;
        describe(out, &Some(columns), &[]);
        Ok(())
    }

    /// Execute on a cursor reads forward, in text format. A full batch of
    /// `limit` rows suspends it.
    pub(super) fn execute_cursor(&mut self, stream: &mut Arc<TcpStream>, out: &mut Vec<u8>, name: &str, limit: i32) -> Response {
        // The failed transaction's cursors are gone already, so say this first.
        if self.batch.status == b'E' {
            return Err(SqlError::new("25P02", String::from("current transaction is aborted, commands ignored until end of transaction block")).into());
        }
        let cursors = self.batch.cursors();
        if !cursors.contains(name) { return Err(no_portal(name).into()); }
        let count = if limit > 0 { Some(i64::from(limit)) } else { None };
        let result = cursors.fetch(name, FetchDirection::Forward(count), false)?;
        let latin1 = super::encoding::latin1(&self.batch.settings);
        self.border.seal(out, latin1)?;
        for (index, values) in result.rows.iter().enumerate() {
            self.batch.check_cancel()?;
            row(out, &result, index, values, &[], latin1)?;
            self.border.done(out);
            flush_large(socket(stream)?, out)?;
            self.border.done(out);
        }
        if limit > 0 && Some(result.rows.len()) == usize::try_from(limit).ok() {
            wire::put_empty(out, b's');
        } else {
            wire::put_command_complete(out, &format!("SELECT {}", result.rows.len()));
        }
        Ok(())
    }
}
