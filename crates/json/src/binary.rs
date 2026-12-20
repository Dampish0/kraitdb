//! Disk, wire and index encodings are distinct. See docs/json.md.
use super::*;

fn corrupt() -> SqlError { err("22P03", "invalid binary jsonb data") }

fn length(out: &mut Vec<u8>, n: usize) -> Res<()> {
    let n = u32::try_from(n).map_err(|_| err("54000", "jsonb value too large"))?;
    out.extend_from_slice(&n.to_be_bytes());
    Ok(())
}

fn blob(out: &mut Vec<u8>, bytes: &[u8]) -> Res<()> {
    length(out, bytes.len())?;
    out.extend_from_slice(bytes);
    Ok(())
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(corrupt)?;
        let part = self.bytes.get(self.pos..end).ok_or_else(corrupt)?;
        self.pos = end;
        Ok(part)
    }

    fn byte(&mut self) -> Res<u8> {
        self.take(1)?.first().copied().ok_or_else(corrupt)
    }

    fn count(&mut self) -> Res<usize> {
        let mut n = 0usize;
        for b in self.take(4)? { n = n * 256 + *b as usize; }
        Ok(n)
    }

    fn string(&mut self) -> Res<String> {
        let len = self.count()?;
        let bytes = self.take(len)?;
        if bytes.contains(&0) { return Err(corrupt()); }
        String::from_utf8(bytes.to_vec()).map_err(|_| corrupt())
    }

    fn value(&mut self, level: usize) -> Res<Jsonb> {
        depth(level)?;
        let v = match self.byte()? {
            1 => Null,
            2 => Str(self.string()?),
            3 => {
                let len = self.count()?;
                if len > 73736 { return Err(corrupt()); }
                let bytes = self.take(len)?;
                let n = Numeric::recv(bytes).map_err(|_| corrupt())?;
                if !n.is_finite() || n.send().as_slice() != bytes { return Err(corrupt()); }
                Num(n)
            }
            4 => Bool(false),
            5 => Bool(true),
            6 => {
                let mut a = Vec::new();
                for _ in 0..self.count()? { a.push(self.value(level + 1)?); }
                Arr(a)
            }
            7 => {
                let mut o: Vec<(String, Jsonb)> = Vec::new();
                for _ in 0..self.count()? {
                    let k = self.string()?;
                    if let Some((prev, _)) = o.last() {
                        if key_cmp(prev, &k) != Ordering::Less { return Err(corrupt()); }
                    }
                    o.push((k, self.value(level + 1)?));
                }
                Obj(o)
            }
            _ => return Err(corrupt()),
        };
        Ok(node(v))
    }
}

impl Jsonb {
    /// PostgreSQL jsonb_send payload without its length word.
    pub fn send(&self) -> Vec<u8> {
        let mut out = vec![1];
        out.extend_from_slice(self.to_string().as_bytes());
        out
    }

    /// PostgreSQL jsonb_recv.
    pub fn recv(bytes: &[u8]) -> Res<Self> {
        let version = bytes.first().ok_or_else(|| err("08P01", "insufficient data left in message"))?;
        if *version != 1 {
            return Err(SqlError::new("XX000", format!("unsupported jsonb version number {}", version)));
        }
        let s = String::from_utf8(bytes.get(1..).ok_or_else(corrupt)?.to_vec())
            .map_err(|_| err("22021", "invalid byte sequence for encoding \"UTF8\""))?;
        Self::parse(&s)
    }

    /// Versioned storage payload, independent of host layout.
    pub fn encode(&self) -> Res<Vec<u8>> {
        let mut out = vec![1];
        self.store(&mut out)?;
        Ok(out)
    }

    /// Validate one complete storage payload, including canonical fields and numbers.
    pub fn decode(bytes: &[u8]) -> Res<Self> {
        let mut c = Cursor { bytes, pos: 0 };
        if c.byte()? != 1 { return Err(corrupt()); }
        let v = c.value(0)?;
        if c.pos != bytes.len() { return Err(corrupt()); }
        Ok(v)
    }

    fn store(&self, out: &mut Vec<u8>) -> Res<()> {
        out.push(self.tag(false));
        match &self.v {
            Str(s) => blob(out, s.as_bytes())?,
            Num(n) => blob(out, &n.send())?,
            Arr(a) => {
                length(out, a.len())?;
                for v in a { v.store(out)?; }
            }
            Obj(o) => {
                length(out, o.len())?;
                for (k, v) in o { blob(out, k.as_bytes())?; v.store(out)?; }
            }
            _ => {}
        }
        Ok(())
    }

    // PG wraps root scalars in a synthetic one-element array. An empty
    // array therefore sorts before all scalars only at the root.
    fn tag(&self, root: bool) -> u8 {
        match &self.v {
            Null => 1,
            Str(_) => 2,
            Num(_) => 3,
            Bool(false) => 4,
            Bool(true) => 5,
            Arr(a) if root && a.is_empty() => 0,
            Arr(_) => 6,
            Obj(_) => 7,
        }
    }

    /// Prefix-free ascending btree key for C collation. Scale is insignificant.
    pub fn key(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.index(&mut out, true);
        out
    }

    fn index(&self, out: &mut Vec<u8>, root: bool) {
        out.push(self.tag(root));
        match &self.v {
            Str(s) => { out.extend_from_slice(s.as_bytes()); out.push(0); }
            Num(n) => out.extend_from_slice(&n.key()),
            Arr(a) => {
                out.extend_from_slice(&(a.len() as u64).to_be_bytes());
                for v in a { v.index(out, false); }
            }
            Obj(o) => {
                out.extend_from_slice(&(o.len() as u64).to_be_bytes());
                for (k, v) in o {
                    out.extend_from_slice(k.as_bytes());
                    out.push(0);
                    v.index(out, false);
                }
            }
            _ => {}
        }
    }

    fn compare(&self, rhs: &Self, root: bool) -> Ordering {
        let order = self.tag(root).cmp(&rhs.tag(root));
        if order != Ordering::Equal { return order; }
        match (&self.v, &rhs.v) {
            (Str(a), Str(b)) => a.cmp(b),
            (Num(a), Num(b)) => a.cmp(b),
            (Arr(a), Arr(b)) => {
                if a.len() != b.len() { return a.len().cmp(&b.len()); }
                for (x, y) in a.iter().zip(b.iter()) {
                    let c = x.compare(y, false);
                    if c != Ordering::Equal { return c; }
                }
                Ordering::Equal
            }
            (Obj(a), Obj(b)) => {
                if a.len() != b.len() { return a.len().cmp(&b.len()); }
                for ((k, x), (l, y)) in a.iter().zip(b.iter()) {
                    let c = k.cmp(l).then_with(|| x.compare(y, false));
                    if c != Ordering::Equal { return c; }
                }
                Ordering::Equal
            }
            _ => Ordering::Equal,
        }
    }
}

impl Ord for Jsonb {
    fn cmp(&self, rhs: &Self) -> Ordering { self.compare(rhs, true) }
}
impl PartialOrd for Jsonb {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> { Some(self.cmp(rhs)) }
}
impl PartialEq for Jsonb {
    fn eq(&self, rhs: &Self) -> bool { self.cmp(rhs) == Ordering::Equal }
}
impl Eq for Jsonb {}
impl Hash for Jsonb {
    fn hash<H: Hasher>(&self, state: &mut H) { self.key().hash(state); }
}
