#!/bin/bash
# From the WSL build tree after a build: bash tests/soak/bundle.sh OUT.tar.gz
set -eu
out=$(realpath -m "${1:?usage: bundle.sh OUT.tar.gz}")
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
dst="$stage/krait-soak"
mkdir -p "$dst/bazel-bin/crates/kraitd"
cp -L bazel-bin/crates/kraitd/kraitd "$dst/bazel-bin/crates/kraitd/"
tar cf - --exclude=__pycache__ --exclude=regress tests | tar xf - -C "$dst"
git rev-parse HEAD > "$dst/COMMIT" 2>/dev/null || true
sha256sum "$dst/bazel-bin/crates/kraitd/kraitd" | cut -d' ' -f1 > "$dst/KRAITD.sha256"
tar czf "$out" -C "$stage" krait-soak
echo "$out $(cut -c1-16 "$dst/KRAITD.sha256")"
