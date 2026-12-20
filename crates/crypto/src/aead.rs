//! Detached 128-bit tags, TLS's 96-bit nonce. Never release unauthenticated plaintext.
use super::{equal, wipe};
use super::aes::Aes;
use super::chacha::ChaCha;

pub struct Aead(Engine);

enum Engine {
    Gcm(Aes),
    ChaCha(ChaCha),
}

impl Aead {
    pub fn aes_gcm(key: &[u8]) -> Option<Aead> {
        Some(Aead(Engine::Gcm(Aes::new(key)?)))
    }

    pub fn chacha20_poly1305(key: &[u8]) -> Option<Aead> {
        Some(Aead(Engine::ChaCha(ChaCha::new(key)?)))
    }

    fn fits(&self, aad: &[u8], data: &[u8]) -> bool {
        match &self.0 {
            Engine::Gcm(_) => aad.len() <= (u64::MAX >> 3) as usize && data.len() <= (1usize << 36) - 32,
            Engine::ChaCha(_) => data.len() <= (u32::MAX as usize) * 64,
        }
    }

    fn tag(&self, nonce: &[u8; 12], aad: &[u8], data: &[u8]) -> [u8; 16] {
        match &self.0 {
            Engine::Gcm(aes) => aes.tag(nonce, aad, data),
            Engine::ChaCha(chacha) => chacha.tag(nonce, aad, data),
        }
    }

    fn xor(&self, nonce: &[u8; 12], data: &mut [u8]) {
        match &self.0 {
            Engine::Gcm(aes) => aes.xor(nonce, data),
            Engine::ChaCha(chacha) => chacha.xor(nonce, data),
        }
    }

    /// The caller must never reuse a nonce under the same key.
    pub fn seal(&self, nonce: &[u8; 12], aad: &[u8], data: &mut [u8]) -> Option<[u8; 16]> {
        if !self.fits(aad, data) {
            return None;
        }
        self.xor(nonce, data);
        Some(self.tag(nonce, aad, data))
    }

    pub fn open(&self, nonce: &[u8; 12], aad: &[u8], data: &mut [u8], tag: &[u8]) -> bool {
        if !self.fits(aad, data) || tag.len() != 16 {
            return false;
        }
        let mut expected = self.tag(nonce, aad, data);
        let valid = equal(&expected, tag);
        wipe(&mut expected);
        if valid {
            self.xor(nonce, data);
        }
        valid
    }
}

pub(super) fn block(bytes: &[u8]) -> [u8; 16] {
    let mut buf = [0; 16];
    for (dst, src) in buf.iter_mut().zip(bytes) {
        *dst = *src;
    }
    buf
}
