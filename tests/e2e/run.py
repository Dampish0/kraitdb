#!/usr/bin/env python3
"""End-to-end SQL test runner for rattleDB (standard library only).

    python run.py --record --server 127.0.0.1:54317 [CASE ...]   # write cases/NAME.out
    python run.py --check  --server 127.0.0.1:5432  [CASE ...]   # diff against them

Case files (cases/NAME.sql)
---------------------------
Each statement ends with ';' at the end of a line and is sent as its own
simple Query message. Lines starting with '--' outside a statement are
comments. Directives (a whole line, exactly as written):

  -- multi ... -- end      everything in between is sent verbatim as ONE Query
                           message (several statements; an empty block sends
                           the empty string).
  -- setup                 the next statement is run but its output is not
                           recorded or compared (only an ERROR fails it). Use
                           it for the DROP TABLE IF EXISTS that starts a file,
                           whose NOTICE depends on what earlier runs left.
  -- expect: ERROR XXXXX   the next statement must fail with SQLSTATE XXXXX and
                           nothing else is compared. Only for places where
                           docs/milestones/M1.md says rattleDB deliberately differs
                           from PostgreSQL. Against PostgreSQL the statement is
                           NOT sent (PostgreSQL would accept it and its state
                           would then diverge from rattleDB's).
  -- connect DB [USER]     close the connection and open a new one to database
                           DB (as USER, default the --user). Recorded as one
                           block: "connected" or the FATAL's SQLSTATE and
                           message. A failed connect leaves the old one open.

Each case file runs on a fresh connection. Expected output (cases/NAME.out) is
recorded from real PostgreSQL 17 and is the reference rattleDB must match.
"""

import argparse
import difflib
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import pgclient  # noqa: E402

CASES_DIR = os.path.join(HERE, "cases")

TYPE_NAMES = {
    16: "bool", 17: "bytea", 18: "char", 19: "name", 20: "int8", 21: "int2",
    23: "int4", 25: "text", 26: "oid", 700: "float4", 701: "float8",
    705: "unknown", 1042: "bpchar", 1043: "varchar", 1082: "date",
    1083: "time", 1114: "timestamp", 1184: "timestamptz", 1700: "numeric",
}

REQUIRED_PARAMETERS = {
    "server_version": None,  # any value, but must be present
    "server_encoding": "UTF8",
    "client_encoding": "UTF8",
    "DateStyle": None,
    "integer_datetimes": "on",
    "standard_conforming_strings": "on",
}

EXPECT_RE = re.compile(r"^-- expect: ERROR ([0-9A-Z]{5})$")
HEADER_RE = re.compile(r"^=== #(\d+) \(line (\d+)\)$")


# ---------------------------------------------------------------------------
# Case file parsing


class Statement:
    def __init__(self, index, line, sql, multi=False, setup=False, expect=None, connect=None):
        self.connect = connect  # (database, user or None) for '-- connect'
        self.index = index    # 1-based position in the file
        self.line = line      # 1-based line where it starts
        self.sql = sql        # exact text sent
        self.multi = multi
        self.setup = setup
        self.expect = expect  # SQLSTATE for '-- expect: ERROR XXXXX'


class CaseError(Exception):
    pass


def parse_case(path):
    with open(path, encoding="utf-8", newline="") as f:
        text = f.read()
    lines = text.replace("\r\n", "\n").split("\n")
    stmts = []
    pending = None  # ('setup', line) or ('expect', code, line)
    buf, start = [], None
    in_multi = False

    def add(sql, line, multi):
        kw = dict(multi=multi)
        if pending:
            if pending[0] == "setup":
                kw["setup"] = True
            else:
                if multi:
                    raise CaseError("%s:%d: '-- expect:' cannot apply to a multi block"
                                    % (path, pending[2]))
                kw["expect"] = pending[1]
        stmts.append(Statement(len(stmts) + 1, line, sql, **kw))

    for n, raw in enumerate(lines, 1):
        stripped = raw.strip()
        if in_multi:
            if stripped == "-- end":
                add("\n".join(buf), start, True)
                buf, start, in_multi, pending = [], None, False, None
            else:
                buf.append(raw)
            continue
        if buf:  # inside a single statement
            buf.append(raw)
            if not stripped.startswith("--") and stripped.endswith(";"):
                add("\n".join(buf), start, False)
                buf, start, pending = [], None, None
            continue
        if stripped == "":
            continue
        if stripped.startswith("--"):
            if stripped.startswith("-- connect "):
                if pending:
                    raise CaseError("%s:%d: a directive cannot apply to '-- connect'" % (path, n))
                words = stripped.split()[2:]
                if len(words) not in (1, 2):
                    raise CaseError("%s:%d: bad directive (want '-- connect DB [USER]')" % (path, n))
                stmts.append(Statement(len(stmts) + 1, n, stripped, connect=(words[0], words[1] if len(words) == 2 else None)))
            elif stripped == "-- multi":
                in_multi, start = True, n + 1
            elif stripped == "-- end":
                raise CaseError("%s:%d: '-- end' without '-- multi'" % (path, n))
            elif stripped == "-- setup":
                if pending:
                    raise CaseError("%s:%d: two directives for one statement" % (path, n))
                pending = ("setup", n)
            elif stripped.startswith("-- expect:"):
                m = EXPECT_RE.match(stripped)
                if not m:
                    raise CaseError("%s:%d: bad directive (want '-- expect: ERROR XXXXX')"
                                    % (path, n))
                if pending:
                    raise CaseError("%s:%d: two directives for one statement" % (path, n))
                pending = ("expect", m.group(1), n)
            continue
        buf, start = [raw], n
        if stripped.endswith(";"):
            add(raw, n, False)
            buf, start, pending = [], None, None
    if in_multi:
        raise CaseError("%s: '-- multi' block never closed with '-- end'" % path)
    if buf:
        raise CaseError("%s:%d: statement not terminated by ';' at end of a line" % (path, start))
    if pending:
        raise CaseError("%s: directive at end of file applies to nothing" % path)
    return stmts


