use super::*;

fn short() -> SqlError {
    error("08P01", "insufficient data left in message")
}

fn word(bytes: &[u8], offset: usize) -> Result<u16, SqlError> {
    let a = *bytes.get(offset).ok_or_else(short)?;
    let b = *bytes.get(offset + 1).ok_or_else(short)?;
    Ok(u16::from_be_bytes([a, b]))
}

fn invalid(field: &str) -> SqlError {
    SqlError::new("22P03", format!("invalid {} in external \"numeric\" value", field))
}

impl Numeric {
    /// PostgreSQL numeric_send payload, without the message's length prefix.
    pub fn send(&self) -> Vec<u8> {
        let sign: u16 = match self.kind {
            Nan => 0xc000,
            PlusInf => 0xd000,
            MinusInf => 0xf000,
            Negative => 0x4000,
            _ => 0,
        };
        // PostgreSQL transmits bit 5 of dscale for either infinity.
        let scale = if matches!(self.kind, PlusInf | MinusInf) { 32 } else { self.dscale as u16 };
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(self.digits.len() as u16).to_be_bytes());
        bytes.extend_from_slice(&(self.weight as i16).to_be_bytes());
        bytes.extend_from_slice(&sign.to_be_bytes());
        bytes.extend_from_slice(&scale.to_be_bytes());
        for d in self.digits.iter() {
            bytes.extend_from_slice(&d.to_be_bytes());
        }
        bytes
    }

    /// Consume exactly one payload. Like numeric_recv, validate every group
    /// (even on specials) and discard fractional digits beyond dscale.
    pub fn recv(bytes: &[u8]) -> Result<Self, SqlError> {
        let n = word(bytes, 0)? as usize;
        let weight = word(bytes, 2)? as i16 as i32;
        let kind = match word(bytes, 4)? {
            0 => Positive,
            0x4000 => Negative,
            0xc000 => Nan,
            0xd000 => PlusInf,
            0xf000 => MinusInf,
            _ => return Err(invalid("sign")),
        };
        let scale = word(bytes, 6)? as i32;
        if scale > MAX_SCALE {
            return Err(invalid("scale"));
        }
        let mut digits = Vec::new();
        for i in 0..n {
            let d = word(bytes, 8 + 2 * i)?;
            if d >= 10000 {
                return Err(invalid("digit"));
            }
            digits.push(d);
        }
        if bytes.len() != 8 + 2 * n {
            return Err(error("22P03", "incorrect binary data format"));
        }
        if !matches!(kind, Positive | Negative) {
            return Ok(Self::empty(kind));
        }
        Self::finite(kind == Negative, weight, scale, digits).quantize(scale, false).checked()
    }

    /// Prefix-free ascending B+tree key. Compare as unsigned bytes. For a
    /// descending column complement the whole key, including its type byte.
    pub fn key(&self) -> Vec<u8> {
        let mut bytes = vec![self.kind as u8];
        if matches!(self.kind, Negative | Positive) {
            let mask = if self.negative() { u16::MAX } else { 0 };
            bytes.extend_from_slice(&(((self.weight + 32768) as u16) ^ mask).to_be_bytes());
            for d in self.digits.iter() {
                bytes.extend_from_slice(&((*d + 1) ^ mask).to_be_bytes());
            }
            bytes.extend_from_slice(&mask.to_be_bytes());
        }
        bytes
    }
}
