"""Fixed-vs-random timing-leak test (dudect, Reparaz et al. 2016) for our own crypto.

Run from the WSL build root after building //tests/crypto:probe:

    python3 -B tests/crypto/leaks.py [N] [TARGET ...]

The probe pre-generates inputs, interleaves the two classes randomly and
times each call. This script computes Welch's t on the raw samples, on ten
upper-cropped subsets (dudect's percentile thresholds), and a second-order
test on centred squares. |t| above 4.5 suggests a leak. The "control"
target is an early-exit comparison and must be flagged, or the harness
itself is not sensitive enough to trust.
"""
import math
import os
import shutil
import struct
import subprocess
import sys

PROBE = "bazel-bin/tests/crypto/probe.verdict"
TARGETS = ["control", "equal", "tag-verify", "hmac", "aes-gcm", "chacha",
           "x25519", "ecdh", "ed25519-sign", "p256-public", "ecdsa-sign"]
THRESHOLD = 4.5


class Welch:
    __slots__ = ("n", "mean", "m2")

    def __init__(self):
        self.n = [0, 0]
        self.mean = [0.0, 0.0]
        self.m2 = [0.0, 0.0]

    def add(self, c, x):
        self.n[c] += 1
        d = x - self.mean[c]
        self.mean[c] += d / self.n[c]
        self.m2[c] += d * (x - self.mean[c])

    def t(self):
        if min(self.n) < 2:
            return 0.0
        v0 = self.m2[0] / (self.n[0] - 1)
        v1 = self.m2[1] / (self.n[1] - 1)
        den = math.sqrt(v0 / self.n[0] + v1 / self.n[1])
        return 0.0 if den == 0 else (self.mean[0] - self.mean[1]) / den


def samples(target, n):
    cmd = [PROBE, "leaks", target, str(n)]
    if shutil.which("taskset"):
        cmd = ["taskset", "-c", os.environ.get("RATTLEDB_LEAK_CPU", "3")] + cmd
    raw = subprocess.run(cmd, check=True, capture_output=True).stdout
    if len(raw) != 5 * n:
        raise SystemExit(f"{target}: expected {5 * n} bytes, got {len(raw)}")
    return [(c & 1, x) for c, x in struct.iter_unpack("<BI", raw)]


def analyse(data):
    # Crop thresholds come from the overall distribution, as in dudect.
    ordered = sorted(x for _, x in data)
    cuts = []
    for i in range(10):
        p = 1 - 0.5 ** (10 * (i + 1) / 100)
        cuts.append(ordered[min(len(ordered) - 1, int(p * len(ordered)))])
    raw = Welch()
    cropped = [Welch() for _ in cuts]
    for c, x in data:
        raw.add(c, x)
        for cut, w in zip(cuts, cropped):
            if x < cut:
                w.add(c, x)
    # Second order: centred squares on the uncropped data.
    second = Welch()
    m = raw.mean
    for c, x in data:
        d = x - m[c]
        second.add(c, d * d)
    first = max([abs(raw.t())] + [abs(w.t()) for w in cropped])
    return first, abs(second.t()), ordered[len(ordered) // 2]


def main():
    args = sys.argv[1:]
    n = int(args.pop(0)) if args and args[0].isdigit() else 1_000_000
    targets = args or TARGETS
    print(f"{'target':<14}{'samples':>10}{'median ns':>11}{'|t| 1st':>10}{'|t| 2nd':>10}  verdict")
    failed = []
    for target in targets:
        first, second, median = analyse(samples(target, n))
        leak = max(first, second) > THRESHOLD
        if target == "control":
            verdict = "detected (expected)" if leak else "NOT DETECTED: harness insensitive"
            if not leak:
                failed.append(target)
        else:
            verdict = "possible leak" if leak else "no leak found"
            if leak:
                failed.append(target)
        print(f"{target:<14}{n:>10}{median:>11}{first:>10.2f}{second:>10.2f}  {verdict}", flush=True)
    if failed:
        print("attention:", " ".join(failed))
        sys.exit(1)


if __name__ == "__main__":
    main()
