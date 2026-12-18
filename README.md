<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/book/src/images/byte-baker-logo-dark.svg">
    <img src="docs/book/src/images/byte-baker-logo-light.svg" alt="Byte Baker" width="420">
  </picture>
</h1>

[Try it](https://craftwork4498.github.io/byte-baker/)
| [Docs](https://craftwork4498.github.io/byte-baker/book/)
| [Operations](https://craftwork4498.github.io/byte-baker/book/ops/index.html)
| [Releases](https://github.com/craftwork4498/byte-baker/releases)
| [crates.io](https://crates.io/crates/byte-baker)

A CyberChef-style data workbench in Rust. Build a recipe by drag-and-drop in a
static web app, then export it as a `.bbk` script and run it over bulk data with
the `bytebaker` CLI. Both use the same engine.

Documentation is an mdbook in `docs/book` (`mise run docs:serve`). Its operation reference is generated from the registry with `bytebaker ops --markdown`. [docs/DESIGN.md](docs/DESIGN.md) covers the architecture.

## Setup

The toolchain is managed with [mise](https://mise.jdx.dev): Rust 1.100.1 with the
wasm32 target, plus [trunk](https://trunkrs.dev).

```sh
mise install
mise run test        # all native tests
mise run lint        # fmt + clippy (native and wasm)
mise run hooks       # install git pre-commit hooks (prek): fmt, clippy, tests, docs
mise run check       # run every hook on all files
mise run web         # dev server for the UI (hot reload)
mise run web:build   # static site -> crates/bb-web/dist
mise run cli -- ops  # run the CLI via cargo
mise run docs        # build the mdbook (docs/book/book); docs:serve for live reload
cargo install --path crates/bb-cli   # install `bytebaker` from this checkout
mise run release:check   # package every crate as crates.io would
```

## CLI

`bytebaker run` takes any number of files (or stdin). It treats each file, line
(`-l`) or NUL-separated record (`-0`) as one record and streams it through the
recipe in parallel, keeping output order. That makes it a typed replacement for
many grep/sed/awk/xargs pipelines:

```sh
bytebaker run -le 'where contains("ERROR") | format("{$file}:{$line}:{}")' *.log   # grep -Hn
bytebaker run -le 'regex_extract(r"\d+")' data.txt                                 # grep -o
bytebaker run -i -le 'replace("foo", with="bar")' *.txt                            # sed -i
bytebaker run -le 'fields | format("{1} {0}")' data.txt                            # awk '{print $2,$1}'
bytebaker run -sle 'map { fields | get("2") } | sum' data.txt                      # awk sum
bytebaker run -e 'fields | frequencies | map { format("{count} {value}") }' words  # uniq -c | sort -rn
find . -type f -print0 | bytebaker run -0 -f - -e 'sha256 | format("{} {$file}")'  # xargs -0 sha256sum
bytebaker run -j8 --allow-exec -le 'exec("dig +short {}")' hosts.txt               # xargs -P8
bytebaker run examples/dns.bbk --lines domains.txt --jsonl -j 32
./examples/decode.bbk --lines data.txt         # recipes are executable scripts
bytebaker ops                # list operations;  bytebaker ops <name> to describe one
bytebaker run --help         # all flags and more examples
```

Lists print one item per line (`--json` gives JSON). `where`/`skip` drop
records. `$file`, `$name`, `$line` and `$index` are set for every record. See
[docs/DESIGN.md](docs/DESIGN.md#shell-idioms) for the full table.

## DSL at a glance

```bbk
trim
from_base64
if is_utf8 {
  try { json_parse | json_stringify(pretty=true) }
} elif (length | compare(">", 64)) {
  sha256
} else {
  to_hex(delimiter=" ")
}
where not starts_with("#")          # drop records (grep -v)
format("{$file}:{$line}: {}")       # per-record variables
lines | map { upper } | filter not equals("")
fork { branch { md5 } branch { dns_lookup(type="MX") } }
- upper   # leading "-" disables a step
```

## Layout

Published to crates.io as `byte-baker` (the `bytebaker` command), `byte-baker-core` and `byte-baker-macros`. See the [Releasing](docs/book/src/releasing.md) page.

| crate | purpose |
|-------|---------|
| `crates/bb-core` | `Value` types, op registry and ops, recipe AST, DSL parser/printer, executor (native + wasm) |
| `crates/bb-cli`  | the `bytebaker` binary; `bytebaker build` compiles a recipe into a standalone program |
| `crates/bb-macros` | `main!`/`recipe!` proc macros: recipes checked at compile time |
| `crates/bb-web`  | Leptos CSR UI, built with trunk |

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
