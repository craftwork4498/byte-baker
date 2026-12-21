# Standalone programs with `bytebaker build`

`bytebaker build` compiles a recipe into a program of its own. Use it to hand someone
a tool without asking them to install `bytebaker`, or to pin a recipe so that nobody
can edit it.

```sh
bytebaker build examples/passcheck.bbk          # writes ./passcheck
./passcheck -j 16 wordlist.txt
```

The program:

- takes the same flags as `bytebaker run`, and every positional argument is an input
  file (`-` or no arguments means stdin). `-e` is not available.
- uses the flags on the recipe's `#!/usr/bin/env -S bytebaker run ...` line as
  defaults. A flag you pass yourself takes precedence, so
  `./passcheck -j 4` overrides the recipe's `-j 20`.
- shows the recipe's header comment (the `#` lines after the shebang) in
  `--help`.
- prints the recipe it was built from with `--print-recipe`.
- uses the recipe's `# var name=value` header lines as variable defaults
  (`-v` overrides them).

It doesn't run faster than `bytebaker run recipe.bbk`. Both use the same compiled
plan, and the recipe is parsed in microseconds either way.

## Requirements and options

`bytebaker build` needs a Rust toolchain (`cargo`). It builds against the Byte Baker
checkout that `bytebaker` was built from. If `bytebaker` was installed from crates.io, there's
no checkout, so it uses the published crates at exactly the same version
(downloading them on the first build). Point it at a checkout with
`--source DIR` or the `BB_SOURCE` environment variable.

| Flag | Meaning |
|------|---------|
| `-o, --output PATH` | where to write the program (default: the recipe's file name, in the current directory) |
| `--source DIR` | Byte Baker source tree to build against |
| `--debug` | skip optimisation: much faster to compile, slower to run |
| `-q, --quiet` | only show cargo's errors |

The first build compiles all dependencies, which takes about a minute.
`bytebaker build` keeps its generated projects and build output in
`~/.cache/byte-baker` (or `$XDG_CACHE_HOME/byte-baker`), so later builds only
compile and link the recipe (around 20 seconds in release mode, mostly link-time
optimisation). Release programs are stripped and use LTO. Expect a size of
about 8 MB.

## Errors

`bytebaker build` checks the recipe before calling cargo, so a mistake is reported
in the usual format:

```text
bytebaker: bad.bbk:2:3: unknown operation `no_such_op`
```

## Using the macros directly

`bytebaker build` is a thin wrapper around the `bb-macros` crate, which you can use
in your own cargo project. The macros read and parse the recipe at compile
time, so a broken recipe is a compile error that points at the recipe's line
and column, and editing the recipe triggers a rebuild. Paths are relative to
the crate's `Cargo.toml`.

```toml
[dependencies]
byte-baker = "0.3"          # imported as bb_cli; needed by main!
byte-baker-core = "0.3"     # imported as bb_core; needed by recipe!
byte-baker-macros = "0.3"   # imported as bb_macros
```

```rust,ignore
// src/main.rs: a complete program
bb_macros::main!("recipes/passcheck.bbk");
```

```rust,ignore
// A recipe as a value, to run with bb_core
let recipe: bb_core::Recipe = bb_macros::recipe!("recipes/decode.bbk");
let out = bb_core::run(&recipe, input, &bb_core::Ctx::new(false)).await;
```
