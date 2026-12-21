# byte-baker-macros

Compile [Byte Baker](https://github.com/craftwork4498/byte-baker) recipes into
Rust programs. The recipe file is read and parsed **at compile time**:

- a mistake in the recipe is a compile error that points at the recipe's line
  and column
- editing the recipe triggers a rebuild

Paths are relative to your crate's `Cargo.toml`.

```toml
[dependencies]
byte-baker = "0.3"          # imported as bb_cli; needed by main!
byte-baker-core = "0.3"     # imported as bb_core; needed by recipe!
byte-baker-macros = "0.3"   # imported as bb_macros
```

## `main!`: a standalone program

```rust,ignore
// src/main.rs
bb_macros::main!("recipes/passcheck.bbk");
```

The program takes the same flags as `bytebaker run` (every positional argument is an
input file), uses the flags on the recipe's `#!/usr/bin/env -S bytebaker run ...`
line as defaults, and shows the recipe's header comment in `--help`.

`bytebaker build recipe.bbk` does all of this for you: it generates the project,
builds it and copies out the binary.

## `recipe!`: a recipe as a value

```rust,ignore
let recipe: bb_core::Recipe = bb_macros::recipe!("recipes/decode.bbk");
```

## Documentation

[Standalone programs](https://craftwork4498.github.io/byte-baker/book/build.html)
in the Byte Baker book.

## License

MIT or Apache-2.0, at your option.