# ---------------------------------------------------------------------------
# Rendering results as text


def quote(v, column=False):
    """Values are bare when that is unambiguous, else a JSON string."""
    if (v == "" or v != v.strip() or v == "NULL" or v.startswith("(")
            or any(c in v for c in '|"\\') or any(ord(c) < 32 or ord(c) == 127 for c in v)
            or (column and " " in v)):
        return json.dumps(v, ensure_ascii=False)
    return v


def render_value(v):
    return "NULL" if v is None else quote(v)


def render_type(oid):
    return "%s %d" % (TYPE_NAMES.get(oid, "?"), oid)


def render_fields(f, loose=False, constraints=False):
    sev = f.get("V") or f.get("S") or "?"
    s = "%s %s" % (sev, f.get("C", "?????"))
    if not loose:
        s += " " + f.get("M", "")
        if "D" in f and (constraints and f.get("C") in ("23502", "23514") or
                         f.get("C") == "23505" or
                         f.get("C") == "2BP01" and f.get("M", "").startswith('role "')):
            s += " [DETAIL: %s]" % f["D"]
        if "P" in f:
            s += " [position %s]" % f["P"]
    return s


def render_result(r, loose=False, constraints=False):
    out = []
    for n in r.notices:
        out.append("notice: " + render_fields(n))
    # A statement that fails shows only its error, as clients (libpq, psql)
    # do: PostgreSQL may send RowDescription, and even some DataRows, before
    # an ErrorResponse (e.g. for LIMIT -1), and that is not part of the
    # contract rattleDB has to match.
    if r.columns is not None and r.error is None:
        if r.columns:
            out.append("columns: " + " | ".join("%s (%s)" % (quote(name, True), render_type(oid))
                                                for name, oid in r.columns))
        else:
            out.append("columns: (none)")
        for row in r.rows:
            out.append("row: " + (" | ".join(render_value(v) for v in row) if row else "(none)"))
    if r.error is not None:
        out.append(render_fields(r.error, loose, constraints))
    elif r.empty:
        out.append("empty query")
    else:
        out.append("tag: %s" % r.tag)
    return out


def render_sql(st):
    lines = []
    if st.setup:
        lines.append("-- setup")
    if st.expect:
        lines.append("-- expect: ERROR %s" % st.expect)
    if st.multi:
        lines.append("-- multi")
    lines.extend(st.sql.split("\n"))
    if st.multi:
        lines.append("-- end")
    lines.append("--")
    return lines


def expect_line(code):
    return "ERROR %s (M1 deviation: only the SQLSTATE is checked)" % code


def run_statement(conn, st, target, loose, constraints=False):
    """Run one statement; return its rendered output lines."""
    if st.expect and target == "postgres":
        return [expect_line(st.expect)]
    resp = conn.query(st.sql)
    if st.expect:
        errs = [r.error for r in resp.results if r.error]
        if len(resp.results) == 1 and errs and errs[0].get("C") == st.expect:
            return [expect_line(st.expect)]
        return [line for r in resp.results for line in render_result(r)]
    if st.setup:
        errs = [r.error for r in resp.results if r.error]
        if errs:
            return ["setup FAILED: " + render_fields(errs[0])]
        return ["(setup: output not checked)"]
    out = []
    for r in resp.results:
        out.extend(render_result(r, loose, constraints))
    for pid, channel, payload in resp.notifications:
        out.append("notification: %s %s from %s" % (quote(channel, True), quote(payload),
                   "this session" if pid == conn.backend_pid else "another session"))
    if resp.status != "I":
        out.append("transaction status: %s" % resp.status)
    return out


