/// An error with PostgreSQL's fields: a SQLSTATE code, a message, and where in the query it is.
#[derive(Debug, Clone, PartialEq)]
pub struct SqlError {
    pub code: &'static str,
    pub message: String,
    /// A byte offset into the query text, which the server turns into a character position.
    pub position: Option<usize>,
    /// PostgreSQL's `DETAIL` field, such as "Key (id)=(1) already exists.".
    pub detail: Option<String>,
    pub hint: Option<String>,
    pub context: Option<String>,
    /// A user-supplied SQLSTATE in RAISE need not be a built-in code.
    /// Object names are captured before an exception rolls back its catalog.
    /// Boxed: most errors name no object, and errors are copied often.
    pub object: Option<Box<ErrorObject>>,
    pub custom_code: Option<String>,
}

/// The objects that an error names: the wire fields `s`, `t`, `c`, `d` and
/// `n`, and `R`, which drivers read for the one error where its value tells
/// them what to do. An empty string is a field that is not sent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ErrorObject {
    pub schema: String,
    pub table: String,
    pub column: String,
    pub datatype: String,
    pub constraint: String,
    pub routine: String,
}

impl SqlError {
    /// The named objects, to fill in.
    pub fn object_mut(&mut self) -> &mut ErrorObject { self.object.get_or_insert_with(Default::default) }

    pub fn state(&self) -> &str { self.custom_code.as_deref().unwrap_or(self.code) }

    pub fn new(code: &'static str, message: String) -> SqlError {
        SqlError { code, message, object: None, position: None, detail: None, hint: None, context: None, custom_code: None }
    }

    pub fn at(code: &'static str, message: String, position: usize) -> SqlError {
        SqlError { code, message, object: None, position: Some(position), detail: None, hint: None, context: None, custom_code: None }
    }

    pub fn with_constraint(mut self, schema:&str, table:&str, constraint:&str) -> Self {
        let object = self.object_mut();
        object.schema = schema.to_string();
        object.table = table.to_string();
        object.constraint = constraint.to_string();
        self
    }

    /// Names the column of a table that the error is about.
    pub fn with_column(mut self, schema:&str, table:&str, column:&str) -> Self {
        let object = self.object_mut();
        object.schema = schema.to_string();
        object.table = table.to_string();
        object.column = column.to_string();
        self
    }

    /// Names a type, and the constraint of it that failed if there is one.
    pub fn with_datatype(mut self, schema:&str, datatype:&str, constraint:&str) -> Self {
        let object = self.object_mut();
        object.schema = schema.to_string();
        object.datatype = datatype.to_string();
        object.constraint = constraint.to_string();
        self
    }

    pub fn with_detail(mut self, detail: String) -> SqlError {
        self.detail = Some(detail);
        self
    }

    pub fn with_hint(mut self, hint: String) -> SqlError {
        self.hint = Some(hint);
        self
    }

    /// Gives the error a position if it has none yet.
    pub fn or_at(mut self, position: usize) -> SqlError {
        if self.position.is_none() {
            self.position = Some(position);
        }
        self
    }
}

/// The SQLSTATE codes that rattleDB reports, with PostgreSQL's names.
pub mod codes {
    pub const WARNING: &str = "01000";
    pub const NO_ACTIVE_SQL_TRANSACTION: &str = "25P01";
    pub const FEATURE_NOT_SUPPORTED: &str = "0A000";
    pub const PROTOCOL_VIOLATION: &str = "08P01";
    pub const STRING_DATA_RIGHT_TRUNCATION: &str = "22001";
    pub const NUMERIC_VALUE_OUT_OF_RANGE: &str = "22003";
    pub const DIVISION_BY_ZERO: &str = "22012";
    pub const CHARACTER_NOT_IN_REPERTOIRE: &str = "22021";
    pub const INVALID_TEXT_REPRESENTATION: &str = "22P02";
    pub const INVALID_PARAMETER_VALUE: &str = "22023";
    pub const INVALID_SCHEMA_NAME: &str = "3F000";
    pub const UNDEFINED_PARAMETER: &str = "42P02";
    pub const INVALID_ROW_COUNT_IN_LIMIT_CLAUSE: &str = "2201W";
    pub const INVALID_ROW_COUNT_IN_RESULT_OFFSET_CLAUSE: &str = "2201X";
    pub const NOT_NULL_VIOLATION: &str = "23502";
    pub const UNIQUE_VIOLATION: &str = "23505";
    pub const SYNTAX_ERROR: &str = "42601";
    pub const UNDEFINED_COLUMN: &str = "42703";
    pub const UNDEFINED_TABLE: &str = "42P01";
    pub const UNDEFINED_FUNCTION: &str = "42883";
    pub const UNDEFINED_OBJECT: &str = "42704";
    pub const DUPLICATE_TABLE: &str = "42P07";
    pub const DUPLICATE_COLUMN: &str = "42701";
    pub const AMBIGUOUS_COLUMN: &str = "42702";
    pub const AMBIGUOUS_FUNCTION: &str = "42725";
    pub const DATATYPE_MISMATCH: &str = "42804";
    pub const CANNOT_COERCE: &str = "42846";
    pub const INVALID_COLUMN_REFERENCE: &str = "42P10";
    pub const GROUPING_ERROR: &str = "42803";
    pub const SYNTAX_ERROR_OR_ACCESS_RULE_VIOLATION: &str = "42000";
    pub const INVALID_TABLE_DEFINITION: &str = "42P16";
    pub const STATEMENT_TOO_COMPLEX: &str = "54001";
    pub const PROGRAM_LIMIT_EXCEEDED: &str = "54000";
    pub const TOO_MANY_COLUMNS: &str = "54011";
    pub const INVALID_ESCAPE_CHARACTER: &str = "22019";
    pub const INVALID_ESCAPE_SEQUENCE: &str = "22025";
    pub const INVALID_ARGUMENT_FOR_POWER_FUNCTION: &str = "2201F";
    pub const INVALID_ARGUMENT_FOR_LOG: &str = "2201E";
    pub const INTERNAL_ERROR: &str = "XX000";
    pub const SUCCESSFUL_COMPLETION: &str = "00000";
    pub const DUPLICATE_OBJECT_NOTICE: &str = "42P07";
}

