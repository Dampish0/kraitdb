"""Run in the WSL build copy after keys.sh. Uses one disposable port."""
from contextlib import contextmanager
from pathlib import Path
import hashlib
import os
import shutil
import signal
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/e2e"))
import pgclient

BIN = ROOT / "bazel-bin/crates/rattled/rattled"
CLI = ROOT / "bazel-bin/crates/rdb/rdb"
TMP = Path(os.environ["TEST_TMPDIR"])
ADDR = ("127.0.0.1", int(os.environ["RATTLEDB_PORT"]))
TARGET = "%s:%d" % ADDR
REQUEST = struct.pack("!II", 8, 80877103)


def wait(check):
    deadline = time.monotonic() + 5
    while not check():
        assert time.monotonic() < deadline
        time.sleep(.02)


@contextmanager
def server(proxy=False, method=None):
    with tempfile.TemporaryDirectory(dir=TMP) as name:
        work = Path(name)
        shutil.copytree(TMP / "P256", work / "cert")
        cmd = [BIN, "--data", work / "data", "--listen", TARGET,
               "--tls-cert", work / "cert/chain.pem", "--tls-key", work / "cert/server.key",
               "--authentication-timeout", "3"]
        if proxy:
            (work / "hba").write_text("hostssl all all 192.0.2.1/32 trust\nhost all all all reject\n")
            cmd += ["--proxy-protocol-from", "127.0.0.1/32", "--hba", work / "hba"]
        if method:
            (work / "hba").write_text(f"host replication all all {method}\nhost all all all {method}\n")
            verifier = subprocess.check_output([BIN, "--make-verifier", "rattledb"], input=b"test-only\n")
            (work / "users").write_bytes(verifier)
            cmd += ["--users", work / "users", "--hba", work / "hba"]
        log = work / "log"
        with log.open("wb") as out:
            proc = subprocess.Popen(cmd, stdout=out, stderr=out)
            try:
                wait(lambda: proc.poll() is not None or b"listening on" in log.read_bytes())
                assert proc.poll() is None, log.read_text()
                yield proc, work / "cert"
            finally:
                proc.terminate()
                try:
                    proc.wait(5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
                    raise
                assert proc.returncode == 0, log.read_text()


def read(sock, n):
    data = b""
    while len(data) < n:
        part = sock.recv(n - len(data))
        assert part, data
        data += part
    return data


def hello():
    ctx = ssl.create_default_context(cafile=str(TMP / "P256/ca.pem"))
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    incoming, outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
    client = ctx.wrap_bio(incoming, outgoing, server_hostname="localhost")
    try:
        client.do_handshake()
    except ssl.SSLWantReadError:
        pass
    return client, incoming, outgoing


def rejected(data, code, direct=False):
    with socket.create_connection(ADDR, timeout=5) as sock:
        if not direct:
            sock.sendall(REQUEST)
            assert read(sock, 1) == b"S"
        sock.sendall(data)
        reply = read(sock, 7)
        assert reply == bytes([21, 3, 3, 0, 2, 2, code]), (reply, code)


def interleaved_ccs(first):
    # Omit all key shares to elicit HelloRetryRequest. At this point CCS
    # between messages is legal, but CCS inside the next ClientHello is not.
    pos = 44 + first[43]
    pos += 2 + int.from_bytes(first[pos:pos+2], "big")
    pos += 1 + first[pos]
    extensions = bytearray()
    prefix = first[9:pos]
    pos += 2
    while pos < len(first):
        kind, n = struct.unpack_from("!HH", first, pos)
        extensions += b"\x00\x33\x00\x02\x00\x00" if kind == 51 else first[pos:pos+4+n]
        pos += 4 + n
    body = prefix + struct.pack("!H", len(extensions)) + extensions
    msg = b"\x01" + len(body).to_bytes(3, "big") + body
    record = first[:3] + struct.pack("!H", len(msg)) + msg
    with socket.create_connection(ADDR, timeout=5) as sock:
        sock.sendall(REQUEST)
        assert read(sock, 1) == b"S"
        sock.sendall(record)
        header = read(sock, 5)
        assert header[0] == 22
        retry = read(sock, int.from_bytes(header[3:], "big"))
        assert retry[6:10] == bytes.fromhex("cf21ad74")
        ccs = b"\x14\x03\x03\0\x01\x01"
        sock.sendall(ccs + b"\x16\x03\x03\0\x02\x01\0" + ccs)
        assert read(sock, 7) == b"\x15\x03\x03\0\x02\x02\x0a"


def tampered():
    client, incoming, outgoing = hello()
    with socket.create_connection(ADDR, timeout=5) as sock:
        sock.sendall(REQUEST)
        assert read(sock, 1) == b"S"
        while True:
            sock.sendall(outgoing.read())
            data = sock.recv(16384)
            assert data
            incoming.write(data)
            try:
                client.do_handshake()
                break
            except ssl.SSLWantReadError:
                continue
        sock.sendall(outgoing.read())
        client.write(b"\0" * 8)
        bad = bytearray(outgoing.read())
        bad[-1] ^= 1
        sock.sendall(bad)
        hdr = read(sock, 5)
        incoming.write(hdr + read(sock, int.from_bytes(hdr[3:], "big")))
        try:
            client.read()
            raise AssertionError("accepted corrupted record")
        except ssl.SSLError as e:
            assert "BAD_RECORD_MAC" in str(e), e


def verify(mode="verify-full", ca="P256", host="localhost", pin=""):
    cmd = [CLI, TARGET, "--sslmode", mode, "--host", host, "-c", "select ssl_is_used()"]
    if pin:
        cmd += ["--sslpin", pin]
    elif ca:
        cmd += ["--sslrootcert", TMP / ca / "ca.pem"]
    result = subprocess.run(cmd, capture_output=True, timeout=5)
    return result.returncode == 0 and result.stdout == b"t\n"


def private_files():
    with tempfile.TemporaryDirectory(dir=TMP) as name:
        work = Path(name)
        key = work / "key"
        cmd = [BIN, "--data", work / "db", "--listen", TARGET,
               "--tls-cert", TMP / "P256/chain.pem", "--tls-key", key]
        for mode, data, diagnostic in [
                (0o644, (TMP / "P256/server.key").read_bytes(), b"0600"),
                (0o600, bytes(4097), b"oversized"),
                (0o600, b"\xff", b"invalid")]:
            key.write_bytes(data)
            key.chmod(mode)
            result = subprocess.run(cmd, capture_output=True, timeout=5)
            assert result.returncode and diagnostic in result.stderr, result.stderr
    print("key permissions, size and invalid UTF-8 passed")


def exercise():
    with server() as (proc, cert):
        tasks = Path(f"/proc/{proc.pid}/task")
        idle = len(list(tasks.iterdir()))
        _, _, out = hello()
        first = out.read()
        interleaved_ccs(first)
        rejected(first, 120, True)
        rejected(b"\0\0\0\x08\0\x03\0\0", 10)
        rejected(b"\x16\x03\x03\x40\x01", 22)
        # A 65,537-byte ClientHello must fail on its fragmented header alone.
        rejected(b"\x16\x03\x03\0\x02\x01\0\x16\x03\x03\0\x02\xff\xfd", 50)
        rejected(b"\x16\x03\x03\0\x04\x14\0\0\0", 10)
        off = 44 + first[43]
        n = int.from_bytes(first[off:off+2], "big")
        rejected(first[:off+2] + b"\xfe\xff" * (n//2) + first[off+2+n:], 40)
        for opts, expected in [(["-tls1_2"], "alert protocol version"),
                               (["-tls1_3", "-groups", "P-384"], "alert handshake failure")]:
            result = subprocess.run(["openssl", "s_client", "-starttls", "postgres", "-connect", TARGET, *opts],
                                    input=b"", capture_output=True, timeout=5)
            assert result.returncode and expected in result.stderr.decode(), result.stderr
        with socket.create_connection(ADDR, timeout=5) as sock:
            sock.sendall(first[:-1])
            sock.shutdown(socket.SHUT_WR)
            assert sock.recv(1) == b""
        tampered()
        assert verify() and verify(host="127.0.0.1")
        assert verify("verify-ca", host="wrong.example") and not verify(host="wrong.example")
        assert not verify(ca="ED25519")
        assert verify("require", host="wrong.example")
        assert not verify("require", ca="ED25519")
        assert not verify("require", ca="missing")
        assert verify(ca="mixed")
        assert not verify(ca="RSA")
        pin = hashlib.sha256(ssl.PEM_cert_to_DER_cert((cert / "leaf2.pem").read_text())).hexdigest()
        assert verify("pin", pin=pin) and not verify("pin", pin="00" * 32)
        # A broken reload must leave the old identity available.
        shutil.copy(TMP / "ED25519/server.key", cert / "server.key")
        proc.send_signal(signal.SIGHUP)
        time.sleep(.1)
        assert verify()
        shutil.copy(TMP / "ED25519/chain.pem", cert / "chain.pem")
        proc.send_signal(signal.SIGHUP)
        wait(lambda: verify(ca="ED25519"))
        shutil.copy(TMP / "ED25519/leaf0.pem", cert / "chain.pem")
        proc.send_signal(signal.SIGHUP)
        wait(lambda: not verify(ca="ED25519"))
        assert not verify("require", ca="ED25519")
        assert verify("require", ca=None)
        wait(lambda: len(list(tasks.iterdir())) <= idle)
        print("alerts, truncation, tamper, DNS/IP/CA/pin, reload, expiry and thread cleanup passed")


def credentials():
    root = TMP / "P256/ca.pem"
    pin = hashlib.sha256(ssl.PEM_cert_to_DER_cert((TMP / "P256/leaf2.pem").read_text())).hexdigest()

    def check(mode, allowed, password="test-only"):
        with tempfile.TemporaryDirectory(dir=TMP) as out:
            env = dict(os.environ, RATTLEDB_REPL_USER="rattledb", RATTLEDB_REPL_PASSWORD=password, PGPASSWORD=password)
            backup = [BIN, "basebackup", "--from", TARGET + " " + mode, "--data", out]
            client = [CLI, TARGET, "-c", "select 1"]
            for option in mode.split():
                key, value = option.split("=", 1)
                client.extend(["--" + key, value])
            for cmd in (backup, client):
                result = subprocess.run(cmd, env=env, capture_output=True, timeout=15)
                assert (result.returncode == 0) == allowed, (cmd[0], mode, result.stderr)
                if not allowed and password == "test-only":
                    assert b"verify-full or pin" in result.stderr, result.stderr
                if allowed and cmd == client:
                    assert result.stdout == b"1\n"

    with server(method="password"):
        check("", False)
        check("sslmode=require", False)
        check(f"sslmode=require sslrootcert={root}", True)
        check(f"sslmode=verify-ca sslrootcert={root}", True)
        check(f"sslmode=verify-full sslrootcert={root}", True)
        check(f"sslmode=pin sslpin={pin}", True)
    with server(method="scram-sha-256"):
        check("", True)
        check("sslmode=require", True)
        check(f"sslmode=verify-full sslrootcert={root}", True)
        check(f"sslmode=verify-full sslrootcert={root}", False, "wrong")
    print("verified password gate, SCRAM and SCRAM-PLUS passed")


def forwarded():
    with server(True):
        addr = socket.inet_aton("192.0.2.1") + socket.inet_aton(ADDR[0]) + struct.pack("!HH", 3412, ADDR[1])
        for flags in (1, 0):
            body = addr + bytes([32, 0, 5, flags, 0, 0, 0, 0])
            header = b"\r\n\r\n\0\r\nQUIT\n\x21\x11" + struct.pack("!H", len(body))
            with socket.create_connection(ADDR, timeout=5) as sock:
                sock.sendall(header + body)
                c = pgclient.Connection(sock, 5)
                try:
                    c._startup("rattledb", "rattledb", {})
                except pgclient.ServerError as e:
                    assert not flags and e.fields["C"] == "28000"
                else:
                    assert flags
                    assert c.query("select client_addr,client_port from pg_stat_activity")[0].rows == [["192.0.2.1","3412"]]
                    assert c.query("select ssl from pg_stat_ssl")[0].rows == [["t"]]
        with socket.create_connection(ADDR, timeout=5) as sock:
            sock.sendall(REQUEST)
            sock.shutdown(socket.SHUT_WR)
            assert sock.recv(1) == b""
        print("mandatory PROXY v2, HBA and activity passed")


if __name__ == "__main__":
    credentials()
    private_files()
    exercise()
    forwarded()
