# Standalone programs with `bb build`

`bb build` compiles a recipe into a program of its own. Use it to hand someone
a tool without asking them to install `bb`, or to pin a recipe so that nobody
can edit it.

```sh
bb build examples/passcheck.bb          # writes ./passcheck
./passcheck -j 16 wordlist.txt
```

The program:

- takes the same flags as `bb run`, and every positional argument is an input
  file (`-` or no arguments means stdin). `-e` is not available.
- uses the flags on the recipe's `#!/usr/bin/env -S bb run ...` line as
  defaults. A flag you pass yourself takes precedence, so
  `./passcheck -j 4` overrides the recipe's `-j 20`.
- shows the recipe's header comment (the `#` lines after the shebang) in
  `--help`.
- prints the recipe it was built from with `--print-recipe`.

It doesn't run faster than `bb run recipe.bb`. Both use the same compiled
plan, and the recipe is parsed in microseconds either way.

## Requirements and options

`bb build` needs a Rust toolchain (`cargo`) and the Byte Baker source tree.
By default it uses the checkout that `bb` was built from. Point it elsewhere
with `--source DIR` or the `BB_SOURCE` environment variable.

| Flag | Meaning |
|------|---------|
| `-o, --output PATH` | where to write the program (default: the recipe's file name, in the current directory) |
| `--source DIR` | Byte Baker source tree to build against |
| `--debug` | skip optimisation: much faster to compile, slower to run |
| `-q, --quiet` | only show cargo's errors |

The first build compiles all dependencies, which takes about a minute.
`bb build` keeps its generated projects and build output in
`~/.cache/byte-baker` (or `$XDG_CACHE_HOME/byte-baker`), so later builds only
compile and link the recipe (around 20 seconds in release mode, mostly link-time
optimisation). Release programs are stripped and use LTO. Expect a size of
about 8 MB.

## Errors

`bb build` checks the recipe before calling cargo, so a mistake is reported
in the usual format:

```text
bb: bad.bb:2:3: unknown operation `no_such_op`
```

## Using the macros directly

`bb build` is a thin wrapper around the `bb-macros` crate, which you can use
in your own cargo project. The macros read and parse the recipe at compile
time, so a broken recipe is a compile error that points at the recipe's line
and column, and editing the recipe triggers a rebuild. Paths are relative to
the crate's `Cargo.toml`.

```rust,ignore
// src/main.rs — a complete program (depends on bb-cli and bb-macros)
bb_macros::main!("recipes/passcheck.bb");
```

```rust,ignore
// A recipe as a value, to run with bb_core (depends on bb-core and bb-macros)
let recipe: bb_core::Recipe = bb_macros::recipe!("recipes/decode.bb");
let out = bb_core::run(&recipe, input, &bb_core::Ctx::new(false)).await;
```
