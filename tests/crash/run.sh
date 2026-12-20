#!/bin/bash
# From the WSL build tree: bash tests/crash/run.sh [N] [--tiny]
set -eu
: "${TEST_TMPDIR:?set TEST_TMPDIR to a scratch directory}"
exec python3 - "$@" <<'PY'
import math, os, pathlib, random, re, signal, subprocess, sys, tempfile, time

args = sys.argv[1:]
flags = []
if "--tiny" in args:
    args.remove("--tiny")
    flags.append("--tiny")
n = int(args[0]) if args else 200
if n <= 0 or len(args) > 1:
    raise SystemExit("usage: bash tests/crash/run.sh [N] [--tiny]")
root = pathlib.Path(tempfile.mkdtemp(dir=os.environ["TEST_TMPDIR"], prefix="kill-"))
cmd = ["bazel-bin/tests/crash/crashload", str(root / "cluster"), *flags]
state = (0, 0)
times = []
extra = 0
print("scratch", root, "iterations", n, "flags", flags, flush=True)

def require(condition, info):
    if not condition:
        raise SystemExit(f"iteration {iteration}, delay {ms} ms, {root}: {info}")

for iteration in range(1, n + 1):
    ms = random.randint(50, 2000)
    with (root / "log").open("wb") as out, (root / "err").open("wb") as err:
        with subprocess.Popen(cmd, stdout=out, stderr=err) as writer:
            try:
                time.sleep(ms / 1000)
            finally:
                writer.kill()
                writer.wait()
        require(writer.returncode == -signal.SIGKILL, (root / "err").read_text())
    ack, plan = state, None
    with (root / "log").open("rb") as records:
        for record in records:
            if not record.endswith(b"\n"):
                break
            kind, seq, checksum = record.split()
            pair = (int(seq), int(checksum))
            if kind == b"PLAN":
                require(plan is None and pair[0] == ack[0] + 1, (record, ack, plan))
                plan = pair
            else:
                require(kind == b"ACK" and plan == pair, (record, ack, plan))
                ack, plan = pair, None
    result = subprocess.run(cmd + ["--verify"], capture_output=True, text=True)
    require(result.returncode == 0, result.stderr)
    line = re.fullmatch(r"STATE (\d+) (\d+)\n", result.stdout)
    require(line, result.stdout)
    state = tuple(map(int, line.groups()))
    require(state == ack or state == plan, (state, ack, plan))
    extra += state != ack
    timing = re.search(r"store recovery .* us=(\d+)", result.stderr)
    require(timing, result.stderr)
    times.append(int(timing[1]))
    if iteration % 10 == 0:
        print(f"{iteration}/{n} seq={state[0]} recovery_us={times[-1]}", flush=True)

times.sort()
def percentile(fraction):
    return times[math.ceil(n * fraction) - 1] / 1000

if state[0] == 0:
    raise SystemExit("no progress")
print(f"passed={n} failures=0 seq={state[0]} in_flight={extra} "
      f"recovery_ms p50={percentile(.5)} p99={percentile(.99)} max={percentile(1)}")
PY
