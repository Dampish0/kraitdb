# Contributing to rattleDB

The most useful contribution today is a statement that behaves differently from PostgreSQL. rattleDB is alpha software, and every difference that someone reports becomes a test.

## Report a difference

Open a [compatibility report](https://github.com/Dampish0/rattledb/issues/new?template=compatibility.yml) with:

- the smallest SQL that shows it, including the `CREATE TABLE`
- what rattleDB does and what PostgreSQL 17 does
- the release or commit you ran

Check the [compatibility report](docs/compat.md) first. It lists the differences we know about.

Crashes, lost data and wrong results come before everything else. Use the [bug report](https://github.com/Dampish0/rattledb/issues/new?template=bug.yml) for those. Report security problems privately, as [SECURITY.md](SECURITY.md) describes.

## Change the code

For anything larger than a small fix, open an issue first so that we can agree on the approach.

1. Set up the pinned compiler with [TOOLCHAIN.md](TOOLCHAIN.md).
2. Build and test. This also runs the proofs:

   ```sh
   bazel build //crates/...
   bazel test //crates/...
   ```

3. Add an end-to-end case in [tests/e2e](tests/e2e). Expected results are recorded from a real PostgreSQL 17 server and never edited by hand.

A change is ready when it follows these rules:

- **Proofs stay on.** No `checked=take`, no unproved targets and no `unsafe`.
- **Input can't bring down the server.** Client bytes and file contents are handled with `get`, `checked_*`, `Option` and `Result`, not with `unwrap` or indexing.
- **PostgreSQL decides what is right.** A deliberate difference is written down in `docs/` with its SQLSTATE.
- **On-disk formats are versioned.** A format change documents its layout and upgrade path in [docs/catalog.md](docs/catalog.md).
- **Documentation changes with behavior.** Update the feature guide and [docs/compat.md](docs/compat.md) in the same pull request.

By contributing, you agree to license your work under the [Apache License 2.0](LICENSE).
