//! Schema-directed DER. Only low tag numbers and definite, minimal lengths.
//! Readers borrow the original frame and never recurse into arbitrary data.
pub(super) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (byte, tail) = self.0.split_first()?;
        self.0 = tail;
        Some(*byte)
    }

    pub fn next_is(&self, tag: u8) -> bool {
        self.0.first() == Some(&tag)
    }

    pub fn take(&mut self, tag: u8) -> Option<&'a [u8]> {
        if self.byte()? != tag {
            return None;
        }
        let first = self.byte()?;
        let mut len = first as usize;
        if first >= 128 {
            let count = first & 127;
            if count == 0 || count > 4 || self.next_is(0) {
                return None;
            }
            len = 0;
            for _ in 0..count {
                len = len.checked_mul(256)?.checked_add(self.byte()? as usize)?;
            }
            if len < 128 {
                return None;
            }
        }
        let value = self.0.get(..len)?;
        self.0 = self.0.get(len..)?;
        Some(value)
    }

    pub fn end(self) -> Option<()> {
        if self.0.is_empty() { Some(()) } else { None }
    }

    pub fn only(mut self, tag: u8) -> Option<&'a [u8]> {
        let value = self.take(tag)?;
        self.end()?;
        Some(value)
    }

    pub fn expect_value(&mut self, tag: u8, value: &[u8]) -> Option<()> {
        if self.take(tag)? == value { Some(()) } else { None }
    }

    /// Positive, minimal, at most 256 bits. Used only on public signatures.
    pub fn integer(&mut self) -> Option<[u8; 32]> {
        let bytes = self.take(2)?;
        let (first, rest) = bytes.split_first()?;
        if *first >= 128 || (*first == 0 && *rest.first()? < 128) {
            return None;
        }
        let magnitude = if *first == 0 { rest } else { bytes };
        let mut out = [0; 32];
        out.get_mut(32usize.checked_sub(magnitude.len())?..)?.copy_from_slice(magnitude);
        Some(out)
    }
}

/// DER lengths depend only on the two published signature components.
pub(super) fn signature(r: &[u8; 32], s: &[u8; 32]) -> Vec<u8> {
    let mut body = Vec::with_capacity(70);
    for value in [r, s] {
        let mut bytes = value.as_slice();
        while bytes.len() > 1 && bytes.first() == Some(&0) {
            bytes = bytes.get(1..).unwrap_or_default();
        }
        let pad = bytes.first().copied().unwrap_or(0) >> 7;
        body.push(2);
        body.push(bytes.len() as u8 + pad);
        if pad != 0 {
            body.push(0);
        }
        body.extend_from_slice(bytes);
    }
    let mut result = vec![48, body.len() as u8];
    result.extend_from_slice(&body);
    result
}
