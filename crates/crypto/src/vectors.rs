use super::*;

#[test]
fn rfc6979_p256_sha256() {
    let d = bytes("c9afa9d845ba75166b5c215767b1d6934e50c3db36e89b127b8a622b120f6721");
    let q = bytes("04 60fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6
                      7903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299");
    let sig = bytes("3046022100 efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716
                           022100 f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8");
    assert!(p256_public(&d) == Some(q.clone()));
    assert!(ecdsa_verify(&q, b"sample", &sig));
    assert!(!ecdsa_verify(&q, b"test", &sig));
    assert!(ecdsa_sign(&d, b"sample") == Some(sig));
    let one = field::ONE.write(false);
    assert!(p256_ecdh(&one, &q).map(|s| s.bytes().to_vec()) == q.get(1..33).map(|v| v.to_vec()));
    assert!(p256_ecdh(&d, &[0]).is_none());
    assert!(p256_ecdh(&d, &[4; 65]).is_none());
    assert!(p256_ecdh(&[0; 32], &q).is_none());
    let n = bytes("ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551");
    let mut order = [0; 32];
    order.copy_from_slice(&n);
    for bad in [[0; 32], order, [255; 32]] {
        assert!(!ecdsa_verify(&q, b"", &der::signature(&bad, &one)));
        assert!(!ecdsa_verify(&q, b"", &der::signature(&one, &bad)));
    }
}

#[test]
fn rfc7748() {
    let alice = bytes("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
    let bob = bytes("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
    assert!(x25519_public(&alice).map(|p| hex(&p)) == Some("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a".to_string()));
    assert!(x25519(&alice, &bob).map(|s| hex(s.bytes())) == Some("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742".to_string()));
    assert!(x25519(&alice, &[0; 32]).is_none());
    assert!(x25519(&alice, &field::ONE.write(true)).is_none());
}

#[test]
fn rfc8032() {
    let seed = bytes("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
    let public = bytes("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
    let sig = bytes("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155
                     5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b");
    assert!(ed25519_public(&seed).map(|p| p.to_vec()) == Some(public.clone()));
    assert!(ed25519_verify(&public, b"", &sig));
    assert!(!ed25519_verify(&public, b"x", &sig));
    assert!(!ed25519_verify(&[255; 32], b"", &sig));
    assert!(!ed25519_verify(&field::ONE.write(true), b"", &sig));
    let mut bad = sig.clone();
    if let Some(s) = bad.get_mut(32..) { s.fill(255); }
    assert!(!ed25519_verify(&public, b"", &bad));
    let mut bad = sig.clone();
    if let Some(r) = bad.get_mut(..32) { r.fill(255); }
    assert!(!ed25519_verify(&public, b"", &bad));
    assert!(ed25519_sign(&seed, b"") == Some(sig));
}

fn bytes(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut high = None;
    for ch in s.chars().filter(|ch| !ch.is_whitespace()) {
        let n = ch.to_digit(16).unwrap_or(16) as u8;
        assert!(n < 16);
        if let Some(h) = high {
            out.push(h | n);
            high = None;
        } else {
            high = Some(n << 4);
        }
    }
    assert!(high.is_none());
    out
}

#[test]
fn sha2_and_rfc4231() {
    for (hash, abc, mac) in [
        (Hash::Sha384,
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7",
            "afd03944d84895626b0825f4ab46907f15f9dadbe4101ec682aa034c7cebc59cfaea9ea9076ede7f4af152e8b2fa9cb6"),
        (Hash::Sha512,
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
            "87aa7cdea5ef619d4ff0b4241a1d6cb02379f4e2ce4ec2787ad0b30545e17cdedaa833b7d6b8a702038b274eaea3f4e4be9d914eeb61f1702e696c203a126854"),
    ] {
        assert!(hash.digest(b"abc") == bytes(abc));
        assert!(hash.hmac(&[0x0b; 20], b"Hi There") == bytes(mac));
    }
    for hash in [Hash::Sha256, Hash::Sha384, Hash::Sha512] {
        let mut h = hash.start();
        for n in 0..260 {
            assert!(h.clone().finish() == hash.digest(&vec![1; n]));
            h.update(&[1]);
        }
    }
}

#[test]
fn rfc5869_and_rfc8448() {
    let h = Hash::Sha256;
    let prk = h.extract(&bytes("000102030405060708090a0b0c"), &[11; 22]);
    assert!(hex(prk.bytes()) == "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5");
    let okm = h.expand(prk.bytes(), &bytes("f0f1f2f3f4f5f6f7f8f9"), 42);
    assert!(okm.map(|s| hex(s.bytes())) == Some("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865".to_string()));
    assert!(h.expand(prk.bytes(), b"", 8161).is_none());
    let early = h.extract(&[0; 32], &[0; 32]);
    assert!(hex(early.bytes()) == "33ad0a1c607ec03b09e6cd9893680ce210adf300aa1f2660e1b22e10f170f92a");
    let derived = h.derive_secret(early.bytes(), b"derived", &sha256(b""));
    assert!(derived.map(|s| hex(s.bytes())) == Some("6f2615a108c702c5678f54fc9dbab69716c076189c48250cebeac3576c3611ba".to_string()));
    let secret = bytes("b67b7d690cc16c4e75e54213cb2d37b4e9c912bcded9105d42befd59d391ad38");
    assert!(h.expand_label(&secret, b"key", b"", 16).map(|s| hex(s.bytes())) == Some("3fce516009c21727d0f2e4e86ee403bc".to_string()));
}

fn check(cipher: Option<Aead>, nonce: [u8; 12], aad: &[u8], plain: &[u8], ct: &str, tag: &str) {
    assert!(cipher.is_some());
    if let Some(c) = cipher {
        let mut buf = plain.to_vec();
        let actual = c.seal(&nonce, aad, &mut buf);
        assert!(buf == bytes(ct));
        assert!(actual.map(|t| hex(&t)) == Some(tag.to_string()));
        let mut bad = bytes(tag);
        for i in 0..128 {
            if let Some(b) = bad.get_mut(i / 8) { *b ^= 1 << (i % 8); }
            assert!(!c.open(&nonce, aad, &mut buf, &bad));
            assert!(buf == bytes(ct));
            bad = bytes(tag);
        }
        let mut short = buf.clone();
        short.pop();
        assert!(!c.open(&nonce, aad, &mut short, &bad));
        assert!(c.open(&nonce, aad, &mut buf, &bad));
        assert!(buf == plain);
    }
}

#[test]
fn nist_gcm() {
    check(Aead::aes_gcm(&[0; 16]), [0; 12], b"", &[0; 16],
        "0388dace60b6a392f328c2b971b2fe78", "ab6e47d42cec13bdf53a67b21257bddf");
    check(Aead::aes_gcm(&[0; 32]), [0; 12], b"", &[0; 16],
        "cea7403d4d606b6e074ec5d3baf39d18", "d0d1c8a799996bf0265b98b5d48ab919");
}

#[test]
fn rfc8439() {
    check(Aead::chacha20_poly1305(&bytes("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f")),
        [7,0,0,0,64,65,66,67,68,69,70,71], &bytes("50515253c0c1c2c3c4c5c6c7"),
        b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.",
        "d31a8d34648e60db7b86afbc53ef7ec2 a4aded51296e08fea9e2b5a736ee62d6
         3dbea45e8ca9671282fafb69da92728b 1a71de0a9e060b2905d6a5b67ecd3b36
         92ddbd7f2d778b8c9803aee328091b58 fab324e4fad675945585808b4831d7bc
         3ff4def08e4b7a9de576d26586cec64b 6116", "1ae10b594f09e26a7e902ecbd0600691");
}