def run_case(args, path, target):
    """Run a case file on a fresh connection; return a list of blocks.

    A block is (statement, sql_lines, result_lines)."""
    stmts = parse_case(path)
    blocks = []
    try:
        conn = pgclient.connect(args.host, args.port, args.user, args.database,
                                timeout=args.timeout)
    except Exception as e:  # noqa: BLE001
        msg = "CONNECT FAILED: %s: %s" % (type(e).__name__, e)
        return [(st, render_sql(st), [msg]) for st in stmts]
    try:
        for i, st in enumerate(stmts):
            if st.connect:
                try:
                    new = pgclient.connect(args.host, args.port, st.connect[1] or args.user, st.connect[0],
                                           timeout=args.timeout)
                except pgclient.ServerError as e:
                    blocks.append((st, render_sql(st), ["FATAL %s: %s" % (e.fields.get("C", "?"), e.fields.get("M", "?"))]))
                    continue
                except Exception as e:  # noqa: BLE001
                    blocks.append((st, render_sql(st), ["CONNECT FAILED: %s: %s" % (type(e).__name__, e)]))
                    continue
                conn.close()
                conn = new
                blocks.append((st, render_sql(st), ["connected"]))
                continue
            try:
                res = run_statement(conn, st, target, args.loose, path.endswith(("role_security.sql", "objects_roles.sql")))
            except pgclient.ProtocolError as e:
                blocks.append((st, render_sql(st), ["PROTOCOL ERROR: %s" % e]))
                for rest in stmts[i + 1:]:
                    blocks.append((rest, render_sql(rest),
                                   ["NOT RUN: connection lost at statement #%d" % st.index]))
                return blocks
            blocks.append((st, render_sql(st), res))
    finally:
        conn.close()
    return blocks


def format_out(blocks, server_version):
    lines = ["# Expected output recorded from PostgreSQL %s by run.py --record." % server_version,
             "# The reference rattleDB must match. Re-record instead of editing by hand.",
             ""]
    for st, sql, res in blocks:
        lines.append("=== #%d (line %d)" % (st.index, st.line))
        lines.extend(sql)
        lines.extend(res)
        lines.append("")
    return "\n".join(lines)


def parse_out(path):
    """Split a .out file into a list of blocks, each a list of lines."""
    with open(path, encoding="utf-8", newline="") as f:
        lines = f.read().replace("\r\n", "\n").split("\n")
    blocks, cur = [], None
    for line in lines:
        if HEADER_RE.match(line):
            cur = []
            blocks.append(cur)
        elif cur is not None:
            cur.append(line)
    for b in blocks:
        while b and b[-1] == "":
            b.pop()
    return blocks


def loosen(lines):
    """For --loose: reduce recorded error lines to 'ERROR XXXXX'."""
    out = []
    for line in lines:
        m = re.match(r"^(ERROR|FATAL|PANIC) ([0-9A-Z]{5})( .*)?$", line)
        if m and "(M1 deviation" not in line:
            line = "%s %s" % (m.group(1), m.group(2))
        out.append(line)
    return out


# ---------------------------------------------------------------------------
# Startup check and target detection


def startup_check(args):
    """Return (ok, server_version, target, problems)."""
    problems = []
    try:
        conn = pgclient.connect(args.host, args.port, args.user, args.database,
                                timeout=args.timeout, application_name="rattledb-e2e")
    except Exception as e:  # noqa: BLE001
        return False, None, None, ["cannot connect: %s: %s" % (type(e).__name__, e)]
    with conn:
        p = conn.parameters
        for name, want in REQUIRED_PARAMETERS.items():
            if name not in p:
                problems.append("ParameterStatus %s missing" % name)
            elif want is not None and p[name] != want:
                problems.append("ParameterStatus %s = %r, expected %r" % (name, p[name], want))
        if conn.backend_pid is None:
            problems.append("no BackendKeyData")
        if conn.status != "I":
            problems.append("first ReadyForQuery status %r, expected 'I'" % conn.status)
        if args.verbose:
            for k in sorted(p):
                print("  ParameterStatus %s = %s" % (k, p[k]))
        target = args.target
        if target == "auto":
            try:
                r = conn.query("SELECT version()").results
                v = r[0].rows[0][0] if r and r[0].rows else ""
            except pgclient.ProtocolError:
                v = ""
            target = "postgres" if v.startswith("PostgreSQL") and "rattleDB" not in v else "rattledb"
            if args.verbose:
                print("  version() = %s" % v)
    return not problems, p.get("server_version"), target, problems


# ---------------------------------------------------------------------------


