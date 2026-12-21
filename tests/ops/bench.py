"""Interleave TPC-B-like runs on identical fresh clusters via Docker Desktop."""
from contextlib import contextmanager
import os
import re
import statistics
import subprocess
import time

PORT = int(os.environ["RATTLEDB_PORT"])


@contextmanager
def server(port, archive=False, extra=""):
    """Run only the child for this pipe's lifetime, even on test failure."""
    script = f"""
set -eu
cd ~/src/rattledb-ops
d=$(mktemp -d)
export TEST_TMPDIR=$d
bazel-bin/crates/rattled/rattled --listen 0.0.0.0:{port} --data "$d/db" {extra} {'--wal-archive "$d/archive"' if archive else ''} >"$d/log" 2>&1 &
p=$!
trap 'kill -TERM "$p" 2>/dev/null || true; wait "$p" || cat "$d/log" >&2' EXIT
until grep -q 'listening on' "$d/log"; do kill -0 "$p" || exit 1; sleep .05; done
echo ready
read -r finish || true
"""
    with subprocess.Popen(["wsl", "-d", "Ubuntu-24.04", "--", "bash", "-s"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        try:
            proc.stdin.write(script.encode())
            proc.stdin.flush()
            assert proc.stdout.readline().strip() == b"ready"
            # Docker Desktop publishes the WSL listener asynchronously.
            time.sleep(2)
            yield
        finally:
            proc.stdin.close()
            assert proc.wait(40) == 0


def bench():
    docker = ["docker", "run", "--rm", "--pull=never",
              "--add-host=host.docker.internal:host-gateway", "-e", "PGUSER=rattledb",
              "-e", "PGHOST=host.docker.internal", "-e", f"PGPORT={PORT}", "postgres:17-alpine"]
    scores = {False: [], True: []}
    for archive in (False, True, False, True):
        with server(PORT, archive):
            subprocess.run(docker + ["pgbench", "-i", "-s", "1"], check=True, timeout=180)
            # At scale one a quiet machine may never complete a segment.
            # Perform the same SQL switch on both sides during the timed run.
            with subprocess.Popen(docker + ["pgbench", "-c", "4", "-T", "30", "-M", "prepared"],
                                  text=True, stdout=subprocess.PIPE) as pg:
                time.sleep(12)
                subprocess.run(docker + ["psql", "-XAtc", "select pg_switch_wal()"], check=True, timeout=30)
                run, _ = pg.communicate(timeout=90)
                assert pg.returncode == 0
            print("archive", archive, run, flush=True)
            assert "number of failed transactions: 0" in run
            stats = subprocess.check_output(docker + ["psql", "-XAtc",
                "select archived_count,failed_count from pg_stat_archiver"], text=True).strip().split("|")
            print("archived, failed", stats)
            assert stats[1] == "0" and (int(stats[0]) > 0) == archive, stats
            sums = subprocess.check_output(docker + ["psql", "-XAtc",
                "select sum(abalance),(select sum(tbalance) from pgbench_tellers),"
                "(select sum(bbalance) from pgbench_branches),(select sum(delta) from pgbench_history) "
                "from pgbench_accounts"], text=True).strip().split("|")
            assert len(sums) == 4 and len(set(sums)) == 1, sums
            scores[archive].append(float(re.search(r"tps = ([\d.]+)", run)[1]))
    a, b = [statistics.mean(scores[mode]) for mode in (False, True)]
    print(f"off {a:.2f} on {b:.2f} change {(b/a-1)*100:.2f}%")


if __name__ == "__main__":
    bench()
