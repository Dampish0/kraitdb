"""Windows host, WSL build copy and the cached PostgreSQL 17 pgbench client.

Save a proved baseline binary as w14-trunk in the build tree. Supply BASE,
PORT and MODE (init, timed, write, pin, read or pause). A separate disposable cluster
per binary keeps the initial scale, history growth and restart count equal.
"""
import argparse
from contextlib import contextmanager
import math
import re
import socket
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "e2e"))
import pgclient

WSL = ["wsl", "-d", "Ubuntu-24.04", "--", "bash", "-s"]


@contextmanager
def server(base, port, old, dataset):
    binary = "./w14-trunk" if old else "./bazel-bin/crates/rattled/rattled"
    directory = "test-tmp/bench-w15-" + ("old" if old else "new") + dataset
    cmd = (f"cd {base} || exit 1\nexport TEST_TMPDIR=$PWD/test-tmp\nmkdir -p $TEST_TMPDIR\n"
           f"echo $$\nexec {binary} --listen 0.0.0.0:{port} --data {directory}\n")
    proc = subprocess.Popen(WSL, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    proc.stdin.write(cmd.encode())
    proc.stdin.close()
    pid = int(proc.stdout.readline())
    try:
        until = time.monotonic() + 90
        while proc.poll() is None and time.monotonic() < until:
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=.5):
                    break
            except OSError:
                time.sleep(.1)
        else:
            raise RuntimeError("benchmark server did not start")
        yield
    finally:
        if proc.poll() is None:
            subprocess.run(WSL, input=f"kill -TERM {pid}\n".encode(), check=True)
        assert proc.wait(60) == 0


def bench(port, args, logs=False, stall=None):
    program = 'pgbench "$@" rattledb'
    if logs:
        program = 'cd "$TEST_TMPDIR"; pgbench -l "$@" rattledb; cat pgbench_log.*'
    if stall is not None:
        program = ('cd "$TEST_TMPDIR"; pgbench -l "$@" rattledb & job=$!; '
                   'while ! ls pgbench_log.* >/dev/null 2>&1; do kill -0 "$job" || exit 1; done; '
                   'echo running >&2; wait "$job"; cat pgbench_log.*')
    client = ["docker", "run", "--rm", "--pull=never",
              "--add-host=host.docker.internal:host-gateway", "-e", "PGUSER=rattledb",
              "-e", "PGHOST=host.docker.internal", "-e", f"PGPORT={port}",
              "--tmpfs", "/bench", "-e", "TEST_TMPDIR=/bench",
              "postgres:17-alpine", "sh", "-ec", program, "bench"]
    if stall is None:
        out = subprocess.run(client + args, check=True, stdout=subprocess.PIPE, timeout=360).stdout.decode()
    else:
        # w13 blocks pgbench's startup scale discovery too. Wait for the
        # transaction log to open before taking the writer.
        with subprocess.Popen(client + args, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            for line in proc.stderr:
                if b"running" in line:
                    break
            else:
                raise RuntimeError("no timed transaction")
            query = stall.query("begin; update pgbench_accounts set abalance=99 where aid=1")
            assert query.status == "T"
            from threading import Timer
            timer = Timer(30, lambda: stall.query("rollback"))
            timer.start()
            output, errors = proc.communicate(timeout=90)
            timer.join()
            assert proc.returncode == 0, errors[-500:]
            out = output.decode()
    if "-i" in args:
        return
    assert "number of failed transactions: 0" in out, out[:600]
    tps = re.search(r"^tps = ([\d.]+)", out, re.M)
    assert tps, out[:600]
    times = sorted(int(line.split()[2]) for line in out.splitlines() if re.match(r"^\d+ \d+ \d+ ", line))
    tail = ""
    if logs:
        if stall is not None:
            assert times[-1] > 29000000, times[-1]
        assert len(times) == int(args[args.index("-t")+1]) * int(args[args.index("-c")+1])
        tail = f" p50/p99 us {times[math.ceil(.50*len(times))-1]}/{times[math.ceil(.99*len(times))-1]}"
    print(" ".join(args), "TPS", tps.group(1), tail, flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("base")
    parser.add_argument("port", type=int)
    parser.add_argument("mode", choices=["timed", "init", "write", "pin", "read", "pause"])
    parser.add_argument("--old", action="store_true")
    parser.add_argument("--clients", type=int, choices=[1,4,16], default=4)
    args = parser.parse_args()
    print(args.mode, "w14" if args.old else "wave2", flush=True)
    with server(args.base, args.port, args.old, ""):
        with pgclient.connect("127.0.0.1", args.port, timeout=60) as c:
            if args.mode == "init":
                bench(args.port, ["-i", "-s", "1"])
                return
            if args.mode == "timed":
                # Default pgbench maintenance truncates history, but the
                # three other balances are cumulative across invocations.
                before = int(c.query("select sum(bbalance) from pgbench_branches")[0].rows[0][0])
                bench(args.port, ["-c", str(args.clients), "-j", "4", "-T", "30", "-M", "prepared"])
                balances = []
                for table, column in [("accounts","abalance"), ("branches","bbalance"),
                                      ("tellers","tbalance"), ("history","delta")]:
                    balances.append(c.query(f"select sum({column}) from pgbench_{table}")[0].rows[0][0])
                assert len(set(balances[:3])) == 1 and int(balances[0]) == before + int(balances[3]), balances
                print("consistent balances", balances)
                return
            if args.mode in ("write", "pin"):
                if args.mode == "pin":
                    assert not args.old
                    assert c.query("begin isolation level repeatable read").status == "T"
                    old = c.query("select sum(abalance) from pgbench_accounts")[0].rows
                # Startup TRUNCATE needs the schema barrier held by our RR
                # session. Skip maintenance only for the pin experiment.
                flags = ["-n"] if args.mode == "pin" else []
                bench(args.port, flags + ["-c", "4", "-t", "200", "-M", "prepared"])
                if args.mode == "pin":
                    assert old and old == c.query("select sum(abalance) from pgbench_accounts")[0].rows
                    assert c.query("rollback").status == "I"
                return
            pause = args.mode == "pause"
            for n in (1, 4, 16):
                if pause and not args.old:
                    assert c.query("begin; update pgbench_accounts set abalance=99 where aid=1").status == "T"
                    c._send(b"Q", b"select pg_sleep(30)\0")
                count = 50 if pause and args.old else max(100, 1600 // n)
                start = time.monotonic()
                bench(args.port, ["-S", "-n", "-c", str(n), "-t", str(count), "-M", "prepared"], True,
                      c if pause and args.old else None)
                print("elapsed including startup", round(time.monotonic() - start, 3), flush=True)
                if pause and not args.old:
                    assert time.monotonic() - start < 30
                    assert c._read_message()[0] == "T"
                    assert c._read_message()[0] == "D"
                    assert c._read_message()[0] == "C"
                    assert c._read_message()[0] == "Z"
                    assert c.query("rollback").status == "I"


if __name__ == "__main__":
    main()
