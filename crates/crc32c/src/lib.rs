//! CRC32C (Castagnoli), the checksum on rattleDB's pages and WAL records.
//!
//! Table-driven, one byte at a time. `crc32c(b"123456789") == 0xe3069283`.
//!
//! The code is in `castagnoli.rt`, whose contracts say that its results are those of the bit-at-a-time definition in
//! `specs/Lib.antt`; the build proves it (docs/proofs.md).

mod castagnoli;
pub use castagnoli::{crc32c, extend};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        assert!(crc32c(b"") == 0);
        assert!(crc32c(b"123456789") == 0xe3069283);
        assert!(crc32c(&[0u8; 32]) == 0x8a9136aa);
        assert!(crc32c(&[0xffu8; 32]) == 0x62a8ab43);
    }

    #[test]
    fn pieces_match_whole() {
        let data = b"The quick brown fox jumps over the lazy dog";
        let whole = crc32c(data);
        for split in 0..data.len() {
            let (a, b) = data.split_at(split);
            assert!(extend(extend(0, a), b) == whole);
        }
    }
}
