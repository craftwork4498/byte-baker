# AGENTS.md

Guidance for AI coding agents (and people) working on Byte Baker.

## What this project is

Byte Baker is a CyberChef-style data workbench written entirely in Rust. You
build a **recipe** (a typed pipeline of operations with `if`, `fork`, `map`,
`try` and friends) in a static web app, then run the same recipe with the
`bytebaker` CLI over files, stdin or millions of lines, on every core.

Goals, in priority order when they conflict:

1. **One engine, two hosts.** Every operation is implemented once in
   `bb-core` and behaves the same natively and in wasm. A recipe that works
   in the browser must give the same result on the command line.
2. **Recipes are text.** The `.bbk` DSL is the main format: readable,
   writable by hand, round-trippable through the web UI.
3. **Typed values.** Ops pass null, bool, int, float, text, bytes, lists
   and maps, not just bytes. Parsers return structured values.
4. **Fast and safe on bulk data.** Streaming, bounded memory, multi-core,
   output order kept. No network or program execution without an opt-in.
5. **Static, private web app.** No server; data stays in the browser unless
   a recipe makes network requests. Keep the wasm small.

`docs/DESIGN.md` is the source of truth for architecture, decisions, the
roadmap and the strategy for adding features. Read its "Roadmap" section,
including "How we add features", before adding operations: CyberChef is a
checklist, not a spec.

## Layout

| path | what |
|------|------|
| `crates/bb-core` | `Value`, operation registry and ops (`src/ops/`), recipe AST, DSL, executor, jq |
| `crates/bb-cli` | the `bytebaker` command (`run`, `check`, `ops`, `build`, `recipes`, `share`, `completions`) |
| `crates/bb-macros` | `main!`/`recipe!` proc macros used by `bytebaker build` |
| `crates/bb-web` | the Leptos (CSR) web app, built with trunk; not published |
| `docs/DESIGN.md` | architecture, decisions, roadmap, implementation status, known gaps |
| `docs/book` | the user guide (mdbook); `src/ops/` is generated and git-ignored |
| `examples/` | sample `.bbk` recipes, included in the book; their `# expect:` lines are run by the tests |
| `landing/` | the hand-written landing page |
| `scripts/` | build helpers for the site (`site-url.sh`, `sitemap.sh`) |
| `about.toml`, `about.hbs` | the accepted licences and the template for the third-party licence page (cargo-about) |
| `bench/` | benchmarks against grep/sed/awk/jq, and against CyberChef in the browser (`bench/browser`, Playwright) |

## Commands

The toolchain is managed with mise (see `mise.toml`):

```sh
mise run test        # all native tests
mise run test:wasm   # bb-core tests that also run on wasm32, in Node
mise run lint        # fmt + clippy, native and wasm (-D warnings)
mise run lint:msrv   # cargo check with the minimum Rust version (rust-version)
mise run check       # every pre-commit hook on all files
mise run web         # web app dev server
mise run web:build   # release web build (uses the wasm-release profile)
mise run licenses    # third-party licence page; fails on an unlisted licence
mise run docs        # build the book (regenerates the op reference)
mise run bench       # benchmarks
mise run bench:docs  # run them all and write docs/book/src/benchmarks.md
mise run bench:browser  # shell, CLI, web app and CyberChef on the same jobs
                        # (once first: mise run bench:browser:setup)
```

The pre-commit hooks run fmt, both clippies, a check with the minimum Rust
version, the tests and the book build.
Don't bypass them; fix what they report. Remember wasm differs: `usize` is
32 bits there, and clippy runs separately for `wasm32-unknown-unknown`.

The published crates must build with Rust 1.88 (`rust-version`, checked by
`mise run lint:msrv`, the pre-commit hooks and CI). That rules out newer
language features such as `if let` guards on match arms (Rust 1.95).

## Adding or changing an operation

1. Add an `OpDef` in the right file under `crates/bb-core/src/ops/` (or a new
   file registered in `ops/mod.rs`). The `description` becomes the op's
   reference page, so make it complete and plain: inputs, outputs, defaults,
   edge cases, and alternative search terms.
2. Follow the naming and argument conventions in DESIGN.md ("How we add
   features"): `to_x`/`from_x`, `x_encode`/`x_decode`, shared argument names
   such as `key`/`key_format`, `signature`/`signature_format`, `hash`.
3. Test with spec vectors and against a reference implementation (OpenSSL,
   gpg, Python, coreutils...), in both directions where there is an inverse.
   Put reference data in `ops/testdata/` with a note on how it was made.
   Bound recursion and allocation on hostile input.
4. Check it builds for wasm and, for a new dependency, note the change in the
   gzipped wasm size in the commit message (`mise run web:build`). Pure-Rust,
   wasm-compatible dependencies only; prefer crates already in the tree.
   A dependency under a licence `about.toml` doesn't list fails the build
   (`mise run licenses`): permissive ones can be added there after reading
   what they ask; copyleft needs the maintainer's decision first.
5. Update the docs (below).

## Keep the docs up to date

Docs are part of every change, not a follow-up. Before you finish, check:

- **`docs/DESIGN.md`**: the operation table, the CLI command list, the
  relevant design section, the **roadmap** (tick off or re-order items, add
  new ones you discover), **implementation status** (and its date), and
  **known gaps** (add any limitation you introduce; remove any you fix).
- **The book** (`docs/book/src/`): the pages your change touches, e.g.
  `cli.md` for flags and commands, `dsl.md` for language features,
  `web-ui.md` for the app, `shell-idioms.md` and `examples.md` for examples.
- **READMEs**: `README.md`, the crate READMEs and `landing/index.html` when
  user-visible features or headline numbers (such as the operation count)
  change.
- **`CONTRIBUTING.md`** and this file when workflows or layout change.
- `--help` text and error messages, which are documentation too.

If you find docs that are already out of date, fix them in a separate commit.

## Working style

- Make small, logical commits as each piece of work is done, with messages
  that explain why. Don't push, tag or release unless asked; releases go
  through `mise run tag` (see `docs/book/src/releasing.md`).
- Verify before claiming: run the tests, and for behaviour you can only see
  end to end (CLI flags, the web app, wasm), run it. Say what you couldn't
  verify.
- Keep behaviour identical between CLI and web. If something must differ
  (CORS, `exec`), document it.
- Security defaults: no network without the user's recipe asking for it,
  `exec` only with `--allow-exec`, data never pasted into shell commands,
  secrets never printed by parsers, constant-time comparisons for MACs.
- Write docs and messages in plain British English (optimise, colour,
  favourite, armour), short sentences, concrete examples.
- Don't add dependencies, profiles or tooling casually; each one costs build
  time and, for `bb-core`, wasm size.
