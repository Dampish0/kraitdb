"""Compare single-process rates with local openssl speed. Run from the WSL build root."""
import hashlib
import hmac
import os
import subprocess
import time

SIZES = (16, 1024, 16384)


def speed(*args):
    cmd = ["openssl", "speed", "-elapsed", "-seconds", "1", "-mr", *args]
    result = subprocess.run(cmd, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    return [line.split(":") for line in result.stdout.splitlines() if line.startswith("+")]


def bulk(*args):
    rates = []
    for n in SIZES:
        rows = speed(*args, "-bytes", str(n))
        value = next(row[-1] for row in rows if row[0] == "+F")
        rates.append(float(value) / n)
    return rates


def python_rate(fn):
    start = time.monotonic()
    count = 0
    while time.monotonic() - start < 0.25:
        fn()
        count += 1
    return count / (time.monotonic() - start)


def references():
    rates = {}
    for algo in ["SHA256", "SHA384", "SHA512", "MD5"]:
        rates[algo] = bulk("-evp", algo.lower())
    for name, algo in [("AES128", "aes-128-gcm"), ("AES256", "aes-256-gcm"),
                       ("ChaCha", "chacha20-poly1305")]:
        rates[name] = bulk("-evp", algo, "-aead")
    for size in ["256", "384", "512"]:
        h = "sha" + size
        rates["HMAC" + size] = bulk("-hmac", h)
        rates["HKDF" + size] = []
        for n in SIZES:
            msg = os.urandom(n)
            key = os.urandom(32)
            rates["HKDF" + size].append(python_rate(
                lambda: hmac.digest(hmac.digest(key, msg, h), b"\x01", h)))
    rates["PBKDF2-4096"] = []
    for n in SIZES:
        salt = os.urandom(n)
        rates["PBKDF2-4096"].append(python_rate(
            lambda: hashlib.pbkdf2_hmac("sha256", key, salt, 4096)))
    for command, name in [("ecdhp256", "ECDH"), ("ecdhx25519", "X25519"),
                          ("ecdsap256", "EC"), ("ed25519", "Ed")]:
        row = next(r for r in speed(command) if r[0].startswith("+F"))
        if name in ("ECDH", "X25519"):
            rates[name] = [float(row[3])]
        else:
            rates[name + "Sign"] = [float(row[-2])] * 3
            rates[name + "Verify"] = [float(row[-1])] * 3
    return rates


if __name__ == "__main__":
    result = subprocess.check_output(["bazel-bin/tests/crypto/probe.verdict", "bench"], text=True)
    print(result, flush=True)
    refs = references()
    print("operation bytes rattleDB/s reference/s reference/rattleDB")
    for line in result.splitlines():
        name, size, count, us = line.split()
        rate = 1000000 * int(count) / int(us)
        if name in refs:
            ref = refs[name][SIZES.index(int(size)) if int(size) else 0]
            print(name, size, "%.2f %.2f %.2f" % (rate, ref, ref / rate))
        else:
            print(name, size, "%.2f - -" % rate)
