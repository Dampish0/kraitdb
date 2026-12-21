#!/bin/bash
# Sets up the Rattle toolchain that rattleDB builds with, beside this checkout:
#
#   ../rattle             upstream anthropics/rattle at the pinned commit
#   ../rattle/rattle/build/rattle   the compiler, checked against the pinned SHA-256
#
# Usage: tools/setup-toolchain.sh [PATH-TO-RATTLE-COMPILER]
#
# The compiler can come from your own ./bootstrap.sh of the pinned commit, or from any other
# source: it is only accepted if its SHA-256 matches. TOOLCHAIN.md explains where the hash comes from.
set -euo pipefail

commit=3237c1496bb7566637d2bacf51c67d8c984d4e56
compiler_sha256=f33002fbf311d44a0c1d4df229dbcbed5bdb06e401a992fb12f615fdc35747e0

here=$(cd "$(dirname "$0")/.." && pwd)
upstream=$(dirname "$here")/rattle

die() {
  printf 'setup-toolchain: %s\n' "$*" >&2
  exit 1
}

[ "$(uname -s)-$(uname -m)" = Linux-x86_64 ] || die "Rattle runs only on x86-64 Linux (use WSL or a container)"
grep -qw avx2 /proc/cpuinfo || die "Rattle needs a processor with AVX2"
command -v bazel > /dev/null || die "install Bazelisk as 'bazel' first: https://bazel.build/install/bazelisk"

if [ ! -d "$upstream/.git" ]; then
  echo "Cloning anthropics/rattle into $upstream"
  git clone --filter=blob:none --no-checkout https://github.com/anthropics/rattle "$upstream"
fi
git -C "$upstream" fetch --quiet origin "$commit" 2> /dev/null || true
git -C "$upstream" checkout --quiet "$commit"
[ "$(git -C "$upstream" rev-parse HEAD)" = "$commit" ] || die "$upstream is not at $commit"
[ -z "$(git -C "$upstream" status --porcelain --untracked-files=no)" ] || die "$upstream has local changes"
echo "upstream: $commit"

target=$upstream/rattle/build/rattle
source=${1:-}
if [ -z "$source" ]; then
  if [ -f "$target" ]; then
    source=$target
  elif [ -f "$HOME/.rattle/bin/rattle" ]; then
    source=$HOME/.rattle/bin/rattle
  else
    die "give the path to a Rattle compiler for $commit (see TOOLCHAIN.md)"
  fi
fi

found=$(sha256sum "$source" | cut -d ' ' -f 1)
[ "$found" = "$compiler_sha256" ] || die "$source has SHA-256 $found, not $compiler_sha256"
if [ "$source" != "$target" ]; then
  mkdir -p "$(dirname "$target")"
  cp "$source" "$target"
  chmod 755 "$target"
fi
echo "compiler: $target (sha256 matches)"

# rattleDB checks the logic's and the library's proofs itself, and takes no recorded results.
if [ -e "$upstream/rattle/build/checked" ]; then
  echo "warning: $upstream/rattle/build/checked holds recorded proof results; rattleDB's builds don't use them" >&2
fi
if grep -qs 'checked=take' "$here/user.bazelrc"; then
  die "user.bazelrc takes recorded proof results (checked=take); remove that line"
fi

echo "Ready. Try: bazel build //crates/... && bazel test //crates/..."
