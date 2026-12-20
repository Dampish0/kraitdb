//! Offline interoperability probe. Each request and reply is length-prefixed.
//! Run with "bench" for throughput, or "leaks TARGET N" for timing samples
//! (see tests/crypto/leaks.py). Never link this into the server.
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

/// Deliberately leaky comparison: the harness must flag this control.
fn early_exit_equal(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    for (x, y) in a.iter().zip(b.iter()) {
        if x != y {
            return false;
        }
    }
    true
}

fn first(secret: Option<Secret>) -> u8 {
    secret.map_or(0, |k| k.bytes().first().copied().unwrap_or(0))
}

/// Time `op` once per input (or `batch` times on the same input) and
/// return records of one class byte followed by little-endian nanoseconds.
/// Inputs and classes are generated before any timing starts.
fn sample(classes: &[u8], secrets: &[u8], batch: u32, mut op: impl FnMut(u8, &[u8]) -> u8) -> Vec<u8> {
    let mut rec = Vec::with_capacity(classes.len().saturating_mul(5));
    for (c, s) in classes.iter().zip(secrets.chunks_exact(32)).take(2000) {
        black_box(op(*c, s));
    }
    for (c, s) in classes.iter().zip(secrets.chunks_exact(32)) {
        let start = Instant::now();
        for _ in 0..batch {
            black_box(op(*c, black_box(s)));
        }
        let ns = u32::try_from(start.elapsed().as_nanos()).unwrap_or(u32::MAX);
        rec.push(*c);
        rec.extend_from_slice(&ns.to_le_bytes());
    }
    rec
}

/// dudect-style fixed-vs-random timing samples for one target. Class 0
/// uses one fixed secret, class 1 a fresh random secret; public inputs are
/// identical across classes. For comparisons, class 0 differs in the first
/// byte and class 1 in the last byte, so the outcome is the same for both.
fn leaks(target: &str, n: usize) -> Option<()> {
    let mut classes = vec![0u8; n];
    random(&mut classes).ok()?;
    for c in classes.iter_mut() {
        *c &= 1;
    }
    let mut fixed = [0u8; 32];
    random(&mut fixed).ok()?;
    let mut secrets = vec![0u8; n.checked_mul(32)?];
    random(&mut secrets).ok()?;
    for (c, s) in classes.iter().zip(secrets.chunks_exact_mut(32)) {
        if *c == 0 {
            s.copy_from_slice(&fixed);
        }
    }
    let mut public = [0u8; 32];
    random(&mut public).ok()?;
    let msg = [0x42u8; 64];
    if target == "ecdsa-matched" {
        // Resample random-class keys until the DER signature has the same
        // shape (total and r lengths, so the same padding and stripping) as
        // the fixed key's. Any remaining difference cannot come from the
        // encoder's branches on the public signature.
        let shape = |k: &[u8]| ecdsa_sign(k, &msg).map(|v| (v.len(), v.get(3).copied()));
        let want = shape(&fixed)?;
        for (c, s) in classes.iter().zip(secrets.chunks_exact_mut(32)) {
            if *c == 1 {
                for _ in 0..1000 {
                    if shape(s) == Some(want) {
                        break;
                    }
                    random(s).ok()?;
                }
                if shape(s) != Some(want) {
                    return None;
                }
            }
        }
    }
    let x = x25519_public(&public)?;
    let p = p256_public(&public)?;
    let iv = [7u8; 12];
    // Buffers for the comparison targets: one byte flipped at either end.
    let a = public;
    let mut b0 = a;
    let mut b1 = a;
    *b0.first_mut()? ^= 1;
    *b1.last_mut()? ^= 1;
    let rec = match target {
        "x25519" => sample(&classes, &secrets, 1, |_, s| first(x25519(s, &x))),
        "ecdh" => sample(&classes, &secrets, 1, |_, s| first(p256_ecdh(s, &p))),
        "ed25519-sign" => sample(&classes, &secrets, 1, |_, s| {
            ed25519_sign(s, &msg).map_or(0, |v| v.first().copied().unwrap_or(0))
        }),
        "p256-public" => sample(&classes, &secrets, 1, |_, s| {
            p256_public(s).map_or(0, |v| v.get(1).copied().unwrap_or(0))
        }),
        "ecdsa-sign" | "ecdsa-matched" => sample(&classes, &secrets, 1, |_, s| {
            ecdsa_sign(s, &msg).map_or(0, |v| v.first().copied().unwrap_or(0))
        }),
        "aes-gcm" => sample(&classes, &secrets, 1, |_, s| {
            let mut buf = msg;
            s.get(..16).and_then(Aead::aes_gcm).and_then(|c| c.seal(&iv, b"", &mut buf)).map_or(0, |t| t[0])
        }),
        "chacha" => sample(&classes, &secrets, 1, |_, s| {
            let mut buf = msg;
            Aead::chacha20_poly1305(s).and_then(|c| c.seal(&iv, b"", &mut buf)).map_or(0, |t| t[0])
        }),
        "hmac" => sample(&classes, &secrets, 1, |_, s| hmac(s, &msg).first().copied().unwrap_or(0)),
        "tag-verify" => {
            let cipher = Aead::chacha20_poly1305(&public)?;
            let mut ct = msg;
            let tag = cipher.seal(&iv, b"", &mut ct)?;
            let mut t0 = tag;
            let mut t1 = tag;
            *t0.first_mut()? ^= 1;
            *t1.last_mut()? ^= 1;
            sample(&classes, &secrets, 8, |c, _| {
                let mut buf = ct;
                u8::from(cipher.open(&iv, b"", &mut buf, if c == 0 { &t0 } else { &t1 }))
            })
        }
        "equal" => sample(&classes, &secrets, 64, |c, _| u8::from(equal(&a, if c == 0 { &b0 } else { &b1 }))),
        "control" => sample(&classes, &secrets, 64, |c, _| {
            u8::from(early_exit_equal(&a, if c == 0 { &b0 } else { &b1 }))
        }),
        _ => return None,
    };
    let mut out = io::BufWriter::new(io::stdout());
    out.write_all(&rec).ok()?;
    out.flush().ok()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next();
    let ok = match mode.as_deref() {
        Some("leaks") => match (args.next(), args.next().and_then(|n| n.parse().ok())) {
            (Some(target), Some(n)) => leaks(&target, n),
            _ => None,
        },
        Some("bench") => bench(),
        Some("chacha") => run(true),
        _ => run(false),
    };
    if ok.is_none() {
        eprintln!("invalid probe input or operation failed");
        std::process::exit(1);
    }
}
