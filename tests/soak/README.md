# Soak runs

`soak.py` runs the crash, index and replication harnesses for hours with fresh
seeds, in parallel. Use it on spare machines (for example a Colab VM) to find
rare failures. Do not use soak machines for performance numbers.

Build a bundle from the WSL build tree:

    bash tests/soak/bundle.sh /tmp/krait-soak.tar.gz

The bundle holds the static `kraitd` binary at its Bazel path and the `tests`
tree, so it runs on any x86-64 Linux with Python 3.10 or newer and no other
dependencies:

    tar xzf krait-soak.tar.gz && cd krait-soak
    python3 -B tests/soak/soak.py --hours 6 --workers 4 --out results

Every run appends a line to `results/results.jsonl`. A failing run also leaves
a tarball with the harness output, server logs and data directory. Replay it
with the recorded seed and binary hash:

    KRAIT_SEED=<seed> KRAIT_PORT=<port> TEST_TMPDIR=/tmp python3 -B tests/<script> <args>

`KRAIT_SEED` fixes the random choices in `crash/server.py`, `crash/indexes.py`
and `replication/run.py`. Timing still varies between runs, so a crash race may
need several replays.

Workers use ports from `--base-port` (default 20000), 20 per worker. Keep them
below the kernel's ephemeral range (`/proc/sys/net/ipv4/ip_local_port_range`,
usually 32768-60999). Inside it, an outgoing client connection can take a
server's port just before the server binds, and the run fails with "Address
already in use"; that is a harness collision, not a Krait failure.
