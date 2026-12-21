#!/bin/bash
# From the WSL build tree after a build: bash tests/soak/bundle.sh OUT.tar.gz
set -eu
out=$(realpath -m "${1:?usage: bundle.sh OUT.tar.gz}")
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
dst="$stage/rattledb-soak"
mkdir -p "$dst/bazel-bin/crates/rattled"
cp -L bazel-bin/crates/rattled/rattled "$dst/bazel-bin/crates/rattled/"
tar cf - --exclude=__pycache__ --exclude=regress tests | tar xf - -C "$dst"
git rev-parse HEAD > "$dst/COMMIT" 2>/dev/null || true
sha256sum "$dst/bazel-bin/crates/rattled/rattled" | cut -d' ' -f1 > "$dst/RATTLED.sha256"
tar czf "$out" -C "$stage" rattledb-soak
echo "$out $(cut -c1-16 "$dst/RATTLED.sha256")"