def resolve_cases(names):
    if not names:
        return sorted(os.path.join(CASES_DIR, f) for f in os.listdir(CASES_DIR)
                      if f.endswith(".sql"))
    paths = []
    for n in names:
        if os.path.isfile(n):
            paths.append(os.path.abspath(n))
            continue
        base = os.path.basename(n)
        if base.endswith(".sql") or base.endswith(".out"):
            base = base[:-4]
        p = os.path.join(CASES_DIR, base + ".sql")
        if not os.path.isfile(p):
            sys.exit("no such case: %s" % n)
        paths.append(p)
    return paths


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = ap.add_mutually_exclusive_group(required=True)
    mode.add_argument("--record", action="store_true", help="write cases/NAME.out")
    mode.add_argument("--check", action="store_true", help="diff against cases/NAME.out")
    ap.add_argument("--server", required=True, metavar="HOST:PORT")
    ap.add_argument("--user", default="rattledb")
    ap.add_argument("--database", default="rattledb")
    ap.add_argument("--timeout", type=float, default=10.0, help="seconds per socket read")
    ap.add_argument("--target", choices=["auto", "postgres", "rattledb"], default="auto",
                    help="what the server is (auto: from version())")
    ap.add_argument("--loose", action="store_true",
                    help="compare errors by SQLSTATE only (ignore message and position)")
    ap.add_argument("--force", action="store_true", help="allow --record against rattleDB")
    ap.add_argument("-v", "--verbose", action="store_true")
    ap.add_argument("cases", nargs="*", help="case names (default: all)")
    args = ap.parse_args()

    host, _, port = args.server.rpartition(":")
    if not host or not port.isdigit():
        sys.exit("--server must be HOST:PORT")
    args.host, args.port = host, int(port)

    paths = resolve_cases(args.cases)
    for p in paths:  # fail fast on malformed case files
        try:
            parse_case(p)
        except CaseError as e:
            sys.exit("case file error: %s" % e)

    ok, version, target, problems = startup_check(args)
    print("server %s: server_version %s, target %s" % (args.server, version, target))
    for pr in problems:
        print("STARTUP CHECK FAILED: %s" % pr)
    if target is None:
        return 2

    if args.record:
        if target != "postgres" and not args.force:
            print("refusing to record from a server that is not PostgreSQL "
                  "(the .out files are the reference); use --force to override")
            return 2
        if not ok:
            return 2
        total = 0
        for p in paths:
            blocks = run_case(args, p, target)
            out = p[:-4] + ".out"
            with open(out, "w", encoding="utf-8", newline="\n") as f:
                f.write(format_out(blocks, version))
            total += len(blocks)
            bad = [b for b in blocks if any(l.startswith(("PROTOCOL ERROR", "NOT RUN",
                                                          "CONNECT FAILED", "setup FAILED"))
                                            for l in b[2])]
            print("recorded %-28s %3d statements%s" % (os.path.basename(out), len(blocks),
                                                       "  (%d PROBLEMS)" % len(bad) if bad else ""))
        print("recorded %d statements in %d files" % (total, len(paths)))
        return 0

    # --check
    total = passed = 0
    failed_files = []
    for p in paths:
        name = os.path.basename(p)
        out = p[:-4] + ".out"
        blocks = run_case(args, p, target)
        if not os.path.isfile(out):
            print("FAIL %s: no expected output %s (run --record)" % (name, os.path.basename(out)))
            total += len(blocks)
            failed_files.append(name)
            continue
        expected = parse_out(out)
        file_fail = 0
        if len(expected) != len(blocks):
            print("FAIL %s: case has %d statements but %s has %d (stale? re-record)"
                  % (name, len(blocks), os.path.basename(out), len(expected)))
        for i, (st, sql, res) in enumerate(blocks):
            total += 1
            exp = expected[i] if i < len(expected) else []
            # A multi-line DETAIL is recorded as several lines.
            act = [part for line in sql + res for part in line.split("\n")]
            if args.loose:
                exp, act = loosen(exp), loosen(act)
            if exp == act:
                passed += 1
                continue
            file_fail += 1
            print("FAIL %s:%d (statement #%d)" % (name, st.line, st.index))
            for line in difflib.unified_diff(exp, act, "expected", "actual", lineterm="", n=50):
                print("    " + line)
        if len(expected) > len(blocks):
            file_fail += 1
        if file_fail:
            failed_files.append(name)
        elif args.verbose:
            print("ok   %s (%d statements)" % (name, len(blocks)))
    failed = total - passed
    print()
    print("%d statements in %d files: %d passed, %d failed%s"
          % (total, len(paths), passed, failed,
             "" if ok else "; STARTUP CHECK FAILED"))
    if failed_files:
        print("failing files: " + ", ".join(failed_files))
    return 0 if ok and not failed_files else 1


if __name__ == "__main__":
    sys.exit(main())
