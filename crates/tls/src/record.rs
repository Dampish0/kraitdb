//! Record protection and reassembly. Never expose unauthenticated bytes.
use super::*;

const BLOCK: usize = 16384;
const LIMIT: u64 = 1 << 24;
const MAX_HANDSHAKE: usize = 64 * 1024;
const MAX_CERTIFICATE: usize = 1100000;

/// Include the handshake header in the limit. Only the client waits for
/// Certificate, whose ordered chain can exceed a single 64 KiB vector.
fn message_length(kind: u8, a: u8, b: u8, c: u8) -> T<usize> {
    let len = 4 + u32::from_be_bytes([0,a,b,c]) as usize;
    let limit = if kind == 11 { MAX_CERTIFICATE } else { MAX_HANDSHAKE };
    if len > limit { Err(DECODE) } else { Ok(len) }
}

pub struct Traffic {
    suite: u16,
    secret: Option<Secret>,
    key: Aead,
    iv: [u8;12],
    seq: u64,
}

impl Traffic {
    pub fn new(suite: u16, secret: Secret) -> T<Self> {
        let mut traffic = Self::from_secret(suite,&secret)?;
        traffic.secret = Some(secret);
        Ok(traffic)
    }

    pub fn from_secret(suite: u16, secret: &Secret) -> T<Self> {
        let h = hash(suite);
        let k = h.expand_label(secret.bytes(),b"key",b"",if suite == 0x1301 {16} else {32}).ok_or(INTERNAL)?;
        let key = if suite == 0x1303 { Aead::chacha20_poly1305(k.bytes()) } else { Aead::aes_gcm(k.bytes()) };
        let v = h.expand_label(secret.bytes(),b"iv",b"",12).ok_or(INTERNAL)?;
        let iv = v.bytes().try_into().map_err(|_| INTERNAL)?;
        Ok(Self { suite, secret:None, key:key.ok_or(INTERNAL)?, iv, seq:0 })
    }

    fn update(&mut self) -> T<()> {
        let h = hash(self.suite);
        let next = h.expand_label(self.secret.as_ref().ok_or(INTERNAL)?.bytes(),b"traffic upd",b"",h.size()).ok_or(INTERNAL)?;
        *self = Self::new(self.suite,next)?;
        Ok(())
    }

    fn nonce(&mut self) -> T<[u8;12]> {
        if self.seq >= LIMIT { return Err(UNEXPECTED); }
        let mut nonce = self.iv;
        for (dst,b) in nonce.iter_mut().rev().zip(self.seq.to_be_bytes().iter().rev()) { *dst ^= *b; }
        self.seq += 1;
        Ok(nonce)
    }

    pub(super) fn open(&mut self, header: &[u8], data: &mut Vec<u8>) -> T<u8> {
        let n = data.len().checked_sub(16).ok_or(MAC)?;
        let tag: [u8;16] = data.get(n..).ok_or(MAC)?.try_into().map_err(|_| MAC)?;
        data.truncate(n);
        let nonce = self.nonce()?;
        if !self.key.open(&nonce,header,data,&tag) { return Err(MAC); }
        if n > BLOCK + 1 { return Err(OVERFLOW); }
        loop {
            match data.pop() {
                Some(0) => {}
                Some(id @ (21 | 22 | 23)) => return Ok(id),
                _ => return Err(UNEXPECTED),
            }
        }
    }
}

pub(super) fn exact(raw: &mut TcpStream, budget: Option<(Instant,Duration)>, mut dst: &mut [u8]) -> T<()> {
    while !dst.is_empty() {
        if let Some((start,total)) = budget {
            let elapsed = Instant::try_now().map_err(|_| CLOSED)?.duration_since(start);
            let d = total.checked_sub(elapsed).filter(|d| !d.is_zero()).ok_or(CLOSED)?;
            raw.set_read_timeout(Some(d)).map_err(|_| CLOSED)?;
        }
        let n = raw.read(dst).map_err(|_| CLOSED)?;
        if n == 0 { return Err(CLOSED); }
        dst = dst.get_mut(n..).ok_or(INTERNAL)?;
    }
    Ok(())
}

