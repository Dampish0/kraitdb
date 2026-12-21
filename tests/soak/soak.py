#!/usr/bin/env python3
"""Unattended soak runner for the crash, index and replication harnesses.

Runs randomly chosen harness modes with fresh seeds in parallel until a time
budget expires. Each run gets its own scratch directory and port range. Passing
runs are deleted; a failing run keeps its scratch directory (server logs and
data files) plus the harness output, packed as a tarball under --out, and a line
in results.jsonl records the mode, seed and binary hash needed to replay it:

    RATTLEDB_SEED=<seed> RATTLEDB_PORT=<port> TEST_TMPDIR=/tmp python3 -B tests/<script> <args>

Usage, from a tree whose bazel-bin/crates/rattled/rattled is the binary under test:
    python3 -B tests/soak/soak.py --hours 6 --workers 4 --out /path/to/results
"""
import argparse, hashlib, json, os, random, shutil, subprocess, sys, tarfile, tempfile, threading, time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BIN = ROOT / "bazel-bin/crates/rattled/rattled"

# (weight, label, script, args, timeout seconds)
MODES = [
    (4, "crash", "crash/server.py", ["crash", "100"], 1800),
    (3, "audit", "crash/server.py", ["audit", "100"], 1800),
    (3, "dml", "crash/server.py", ["dml", "60"], 1800),
    (3, "concurrent", "crash/server.py", ["concurrent"], 1800),
    (1, "restart", "crash/server.py", ["restart"], 900),
    (3, "index-fuzz", "crash/indexes.py", ["fuzz", "1000"], 3600),
    (3, "index-crash", "crash/indexes.py", ["crash", "100"], 3600),
    (2, "replication", "replication/run.py", [], 3600),
]

# Keep every harness temporary directory; the runner decides what to delete.
SHIM = ("import runpy, sys, tempfile\n"
        "tempfile.TemporaryDirectory.cleanup = lambda self: None\n"
        "tempfile.TemporaryDirectory._cleanup = classmethod(lambda *a, **k: None)\n"
        "sys.argv = sys.argv[1:]\n"
        "sys.path.insert(0, sys.argv[0].rsplit('/', 1)[0])\n"
        "runpy.run_path(sys.argv[0], run_name='__main__')\n")


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--hours", type=float, default=6)
    ap.add_argument("--workers", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--scratch", type=Path, default=Path(tempfile.gettempdir()))
    # Stay below the Linux ephemeral range (32768-60999): client connections from
    # parallel workers can otherwise take a port just before a server binds it.
    ap.add_argument("--base-port", type=int, default=20000)
    ap.add_argument("--only", nargs="*", help="restrict to these mode labels")
    ap.add_argument("--max-failures", type=int, default=20,
                    help="stop all workers after this many failed runs")
    a = ap.parse_args()
    modes = [m for m in MODES if not a.only or m[1] in a.only]
    if not modes:
        raise SystemExit("no modes selected")
    binary = sha256(BIN)
    a.out.mkdir(parents=True, exist_ok=True)
    results = a.out / "results.jsonl"
    deadline = time.time() + a.hours * 3600
    lock = threading.Lock()
    counts = {}
    rng = random.SystemRandom()

    def failures():
        with lock:
            return sum(n for (_, ok), n in counts.items() if not ok)
    print(f"rattled {binary[:16]}  workers {a.workers}  hours {a.hours}  out {a.out}", flush=True)

    def record(entry):
        with lock:
            with results.open("a") as f:
                f.write(json.dumps(entry) + "\n")
            key = (entry["mode"], entry["ok"])
            counts[key] = counts.get(key, 0) + 1

    def worker(i):
        port = a.base_port + 20 * i
        while time.time() < deadline and failures() < a.max_failures:
            _, label, script, args, limit = rng.choices(modes, weights=[m[0] for m in modes])[0]
            seed = rng.randrange(1 << 31)
            run = Path(tempfile.mkdtemp(dir=a.scratch, prefix=f"soak-{label}-{seed}-"))
            env = dict(os.environ, RATTLEDB_SEED=str(seed), RATTLEDB_PORT=str(port), TEST_TMPDIR=str(run))
            cmd = [sys.executable, "-B", "-c", SHIM, str(ROOT / "tests" / script), *args]
            start = time.time()
            try:
                p = subprocess.run(cmd, cwd=ROOT, env=env, capture_output=True, timeout=limit)
                rc, out = p.returncode, p.stdout + p.stderr
            except subprocess.TimeoutExpired as e:
                rc, out = "timeout", (e.stdout or b"") + (e.stderr or b"")
                subprocess.run(["pkill", "-f", f"rattled --listen 0.0.0.0:{port}"])
            entry = {"time": time.strftime("%Y-%m-%dT%H:%M:%S"), "mode": label, "seed": seed,
                     "port": port, "script": script, "args": args, "ok": rc == 0, "rc": rc,
                     "seconds": round(time.time() - start, 1), "rattled": binary,
                     "tail": out.decode(errors="replace").strip().splitlines()[-1:] }
            if rc != 0:
                (run / "harness.out").write_bytes(out)
                name = f"{entry['time'].replace(':', '')}-{label}-{seed}.tar.gz"
                with tarfile.open(a.out / name, "w:gz") as t:
                    t.add(run, arcname=run.name)
                entry["artifact"] = name
                print(f"FAIL {label} seed {seed} rc {rc} -> {name}", flush=True)
            shutil.rmtree(run, ignore_errors=True)
            record(entry)

    threads = [threading.Thread(target=worker, args=(i,), daemon=True) for i in range(a.workers)]
    for t in threads:
        t.start()
    last = time.time()
    while any(t.is_alive() for t in threads):
        time.sleep(5)
        if time.time() - last < 300 and any(t.is_alive() for t in threads):
            continue
        last = time.time()
        with lock:
            summary = ", ".join(f"{m} {'ok' if ok else 'FAIL'} {n}" for (m, ok), n in sorted(counts.items()))
        print(time.strftime("%H:%M"), summary or "running", flush=True)
    failed = failures()
    if failed >= a.max_failures:
        print("stopped early after", failed, "failures", flush=True)
    print("done,", sum(counts.values()), "runs,", failed, "failed", flush=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
