#!/usr/bin/env python3
"""Compare simple queries with PostgreSQL 17, continuing after server failures."""

import argparse
from collections import Counter, defaultdict
from contextlib import closing, nullcontext
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE.parent / "e2e"))
import pgclient
import run as e2e

TYPES = {**e2e.TYPE_NAMES, 114: "json", 1003: "name[]", 1007: "int4[]", 1009: "text[]",
         1186: "interval", 1231: "numeric[]", 1266: "timetz", 2205: "regclass", 2206: "regtype",
         2950: "uuid", 3802: "jsonb", 3904: "int4range", 3906: "numrange",
         3912: "daterange", 4451: "int4multirange"}


def render(result):
    """Keep the e2e transcript format but display type names without numeric IDs."""
    for line in e2e.render_result(result):
        if line.startswith("columns: "):
            line = re.sub(r"\(\S+ (\d+)\)", lambda m: "(" + TYPES.get(int(m[1]), "?") + ")", line)
        yield line


class DeadlineSocket:
    """Budget the entire exchange, including servers that trickle out data."""

    def __init__(self, sock, seconds):
        self.sock = sock
        self.seconds = seconds
        self.reset()

    def reset(self):
        self.end = time.monotonic() + self.seconds

    def _ready(self):
        remaining = self.end - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("statement deadline expired")
        self.sock.settimeout(remaining)
        return self.sock

    def recv(self, size):
        return self._ready().recv(size)

    def sendall(self, data):
        self._ready().sendall(data)

    def close(self):
        self.sock.close()


class Connection(pgclient.Connection):
    """Handle COPY data frames here. Leave errors, tags and ReadyForQuery to e2e."""

    def _read_message(self):
        while True:
            kind, body = super()._read_message()
            if kind == "G":
                if self.payload is None:
                    self._send(b"f", b"missing -- stdin directive\0")
                else:
                    self._send(b"d", self.payload.encode())
                    self._send(b"c", b"")
            elif kind == "d":
                self.output.extend(body.body)
            elif kind not in ("H", "c"):
                return kind, body

    def execute(self, sql, payload=None):
        self.payload = payload
        self.output = bytearray()
        self.sock.reset()
        response = self.query(sql)
        lines = []
        for result in response:
            if self.output and not result.error:
                lines.append("copy: " + json.dumps(self.output.decode("utf8"), ensure_ascii=False))
            lines.extend(render(result))
        if response.status != "I":
            lines.append("transaction status: " + response.status)
        return lines


def connect(args):
    sock = socket.create_connection(args.address, timeout=args.timeout)
    conn = Connection(DeadlineSocket(sock, args.timeout), args.timeout)
    conn.output, conn.payload = bytearray(), None
    try:
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        conn._startup("rattledb", "rattledb", {"TimeZone": "UTC", "application_name": "regress"})
        return conn
    except BaseException:
        sock.close()
        raise


class ManagedRattled:
    """Optional WSL lifecycle for the dedicated regress instance only."""

    wsl = ["wsl", "-d", "Ubuntu-24.04", "--", "bash", "-s"]
    process = None

    def __init__(self, port):
        self.port = port
        # A restart must reuse this run's cluster. Parallel runs and
        # successive measurements of different builds need separate data.
        self.data = f"regress-{port}-{time.time_ns()}"

    def stop(self):
        if self.process is None:
            return
        if self.process.poll() is None:
            command = f"pkill -f 'rattled.verdict --listen 0.0.0.0:{self.port} '\n"
            subprocess.run(self.wsl, input=command.encode(), timeout=10)
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                subprocess.run(self.wsl, input=command.replace("pkill", "pkill -KILL").encode(),
                               timeout=10)
                self.process.wait(timeout=5)
        self.process = None

    def restart(self):
        self.stop()
        self.process = subprocess.Popen(self.wsl, stdin=subprocess.PIPE, stdout=sys.stderr)
        build = os.environ.get("RATTLEDB_BUILD_DIR", "~/src/rattledb-regress")
        self.process.stdin.write((
            f"cd {build} || exit 1\n"
            'export TEST_TMPDIR="$PWD/test-tmp"\n'
            'mkdir -p "$TEST_TMPDIR" || exit 1\n'
            f"exec -a rattled.verdict ./bazel-bin/crates/rattled/rattled "
            f'--listen 0.0.0.0:{self.port} --autovacuum off --data "$TEST_TMPDIR/{self.data}"\n'
        ).encode())
        self.process.stdin.close()
        for _ in range(50):
            if self.process.poll() is not None:
                raise RuntimeError("rattled exited during startup")
            try:
                with socket.create_connection(("127.0.0.1", self.port), timeout=0.25):
                    return
            except OSError:
                time.sleep(0.1)
        raise TimeoutError("rattled did not start")

    def __enter__(self):
        try:
            self.restart()
        except BaseException:
            self.stop()
            raise
        return self

    def __exit__(self, *exc):
        self.stop()


