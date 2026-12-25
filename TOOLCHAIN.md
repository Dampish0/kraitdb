# Toolchain

rattleDB builds with [Rattle](https://github.com/anthropics/rattle) at one pinned commit:

| | |
|---|---|
| Upstream commit | `3237c1496bb7566637d2bacf51c67d8c984d4e56` |
| Compiler (`build/rattle`) SHA-256 | `f33002fbf311d44a0c1d4df229dbcbed5bdb06e401a992fb12f615fdc35747e0` |
| Bazel | 9.3.1, through [Bazelisk](https://bazel.build/install/bazelisk) |
| Platform | x86-64 Linux with AVX2 (WSL 2 works) |

## Layout

Rattle isn't in a Bazel registry, and its checkout links to sibling folders, so rattleDB expects it beside this repository:

```
src/
  rattle/      anthropics/rattle at the commit above, with the compiler in rattle/build/rattle
  rattledb/     this repository
```

`MODULE.bazel` points at `../rattle/rattle`.

## Getting the compiler

Upstream publishes no binaries. Its bootstrap is reproducible, so a compiler built from the pinned commit anywhere has the hash above. Several people have reported that same hash independently, in [anthropics/rattle#13](https://github.com/anthropics/rattle/issues/13).

Either:

1. **Build it**: run upstream's `./bootstrap.sh` at the pinned commit (4–6 hours on 12 cores, 32 GiB of memory). Or,
2. **Use someone else's build** of that commit, from any source, and let the hash decide. The setup script below refuses every other file. We don't know of a public download at the moment: the community release that this page used to name is gone.

Then run, from this repository:

```sh
tools/setup-toolchain.sh /path/to/rattle
```

It clones upstream beside this checkout if needed, checks out the pinned commit, refuses a compiler whose SHA-256 doesn't match, and copies it into place.

## Proofs are checked locally

rattleDB never uses recorded proof results (Bazel's `--define checked=take`, or the `checked.tar.gz` that some community archives ship). Upstream warns not to trust such caches from others. The first build in a fresh checkout checks the logic's and the standard library's proofs, which takes about 6–8 minutes on 14 cores. After that, Bazel's cache makes rebuilds incremental.

## Memory

Proving runs up to 12 AnTT jobs at once. With about 30 GiB available it warns that "memory is short" and runs fewer jobs at once, which is slower but harmless. On WSL, raising `memory=` under `[wsl2]` in `%USERPROFILE%\.wslconfig` helps.

## Moving to a newer Rattle

Upstream describes Rattle as a research preview that is not maintained, so changes are rare. Moving to another commit means updating the commit and the hash here, in `tools/setup-toolchain.sh`, and in `docs/DESIGN.md`, and then re-proving everything.
