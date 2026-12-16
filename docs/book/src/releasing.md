# Releasing

Three crates are published to crates.io, always together and at the same
version. The directory names differ from the package names because `bb-cli`
was already taken. Code still uses the `bb_*` library names.

| Directory | Package on crates.io | Library name |
|-----------|----------------------|--------------|
| `crates/bb-core` | `byte-baker-core` | `bb_core` |
| `crates/bb-cli` | `byte-baker` (installs the `bb` command) | `bb_cli` |
| `crates/bb-macros` | `byte-baker-macros` | `bb_macros` |
| `crates/bb-web` | not published | |

The crates depend on each other at exactly the same version (`=0.1.0`), so a
`byte-baker` release always uses the `byte-baker-core` from the same release.

## Making a release

1. Bump `version` in `[workspace.package]` in the root `Cargo.toml`, and the
   `=x.y.z` on the `bb-core` line in `[workspace.dependencies]` to match. The
   test suite fails if they differ.
2. If a dependency upgrade or new code needs a newer Rust, raise
   `rust-version` in `[workspace.package]` too. The CI job "Minimum Rust
   version" builds with exactly that version.
3. Run `mise run release:check`. It packages each crate and builds it from the
   packaged files, exactly as crates.io would.
4. Commit, then tag and push:

   ```sh
   git tag v0.2.0
   git push origin main v0.2.0
   ```

The `Release` workflow (`.github/workflows/release.yml`) then:

1. checks that the tag matches the version, runs lint and tests, and does a
   publishing dry run
2. publishes all three crates with `cargo publish --workspace`, which publishes
   them in dependency order
3. creates a GitHub release with a Linux `bb` binary attached

Versions on crates.io are permanent. A broken release can be *yanked*
(`cargo yank --version 0.2.0 byte-baker`), which stops new projects picking it
up, but it can't be replaced. Fix it and release the next version.

## One-time setup

The workflow uses crates.io
[Trusted Publishing](https://crates.io/docs/trusted-publishing): GitHub proves
which repository and workflow is running, and crates.io issues a short-lived
token. There's no API token stored in GitHub. It can only be configured for
crates that already exist, so the first release is published by hand:

1. Create an API token at <https://crates.io/settings/tokens>, then run
   `cargo login` and `cargo publish --workspace` from a clean checkout at
   the release commit.
2. On crates.io, for each of the three crates, open **Settings → Trusted
   Publishing** and add a GitHub publisher with:
   - owner `craftwork4498` and repository `byte-baker`
   - workflow `release.yml`
   - environment `release`
3. In the GitHub repository, create an environment named `release`
   (**Settings → Environments**). To make every publish wait for your approval,
   add yourself as a required reviewer.
4. Optionally, delete the API token from step 1.

## `bb build` and published crates

`bb build` compiles recipes against the bb source tree it was built from. When
`bb` was installed from crates.io there is no source tree, so it uses the
published `byte-baker` and `byte-baker-macros` crates at exactly its own
version instead. `--source DIR` or `BB_SOURCE` points it at a checkout.