def statements(path):
    """Associate feature labels and optional JSON COPY input with e2e statements."""
    lines = path.read_text(encoding="utf8").splitlines()
    feature = path.stem
    previous = 0
    for st in e2e.parse_case(path):
        payload = None
        for line in lines[previous:st.line - 1]:
            if line.startswith("-- feature "):
                feature = line[11:]
            if line.startswith("-- stdin "):
                payload = json.loads(line[9:])
        previous = st.line - 1 + len(st.sql.splitlines())
        sql = e2e.render_sql(st)
        if payload is not None:
            sql.insert(0, "-- stdin " + json.dumps(payload))
        yield st, feature, payload, sql


def state(lines):
    return next((s.split()[1] for s in lines if s.startswith(("ERROR ", "FATAL ", "PANIC "))), None)


def classify(expected, actual):
    want, got = state(expected), state(actual)
    if actual == expected:
        return "pass"
    if got == "0A000" or (got == "42601" and not want):
        return "unsupported"
    if want != got:
        return "error"
    return "fail"


def run_file(path, args, manager, log, version):
    output = path.with_suffix(".out")
    cases = list(statements(path))
    reference = [] if args.record else e2e.parse_out(output)
    if not args.record and (len(reference) != len(cases) or any(
            block[:len(sql)] != sql for block, (_, _, _, sql) in zip(reference, cases))):
        sys.exit(f"stale SQL in {output}, re-record on PostgreSQL 17")
    counts, blocks = Counter(), []
    conn = None
    try:
        for i, (st, feature, payload, sql) in enumerate(cases):
            expected = [] if args.record else reference[i][len(sql):]
            try:
                if conn is None:
                    conn = connect(args)
                actual = conn.execute(st.sql, payload)
                status = "recorded" if args.record else classify(expected, actual)
            except (OSError, pgclient.ProtocolError, pgclient.AuthError, pgclient.ServerError,
                    UnicodeError, ValueError) as exc:
                status, actual = "fail", [f"connection failure: {exc}"]
                if conn:
                    conn.close()
                    conn = None
                if manager:
                    try:
                        manager.restart()
                    except (OSError, RuntimeError, subprocess.SubprocessError) as restart:
                        actual.append(f"restart failure: {restart}")
            blocks.append((st, sql, actual))
            counts[status] += 1
            if log:
                print(json.dumps(dict(file=path.relative_to(HERE / "sql").as_posix(),
                                      statement=st.index, line=st.line, feature=feature,
                                      status=status, sql=st.sql, sqlstate=state(actual),
                                      expected_state=state(expected),
                                      expected=next(iter(expected), ""), actual=next(iter(actual), ""),
                                      differences=[] if status in ("pass", "recorded") else actual)),
                      file=log, flush=True)
    finally:
        if conn:
            conn.close()
    if args.record and not counts["fail"]:
        output.write_text(e2e.format_out(blocks, version), encoding="utf8", newline="\n")
    return counts


def summary(label, counts):
    print(f"{label:38} {sum(counts.values()):5}", *(f"{counts[k]:5}" for k in
          ("pass", "fail", "error", "unsupported", "recorded")), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--record", action="store_true")
    parser.add_argument("--server", required=True, metavar="HOST:PORT")
    parser.add_argument("--manage-rattled", action="store_true",
                        help="start, restart on disconnect and stop the regress WSL build")
    parser.add_argument("--jsonl", type=Path)
    parser.add_argument("--timeout", type=float, default=5)
    parser.add_argument("cases", nargs="*", help="file stems, default all")
    args = parser.parse_args()
    host, _, port = args.server.rpartition(":")
    if not host or not port.isdecimal() or not 0 < args.timeout < 3600:
        parser.error("specify HOST:PORT and a timeout in (0, 3600)")
    args.address = (host, int(port))
    if args.manage_rattled and (args.record or host != "127.0.0.1" or not 1 <= int(port) <= 65535):
        parser.error("--manage-rattled requires --check --server 127.0.0.1:PORT")
    paths = sorted((HERE / "sql").glob("*/*.sql"))
    if args.cases:
        paths = [p for p in paths if p.stem in args.cases]
        if set(args.cases) != {p.stem for p in paths}:
            parser.error("unknown case name")
    version = None
    if args.record:
        with closing(connect(args)) as conn:
            version = conn.parameters.get("server_version", "")
            banner = conn.query("SELECT version()")[0].rows[0][0]
            if not version.startswith("17.") or "rattleDB" in banner or not banner.startswith("PostgreSQL 17."):
                parser.error("recording requires PostgreSQL 17")
    areas = defaultdict(Counter)
    print(f"{'case':38} total  pass  fail error unsup saved")
    with (ManagedRattled(int(port)) if args.manage_rattled else nullcontext()) as manager, (
            args.jsonl.open("w", encoding="utf8") if args.jsonl else nullcontext()) as log:
        for path in paths:
            counts = run_file(path, args, manager, log, version)
            areas[path.parent.name].update(counts)
            summary(path.stem, counts)
    total = Counter()
    for area, counts in areas.items():
        summary(area.upper(), counts)
        total.update(counts)
    summary("TOTAL", total)
    return int(any(total[k] for k in ("fail", "error", "unsupported")))


if __name__ == "__main__":
    sys.exit(main())