pub(super) fn size(kind: u8, len: u16, protected: bool) -> T<usize> {
    let n = len as usize;
    if n > BLOCK + if protected && kind == 23 {256} else {0} { return Err(OVERFLOW); }
    if !matches!(kind,20..=23) || n == 0 { return Err(UNEXPECTED); }
    Ok(n)
}

impl Stream {
    pub(super) fn fail(&mut self, code: u8) -> io::Error {
        if !self.failed && code != CLOSED { let _ = self.send(21,&[2,code]); }
        self.failed = true;
        invalid()
    }

    /// Reserve header space once. Protocol encoders append directly to this
    /// buffer so SQL and COPY never need a second plaintext record buffer.
    pub fn batch(&self) -> Vec<u8> {
        if self.done { vec![0;5] } else { Vec::new() }
    }

    pub fn flush_batch(&mut self, out: &mut Vec<u8>, partial: bool) -> io::Result<()> {
        if self.failed { return Err(invalid()); }
        if !self.done {
            self.raw.write_all(out)?;
            out.clear();
            return Ok(());
        }
        self.seal_batch(out,partial).map_err(|e| self.fail(e))
    }

    /// The next header overwrites already sent ciphertext. Borrow 17 bytes
    /// from the next chunk for the inner type and tag, restoring them before
    /// sealing that chunk. Only the final short tail can move between flushes.
    fn seal_batch(&mut self, out: &mut Vec<u8>, partial: bool) -> T<()> {
        let end = out.len();
        let mut start = 5usize;
        out.resize(end.checked_add(17).ok_or(INTERNAL)?,0);
        while start < end {
            let count = (end - start).min(BLOCK);
            if partial && count < BLOCK { break; }
            if self.tx.as_ref().map_or(true,|k| k.seq >= LIMIT - 1) { self.rotate(1)?; }
            let key = self.tx.as_mut().ok_or(INTERNAL)?;
            let stop = start + count;
            let [hi,lo] = ((count+17) as u16).to_be_bytes();
            let hdr = [23,3,3,hi,lo];
            let base = start - 5;
            out.get_mut(base..start).ok_or(INTERNAL)?.copy_from_slice(&hdr);
            let saved: [u8;17] = out.get(stop..stop+17).ok_or(INTERNAL)?.try_into().map_err(|_| INTERNAL)?;
            *out.get_mut(stop).ok_or(INTERNAL)? = 23;
            let nonce = key.nonce()?;
            let tag = key.key.seal(&nonce,&hdr,out.get_mut(start..=stop).ok_or(INTERNAL)?).ok_or(INTERNAL)?;
            out.get_mut(stop+1..stop+17).ok_or(INTERNAL)?.copy_from_slice(&tag);
            self.raw.write_all(out.get(base..stop+17).ok_or(INTERNAL)?).map_err(|_| CLOSED)?;
            out.get_mut(stop..stop+17).ok_or(INTERNAL)?.copy_from_slice(&saved);
            start = stop;
        }
        let tail = end.checked_sub(start).ok_or(INTERNAL)?;
        if tail != 0 && start > 5 {
            for i in 0..tail {
                let b = *out.get(start+i).ok_or(INTERNAL)?;
                *out.get_mut(5+i).ok_or(INTERNAL)? = b;
            }
        }
        out.truncate(5 + tail);
        Ok(())
    }

