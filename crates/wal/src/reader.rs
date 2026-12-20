//! Sequential scan with bounded memory. Only malformed frames mean end of log.
//! Propagate real I/O errors so they can never authorize truncation.
use crate::{advance, corrupt, io_error, no_memory, segment, Lsn, Record, MAX_RECORD};
use crate::record::HEADER;
use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};
use types::SqlError;

/// Scan starting at a record boundary. position() stays at the last good end.
pub struct Reader {
    dir: String,
    size: u64,
    end: Lsn,
    input: Option<BufReader<File>>,
    done: bool,
}

impl Reader {
    pub fn open(dir: &str, from: Lsn) -> Result<Reader, SqlError> {
        Reader::with_segment_size(dir, from, segment::DEFAULT_SEGMENT_SIZE)
    }

    pub fn with_segment_size(dir: &str, from: Lsn, size: u64) -> Result<Reader, SqlError> {
        segment::check_size(size)?;
        Ok(Reader { dir: dir.to_string(), size, end: from, input: None, done: false })
    }

    pub fn position(&self) -> Lsn {
        self.end
    }

    /// A short segment ends the stream even if a later file exists.
    fn fill(&mut self, mut pos: Lsn, mut dest: &mut [u8]) -> Result<bool, SqlError> {
        while !dest.is_empty() {
            let offset = pos % self.size;
            let room = self.size.checked_sub(offset).ok_or_else(|| corrupt("invalid WAL size"))?;
            if self.input.is_none() {
                let base = pos.checked_sub(offset).ok_or_else(|| corrupt("invalid WAL offset"))?;
                let mut file = match File::open(segment::path(&self.dir, base)) {
                    Ok(file) => file,
                    Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
                    Err(e) => return Err(io_error(e)),
                };
                if file.metadata().map_err(io_error)?.len() > self.size {
                    return Err(corrupt("oversize WAL segment"));
                }
                file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
                self.input = Some(BufReader::new(file));
            }
            let n = dest.len().min(room as usize);
            let input = self.input.as_mut().ok_or_else(|| corrupt("missing WAL segment"))?;
            let part = dest.get_mut(..n).ok_or_else(|| corrupt("short WAL buffer"))?;
            if let Err(e) = input.read_exact(part) {
                if e.kind() == ErrorKind::UnexpectedEof {
                    return Ok(false);
                }
                return Err(io_error(e));
            }
            if n == room as usize {
                self.input = None;
            }
            pos = advance(pos, n)?;
            dest = dest.get_mut(n..).ok_or_else(|| corrupt("short WAL buffer"))?;
        }
        Ok(true)
    }

    /// Returns (exclusive end, record). Once stopped, never look past an invalid frame.
    pub fn next_record(&mut self) -> Result<Option<(Lsn, Record)>, SqlError> {
        if self.done {
            return Ok(None);
        }
        self.done = true;
        let mut prefix = [0; 4];
        if !self.fill(self.end, &mut prefix)? {
            return Ok(None);
        }
        let len = u32::from_le_bytes(prefix) as usize;
        if len < HEADER || len > MAX_RECORD {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        bytes.try_reserve(len).map_err(|_| no_memory())?;
        bytes.extend_from_slice(&prefix);
        bytes.resize(len, 0);
        let rest = bytes.get_mut(4..).ok_or_else(|| corrupt("short WAL buffer"))?;
        if !self.fill(advance(self.end, 4)?, rest)? {
            return Ok(None);
        }
        let rec = match Record::decode(&bytes) {
            Ok(rec) => rec,
            Err(e) if e.code == "XX001" => return Ok(None),
            Err(e) => return Err(e),
        };
        self.end = advance(self.end, len)?;
        self.done = false;
        Ok(Some((self.end, rec)))
    }
}
