# Getting started

## Install

The repository uses [mise](https://mise.jdx.dev) to pin the toolchain (Rust
with the wasm target, trunk and mdbook):

```sh
mise install
cargo install --path crates/bb-cli     # installs `bb`
```

## A first recipe

Steps are separated by newlines or `|`. Use `-e` to give a recipe inline:

```sh
$ echo aGVsbG8gd29ybGQ= | bb run -e 'from_base64 | upper'
HELLO WORLD
```

Use `-l` (`--lines`) to treat every line as a separate record:

```sh
$ printf 'one\ntwo\n' | bb run -le 'sha256 | substring(end=12)'
7692c3ad3540
3fc4ccfe7458
```

Save a recipe to a file, give it a shebang line, and run it directly:

```sh
$ cat > shout.bb <<'BB'
#!/usr/bin/env -S bb run --lines
trim
where not equals("")
upper
BB
$ chmod +x shout.bb
$ printf 'hi\n\nthere\n' | ./shout.bb
HI
THERE
```

## Exploring operations

```sh
bb ops               # every operation, by category
bb ops replace       # arguments and defaults for one operation
bb run --help        # all flags, with shell-equivalent examples
```

The same information is in the [operation reference](ops/index.md).

## The web UI

```sh
mise run web         # dev server with live reload
mise run web:build   # static site in crates/bb-web/dist
```

Build a recipe in the UI, then open the **Script** tab to copy it or
download it as `recipe.bb`.