    /// The caller already batches wire messages. Seal one chunk per syscall.
    pub(super) fn send(&mut self, kind: u8, bytes: &[u8]) -> T<()> {
        for part in bytes.chunks(BLOCK) {
            let len = part.len() + if self.tx.is_some() {17} else {0};
            let [hi,lo] = (len as u16).to_be_bytes();
            let hdr = [if self.tx.is_some() {23} else {kind},3,3,hi,lo];
            self.output.clear();
            self.output.extend_from_slice(&hdr);
            self.output.extend_from_slice(part);
            if let Some(key) = &mut self.tx {
                self.output.push(kind);
                let nonce = key.nonce()?;
                let tag = key.key.seal(&nonce,&hdr,self.output.get_mut(5..).ok_or(INTERNAL)?).ok_or(INTERNAL)?;
                self.output.extend_from_slice(&tag);
            }
            self.raw.write_all(&self.output).map_err(|_| CLOSED)?;
        }
        Ok(())
    }

    fn receive(&mut self) -> T<u8> {
        self.pos = 0;
        for _ in 0..32 {
            let mut hdr = [0u8;5];
            let n = self.prefix.len();
            hdr.get_mut(..n).ok_or(INTERNAL)?.copy_from_slice(&self.prefix);
            self.prefix.clear();
            exact(&mut self.raw,self.budget,hdr.get_mut(n..).ok_or(INTERNAL)?)?;
            let [mut kind,_,_,hi,lo] = hdr;
            let len = size(kind,u16::from_be_bytes([hi,lo]),self.rx.is_some())?;
            self.input.resize(len,0);
            exact(&mut self.raw,self.budget,&mut self.input)?;
            if kind == 20 {
                // A compatibility CCS is only legal between whole handshake
                // messages, including during the HelloRetryRequest flight.
                if self.suite != 0 && !self.done && self.pending.is_empty() && self.input == [1] {
                    continue;
                }
                return Err(UNEXPECTED);
            }
            if let Some(key) = &mut self.rx {
                if kind != 23 { return Err(UNEXPECTED); }
                kind = key.open(&hdr,&mut self.input)?;
            } else if kind == 23 { return Err(UNEXPECTED); }
            if kind == 21 {
                if self.input.len() != 2 { return Err(DECODE); }
                self.eof = self.input.last() == Some(&0);
                return Err(CLOSED);
            }
            if self.done && self.rx.as_ref().map_or(false, |key| key.seq == LIMIT - 1024) {
                self.rotate(1)?;
            }
            if kind == 23 && self.input.is_empty() { continue; }
            if self.input.is_empty() { return Err(UNEXPECTED); }
            return Ok(kind);
        }
        Err(UNEXPECTED)
    }

    /// Handshake headers and bodies can straddle records. At a key change
    /// the last message must finish exactly on the record boundary.
    pub(super) fn next(&mut self, kind: u8, boundary: bool) -> T<Vec<u8>> {
        loop {
            if let Some(&tag) = self.pending.first() {
                if tag != kind { return Err(UNEXPECTED); }
            }
            if let Some(&[_,a,b,c]) = self.pending.get(..4) {
                let len = message_length(kind,a,b,c)?;
                if self.pending.len() >= len {
                    if boundary && self.pending.len() != len { return Err(UNEXPECTED); }
                    let rest = self.pending.split_off(len);
                    return Ok(std::mem::replace(&mut self.pending,rest));
                }
            }
            if self.receive()? != 22 { return Err(UNEXPECTED); }
            // Both initial and retry ClientHello end on record boundaries.
            // Reject surplus bytes before growing the reassembly buffer.
            if kind == 1 && self.input.len() > MAX_HANDSHAKE.saturating_sub(self.pending.len()) {
                return Err(DECODE);
            }
            self.pending.extend_from_slice(&self.input);
            self.input.clear();
        }
    }

    fn rotate(&mut self, request: u8) -> T<()> {
        self.send(22,&[24,0,0,1,request])?;
        self.tx.as_mut().ok_or(INTERNAL)?.update()
    }

    pub fn key_update(&mut self) -> io::Result<()> {
        if !self.done || self.failed { return Err(invalid()); }
        self.rotate(1).map_err(|e| self.fail(e))
    }

