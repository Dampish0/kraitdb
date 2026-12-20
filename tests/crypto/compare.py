"""Offline test driver using Ubuntu's OpenSSL-backed python3-cryptography."""
import hashlib
import hmac
import os
import random
import ssl
import subprocess
import sys
from cryptography.hazmat.backends.openssl.backend import backend
from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import ec, ed25519, x25519
from cryptography.hazmat.primitives.ciphers.aead import AESGCM, ChaCha20Poly1305
from cryptography.hazmat.primitives.kdf.hkdf import HKDFExpand
from cryptography.hazmat.primitives.serialization import (
    Encoding, PublicFormat, PrivateFormat, NoEncryption,
)

PROBE = "bazel-bin/tests/crypto/probe.verdict"
SIZES = [0, 1, 15, 16, 17, 63, 64, 65, 127, 128, 129, 1024, 16384]
N = 0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551


def field(buf):
    return len(buf).to_bytes(4, "big") + buf


def get(pipe):
    size = pipe.read(4)
    if len(size) != 4:
        raise EOFError("probe closed before reply")
    n = int.from_bytes(size, "big")
    if n > 1048576:
        raise ValueError("invalid reply length")
    reply = pipe.read(n)
    if len(reply) != n:
        raise EOFError("short reply")
    return reply


def public(k):
    if isinstance(k, ec.EllipticCurvePrivateKey):
        return k.public_key().public_bytes(Encoding.X962, PublicFormat.UncompressedPoint)
    return k.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)


def check(pipe, index, chacha_only):
    key = os.urandom(32)
    while not 0 < int.from_bytes(key, "big") < N:
        key = os.urandom(32)
    iv = os.urandom(12)
    lengths = SIZES + [random.randrange(8193)]
    msg = os.urandom(lengths[index % len(lengths)])
    aad = os.urandom(lengths[(index // len(lengths)) % len(lengths)])
    request = field(key) + field(msg) + field(aad) + iv
    if chacha_only:
        cipher = ChaCha20Poly1305(key)
        pipe.stdin.write(request + field(cipher.encrypt(iv, msg, aad)))
        pipe.stdin.flush()
        assert cipher.decrypt(iv, get(pipe.stdout), aad) == msg
        assert get(pipe.stdout) == msg
        return
    ciphers = AESGCM(key[:16]), AESGCM(key), ChaCha20Poly1305(key)
    sealed = [c.encrypt(iv, msg, aad) for c in ciphers]
    request += b"".join(map(field, sealed))
    x = x25519.X25519PrivateKey.from_private_bytes(key)
    peer_x = x25519.X25519PrivateKey.generate()
    p = ec.derive_private_key(int.from_bytes(key, "big"), ec.SECP256R1())
    peer_p = ec.generate_private_key(ec.SECP256R1())
    ed = ed25519.Ed25519PrivateKey.from_private_bytes(key)
    sign = ec.ECDSA(hashes.SHA256())
    request += field(public(peer_x)) + field(public(peer_p))
    request += field(ed.sign(msg)) + field(p.sign(msg, sign))
    keys = [(ed, PrivateFormat.PKCS8), (p, PrivateFormat.PKCS8),
            (p, PrivateFormat.TraditionalOpenSSL)]
    for k, fmt in keys:
        for enc in [Encoding.DER, Encoding.PEM]:
            request += field(k.private_bytes(enc, fmt, NoEncryption()))
    pipe.stdin.write(request)
    pipe.stdin.flush()

    def reply():
        return get(pipe.stdout)

    for h in [hashes.SHA256(), hashes.SHA384(), hashes.SHA512()]:
        digest = hashlib.new(h.name, msg).digest()
        assert reply() == digest
        assert reply() == hmac.digest(key, msg, h.name)
        prk = hmac.digest(aad, key, h.name)
        assert reply() == prk
        assert reply() == HKDFExpand(h, 80, msg).derive(prk)
        for label, context, size in [(b"tls13 key", b"", 32), (b"tls13 derived", digest, len(digest))]:
            info = size.to_bytes(2, "big") + bytes([len(label)]) + label + bytes([len(context)]) + context
            assert reply() == HKDFExpand(h, size, info).derive(prk)
    assert reply() == hashlib.pbkdf2_hmac("sha256", key, aad, 3)
    assert reply() == hashlib.md5(msg).hexdigest().encode()
    for c, expected in zip(ciphers, sealed):
        ct = reply()
        assert ct == expected and c.decrypt(iv, ct, aad) == msg
        assert reply() == msg
    assert reply() == public(x)
    assert reply() == peer_x.exchange(x.public_key())
    assert reply() == public(p)
    assert reply() == peer_p.exchange(ec.ECDH(), p.public_key())
    assert reply() == public(ed)
    sig = reply()
    assert sig == ed.sign(msg)
    ed.public_key().verify(sig, msg)
    p.public_key().verify(reply(), msg, sign)
    for k, _ in keys:
        for _ in range(2):
            assert reply() == public(k)


def main(count):
    if not __debug__ or count < 1:
        raise ValueError("run without -O and with a positive count")
    print(ssl.OPENSSL_VERSION, backend.openssl_version_text(), flush=True)
    chacha_only = "chacha" in sys.argv
    command = [PROBE, "chacha"] if chacha_only else [PROBE]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as pipe:
        try:
            for i in range(count):
                check(pipe, i, chacha_only)
                if (i + 1) % 100 == 0:
                    print(i + 1, "complete", flush=True)
            pipe.stdin.close()
            assert pipe.wait() == 0
        except BaseException:
            pipe.kill()
            raise
    if chacha_only:
        print(count, "ChaCha20-Poly1305 in both directions")
    else:
        print(count, "per algorithm and direction,", count * 6, "key imports")


if __name__ == "__main__":
    main(int(sys.argv[1]) if len(sys.argv) > 1 else 2000)