/// A `double precision` in PostgreSQL's output format: the shortest digits that read back as the
/// same number, in positional notation when the decimal exponent is from -4 to 14, and otherwise
/// in scientific notation with a sign and at least two exponent digits (`1e+100`, `1e-05`).
pub fn format_float8(f: f64) -> String {
    if f.is_nan() {
        return String::from("NaN");
    }
    if f.is_infinite() {
        return String::from(if f > 0.0 { "Infinity" } else { "-Infinity" });
    }
    let mut out = String::new();
    if f.is_sign_negative() {
        out.push('-');
    }
    // `{:e}` gives the shortest digits that round-trip, like `1.2345e-7`.
    let scientific = format!("{:e}", f.abs());
    let (mantissa, exponent_text) = match scientific.split_once('e') {
        Some(parts) => parts,
        None => return scientific,
    };
    let exponent: i32 = match exponent_text.parse() {
        Ok(e) => e,
        Err(_) => return scientific,
    };
    let digits: Vec<char> = mantissa.chars().filter(|c| *c != '.').collect();

    if exponent >= -4 && exponent < 15 {
        if exponent >= 0 {
            let whole = (exponent as usize) + 1;
            for i in 0..whole {
                out.push(digits.get(i).copied().unwrap_or('0'));
            }
            if digits.len() > whole {
                out.push('.');
                for c in digits.iter().skip(whole) {
                    out.push(*c);
                }
            }
        } else {
            out.push_str("0.");
            for _ in 0..((-exponent - 1) as usize) {
                out.push('0');
            }
            for c in &digits {
                out.push(*c);
            }
        }
    } else {
        out.push(digits.first().copied().unwrap_or('0'));
        if digits.len() > 1 {
            out.push('.');
            for c in digits.iter().skip(1) {
                out.push(*c);
            }
        }
        out.push('e');
        out.push(if exponent < 0 { '-' } else { '+' });
        let magnitude = exponent.unsigned_abs();
        if magnitude < 10 {
            out.push('0');
        }
        out.push_str(&magnitude.to_string());
    }
    out
}

/// PostgreSQL's 22021 for the character of `length` bytes that starts `bytes`.
pub fn invalid_bytes(encoding: &str, length: usize, bytes: &[u8]) -> SqlError {
    let mut message = format!("invalid byte sequence for encoding \"{}\":", encoding);
    for (n, &byte) in bytes.iter().take(length).enumerate() {
        if byte == 0 && n > 0 { break; }
        message.push_str(&format!(" 0x{:02x}", byte));
    }
    SqlError::new("22021", message)
}

/// The error for the first zero byte or invalid character in `bytes`.
pub fn invalid_utf8(bytes: &[u8]) -> SqlError {
    let valid = std::str::from_utf8(bytes).map_or_else(|e| e.valid_up_to(), |s| s.len());
    let at = bytes.iter().position(|&b| b == 0).map_or(valid, |n| n.min(valid));
    let rest = bytes.get(at..).unwrap_or(&[]);
    let length = match rest.first().copied() {
        Some(0xc0..=0xdf) => 2,
        Some(0xe0..=0xef) => 3,
        Some(0xf0..=0xf7) => 4,
        _ => 1,
    };
    invalid_bytes("UTF8", length, rest)
}

/// `bytes` as UTF8 text without zero bytes.
pub fn utf8(bytes: &[u8]) -> Result<&str, SqlError> {
    match std::str::from_utf8(bytes) {
        Ok(text) if !bytes.contains(&0) => Ok(text),
        _ => Err(invalid_utf8(bytes)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_text_names_its_bytes() {
        let message = |bytes: &[u8]| utf8(bytes).err().map(|e| e.message).unwrap_or_default();
        let start = "invalid byte sequence for encoding \"UTF8\":";
        assert!(utf8("a\u{e9}".as_bytes()) == Ok("a\u{e9}"));
        assert!(message(b"a\0b\xff") == format!("{} 0x00", start));
        assert!(message(b"a\xffb") == format!("{} 0xff", start));
        assert!(message(b"\xe5\xe4") == format!("{} 0xe5 0xe4", start));
        assert!(message(b"\xc3\0") == format!("{} 0xc3", start));
    }
    #[test]
    fn diagnostic_position() {
        let e = SqlError::new("22023", String::new()).or_at(1).or_at(2);
        assert!(e.position == Some(1));
    }
}
