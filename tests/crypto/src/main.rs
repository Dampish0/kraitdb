//! Offline interoperability probe. Each request and reply is length-prefixed.
//! Run with "bench" for throughput instead. Never link this into the server.
use crypto::*;
use std::io::{self, Read, Write};
use std::time::Instant;
use std::hint::black_box;

fn frame(input: &mut impl Read) -> Option<Vec<u8>> {
    let mut size = [0; 4];
    input.read_exact(&mut size).ok()?;
    let len = u32::from_be_bytes(size) as usize;
    if len > 1048576 {
        return None;
    }
    let mut value = vec![0; len];
    input.read_exact(&mut value).ok()?;
    Some(value)
}

fn send(out: &mut impl Write, value: &[u8]) -> Option<()> {
    out.write_all(&(value.len() as u32).to_be_bytes()).ok()?;
    out.write_all(value).ok()
}

fn record(cipher: Aead, iv: &[u8; 12], aad: &[u8], msg: &[u8], mut ct: Vec<u8>, out: &mut impl Write) -> Option<()> {
    let mut buf = msg.to_vec();
    let tag = cipher.seal(iv, aad, &mut buf)?;
    buf.extend_from_slice(&tag);
    send(out, &buf)?;
    let len = ct.len().checked_sub(16)?;
    let tag = ct.split_off(len);
    if !cipher.open(iv, aad, &mut ct, &tag) {
        return None;
    }
    send(out, &ct)
}

fn run(chacha_only: bool) -> Option<()> {
    let mut input = io::BufReader::new(io::stdin());
    let mut out = io::BufWriter::new(io::stdout());
    while let Some(key) = frame(&mut input) {
        let msg = frame(&mut input)?;
        let aad = frame(&mut input)?;
        let mut iv = [0; 12];
        input.read_exact(&mut iv).ok()?;
        if chacha_only {
            record(Aead::chacha20_poly1305(&key)?, &iv, &aad, &msg, frame(&mut input)?, &mut out)?;
            out.flush().ok()?;
            continue;
        }
        for h in [Hash::Sha256, Hash::Sha384, Hash::Sha512] {
            send(&mut out, &h.digest(&msg))?;
            send(&mut out, &h.hmac(&key, &msg))?;
            let prk = h.extract(&aad, &key);
            send(&mut out, prk.bytes())?;
            send(&mut out, h.expand(prk.bytes(), &msg, 80)?.bytes())?;
            send(&mut out, h.expand_label(prk.bytes(), b"key", b"", 32)?.bytes())?;
            send(&mut out, h.derive_secret(prk.bytes(), b"derived", &h.digest(&msg))?.bytes())?;
        }
        send(&mut out, &pbkdf2(&key, &aad, 3))?;
        send(&mut out, md5(&msg).as_bytes())?;
        for cipher in [Aead::aes_gcm(key.get(..16)?)?, Aead::aes_gcm(&key)?, Aead::chacha20_poly1305(&key)?] {
            record(cipher, &iv, &aad, &msg, frame(&mut input)?, &mut out)?;
        }
        let x = frame(&mut input)?;
        let p = frame(&mut input)?;
        send(&mut out, &x25519_public(&key)?)?;
        send(&mut out, x25519(&key, &x)?.bytes())?;
        send(&mut out, &p256_public(&key)?)?;
        send(&mut out, p256_ecdh(&key, &p)?.bytes())?;
        let ed = ed25519_public(&key)?;
        if !ed25519_verify(&ed, &msg, &frame(&mut input)?) || !ecdsa_verify(&p256_public(&key)?, &msg, &frame(&mut input)?) {
            return None;
        }
        send(&mut out, &ed)?;
        send(&mut out, &ed25519_sign(&key, &msg)?)?;
        send(&mut out, &ecdsa_sign(&key, &msg)?)?;
        for _ in 0..3 {
            let der = frame(&mut input)?;
            let pem = frame(&mut input)?;
            send(&mut out, &PrivateKey::from_der(&der)?.public()?)?;
            send(&mut out, &PrivateKey::from_pem(std::str::from_utf8(&pem).ok()?)?.public()?)?;
        }
        out.flush().ok()?;
    }
    Some(())
}

fn measure<T>(name: &str, len: usize, mut operation: impl FnMut() -> T) {
    let start = Instant::now();
    let mut count = 0u64;
    loop {
        black_box(operation());
        count += 1;
        if start.elapsed().as_micros() >= 250000 { break; }
    }
    println!("{} {} {} {}", name, len, count, start.elapsed().as_micros());
}

fn bench() -> Option<()> {
    let mut key = [0; 32];
    random(&mut key).ok()?;
    let x = x25519_public(&key)?;
    let p = p256_public(&key)?;
    let ed = ed25519_public(&key)?;
    measure("X25519", 0, || x25519(&key, &x));
    measure("ECDH", 0, || p256_ecdh(&key, &p));
    measure("equal", 16, || equal(&[1; 16], black_box(&[1; 16])));
    for n in [16usize, 1024, 16384] {
        let mut buf = vec![0; n];
        random(&mut buf).ok()?;
        let edsig = ed25519_sign(&key, &buf)?;
        let ecsig = ecdsa_sign(&key, &buf)?;
        measure("EdSign", n, || ed25519_sign(&key, &buf));
        measure("EdVerify", n, || ed25519_verify(&ed, &buf, &edsig));
        measure("ECSign", n, || ecdsa_sign(&key, &buf));
        measure("ECVerify", n, || ecdsa_verify(&p, &buf, &ecsig));
        measure("MD5", n, || md5(&buf));
        measure("PBKDF2-4096", n, || pbkdf2(&key, &buf, 4096));
        for (hash, name, mac, kdf) in [
            (Hash::Sha256, "SHA256", "HMAC256", "HKDF256"),
            (Hash::Sha384, "SHA384", "HMAC384", "HKDF384"),
            (Hash::Sha512, "SHA512", "HMAC512", "HKDF512"),
        ] {
            measure(name, n, || hash.digest(&buf));
            measure(mac, n, || hash.hmac(&key, &buf));
            measure(kdf, n, || hash.expand(hash.extract(&key, &buf).bytes(), b"", hash.size()));
        }
        for (name, cipher) in [
            ("AES128", Aead::aes_gcm(key.get(..16)?)?),
            ("AES256", Aead::aes_gcm(&key)?),
            ("ChaCha", Aead::chacha20_poly1305(&key)?),
        ] {
            let mut counter = 0u64;
            measure(name, n, || {
                counter = counter.wrapping_add(1);
                let mut iv = [0; 12];
                iv.get_mut(4..)?.copy_from_slice(&counter.to_be_bytes());
                cipher.seal(&iv, b"", &mut buf)
            });
        }
        measure("random", n, || random(&mut buf));
    }
    Some(())
}

fn main() {
    let ok = match std::env::args().nth(1).as_deref() {
        Some("bench") => bench(),
        Some("chacha") => run(true),
        _ => run(false),
    };
    if ok.is_none() {
        eprintln!("invalid probe input or operation failed");
        std::process::exit(1);
    }
}