    fn application(&mut self) -> T<()> {
        for _ in 0..64 {
            if self.pending.is_empty() {
                match self.receive()? {
                    23 => return Ok(()),
                    22 => { self.pending.extend_from_slice(&self.input); self.input.clear(); }
                    _ => return Err(UNEXPECTED),
                }
            }
            match self.pending.first() {
                Some(24) => {
                    let msg = self.next(24,true)?;
                    let request = match msg.get(4..) { Some(&[v]) if v <= 1 => v, _ => return Err(INVALID) };
                    self.rx.as_mut().ok_or(INTERNAL)?.update()?;
                    if request == 1 { self.rotate(0)?; }
                }
                // Validate and discard NewSessionTicket. Never cache or resume.
                Some(4) if self.verification().is_some() => {
                    let msg = self.next(4,false)?;
                    let mut s = msg.get(4..).ok_or(DECODE)?;
                    take(&mut s,8)?;
                    vector(&mut s,1)?;
                    if vector(&mut s,2)?.is_empty() { return Err(DECODE); }
                    extensions(s)?;
                }
                _ => return Err(UNEXPECTED),
            }
        }
        Err(UNEXPECTED)
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.eof || buf.is_empty() { return Ok(0); }
        if self.failed { return Err(invalid()); }
        if !self.done { return self.raw.read(buf); }
        if self.pos >= self.input.len() {
            if let Err(e) = self.application() {
                if self.eof { return Ok(0); }
                return Err(self.fail(e));
            }
        }
        let src = self.input.get(self.pos..).ok_or_else(invalid)?;
        let n = buf.len().min(src.len());
        buf.get_mut(..n).ok_or_else(invalid)?.copy_from_slice(src.get(..n).ok_or_else(invalid)?);
        self.pos = self.pos.saturating_add(n);
        Ok(n)
    }
}

impl Write for Stream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.failed { return Err(invalid()); }
        if !self.done { return self.raw.write(data); }
        for part in data.chunks(BLOCK) {
            if self.tx.as_ref().map_or(true,|k| k.seq >= LIMIT - 1) { self.key_update()?; }
            self.send(23,part).map_err(|e| self.fail(e))?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> { self.raw.flush() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_limits() {
        assert!(message_length(1,0,255,252) == Ok(65536));
        assert!(message_length(1,0,255,253) == Err(DECODE));
        assert!(message_length(11,1,0,0) == Ok(65540));
        assert!(message_length(11,255,255,255) == Err(DECODE));
        assert!(message_length(4,1,0,0) == Err(DECODE));
    }

    fn exercise(suite: u16) -> T<()> {
        let mut sender = Traffic::new(suite,hash(suite).extract(b"",b"test"))?;
        let mut receiver = Traffic::new(suite,hash(suite).extract(b"",b"test"))?;
        let hdr = [23,3,3,0,19];
        for i in 0..3 {
            let mut data = vec![42,23,0];
            let nonce = sender.nonce()?;
            let tag = sender.key.seal(&nonce,&hdr,&mut data).ok_or(INTERNAL)?;
            data.extend_from_slice(&tag);
            if i == 2 {
                if let Some(b) = data.last_mut() { *b ^= 1; }
                assert!(receiver.open(&hdr,&mut data) == Err(MAC));
            } else {
                assert!(receiver.open(&hdr,&mut data) == Ok(23));
                assert!(data == [42]);
                sender.update()?;
                receiver.update()?;
            }
        }
        sender.seq = LIMIT;
        assert!(sender.nonce() == Err(UNEXPECTED));
        Ok(())
    }

    #[test]
    fn update_and_authenticate() {
        for suite in SUITES { assert!(exercise(suite) == Ok(())); }
        assert!(size(23,16641,true) == Err(OVERFLOW));
        assert!(size(22,16385,false) == Err(OVERFLOW));
    }
}
