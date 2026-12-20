//! Version one rows are self-describing. Preserve float bits and decimal
//! scale exactly, including values that compare equal as SQL keys.
use crate::corrupt;
use types::{Decimal, SqlError, Value};

fn large() -> SqlError {
    SqlError::new("54000", "row field or column count exceeds format limit".to_string())
}

/// Encode a row independently of the heap tuple size limit.
pub fn encode_row(row: &[Value]) -> Result<Vec<u8>, SqlError> {
    let mut out = vec![1];
    out.extend_from_slice(&u32::try_from(row.len()).map_err(|_| large())?.to_le_bytes());
    for v in row {
        match v {
            Value::Null => out.push(0),
            Value::Bool(b) => out.push(if *b { 2 } else { 1 }),
            Value::Int4(n) => {
                out.push(3);
                out.extend_from_slice(&n.to_le_bytes());
            }
            Value::Int8(n) => {
                out.push(4);
                out.extend_from_slice(&n.to_le_bytes());
            }
            Value::Float8(n) => {
                out.push(5);
                out.extend_from_slice(&n.to_bits().to_le_bytes());
            }
            Value::Text(s) | Value::Bpchar(s) => {
                out.push(if matches!(v, Value::Bpchar(_)) { 8 } else { 6 });
                out.extend_from_slice(&u32::try_from(s.len()).map_err(|_| large())?.to_le_bytes());
                out.extend_from_slice(s.as_bytes());
            }
            Value::Numeric(d) => {
                out.push(7);
                out.extend_from_slice(&d.mantissa.to_le_bytes());
                out.extend_from_slice(&d.scale.to_le_bytes());
            }
        }
    }
    Ok(out)
}

pub(crate) struct Input<'a>(pub(crate) &'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], SqlError> {
        let bytes = self.0.get(..n).ok_or_else(corrupt)?;
        self.0 = self.0.get(n..).ok_or_else(corrupt)?;
        Ok(bytes)
    }

    pub(crate) fn byte(&mut self) -> Result<u8, SqlError> {
        self.take(1)?.first().copied().ok_or_else(corrupt)
    }

    pub(crate) fn short(&mut self) -> Result<u16, SqlError> {
        let mut bytes = [0; 2];
        bytes.copy_from_slice(self.take(2)?);
        Ok(u16::from_le_bytes(bytes))
    }

    pub(crate) fn word(&mut self) -> Result<u32, SqlError> {
        let mut bytes = [0; 4];
        bytes.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(bytes))
    }

    fn long(&mut self) -> Result<u64, SqlError> {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(bytes))
    }
}

/// Decode exactly one row. Never allocate from an unchecked length.
pub fn decode_row(bytes: &[u8]) -> Result<Vec<Value>, SqlError> {
    let mut input = Input(bytes);
    if input.byte()? != 1 {
        return Err(corrupt());
    }
    let count = input.word()? as usize;
    if count > input.0.len() {
        return Err(corrupt());
    }
    let mut row = Vec::new();
    for _ in 0..count {
        let value = match input.byte()? {
            0 => Value::Null,
            1 => Value::Bool(false),
            2 => Value::Bool(true),
            3 => Value::Int4(input.word()? as i32),
            4 => Value::Int8(input.long()? as i64),
            5 => Value::Float8(f64::from_bits(input.long()?)),
            tag @ (6 | 8) => {
                let n = input.word()? as usize;
                let text = String::from_utf8(input.take(n)?.to_vec()).map_err(|_| corrupt())?;
                if tag == 8 { Value::Bpchar(text) } else { Value::Text(text) }
            }
            7 => {
                let mut raw = [0; 16];
                raw.copy_from_slice(input.take(16)?);
                Value::Numeric(Decimal { mantissa: i128::from_le_bytes(raw), scale: input.word()? })
            }
            _ => return Err(corrupt()),
        };
        row.push(value);
    }
    if !input.0.is_empty() {
        return Err(corrupt());
    }
    Ok(row)
}
