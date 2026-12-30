<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/book/src/images/byte-baker-logo-dark.svg">
    <img src="docs/book/src/images/byte-baker-logo-light.svg" alt="Byte Baker" width="420">
  </picture>
</h1>

[Website](https://craftwork4498.github.io/byte-baker/)
| [Try it](https://craftwork4498.github.io/byte-baker/app/)
| [Docs](https://craftwork4498.github.io/byte-baker/book/)
| [Operations](https://craftwork4498.github.io/byte-baker/book/ops/index.html)
| [Releases](https://github.com/craftwork4498/byte-baker/releases)
| [crates.io](https://crates.io/crates/byte-baker)

**Build a recipe visually, then run the same recipe over millions of lines.**

Byte Baker is a CyberChef-style data workbench in Rust. In the
[web app](https://craftwork4498.github.io/byte-baker/app/), drag typed steps such as
`from_base64`, `regex_extract`, `jq`, `sha256` or `x509_parse` into a recipe,
with branches and loops, and see each step's result as you go. Then export the
recipe as a `.bbk` script and run it with the `bytebaker` CLI over files and
stdin, on every core. Both use the same engine, so what you saw in the browser
is what you get on 10 GB of logs. There are
[250+ operations](https://craftwork4498.github.io/byte-baker/book/ops/index.html)
for encodings, hashing, crypto, compression, JSON, YAML, CSV, CBOR, BSON, email, text and networking.

<p align="center">
  <img src="docs/book/src/images/screenshot.png" alt="The web app: a recipe that keeps non-2xx requests from an access log and URL-decodes them, with each step's result shown under it" width="900">
</p>

## Install

```sh
cargo install byte-baker      # installs the `bytebaker` command
```

Prebuilt binaries are on the [Releases](https://github.com/craftwork4498/byte-baker/releases) page.
The web app needs no install: it runs entirely in your browser, and your data stays there unless a recipe uses network steps.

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
bytebaker run @decode data.txt  # a saved recipe (bytebaker recipes lists them)
bytebaker check --test examples/*.bbk  # run the `# expect: INPUT => OUTPUT` lines in recipes
bytebaker share @decode         # print a link that opens it in the web app
./examples/decode.bbk --lines data.txt         # recipes are executable scripts
bytebaker ops                # list operations;  bytebaker ops <name> to describe one
bytebaker run --help         # all flags and more examples
```

Lists print one item per line (`--json` gives JSON). `where`/`skip` drop
records. `$file`, `$name`, `$line` and `$index` are set for every record. See
the [shell idioms](https://craftwork4498.github.io/byte-baker/book/shell-idioms.html) page for the full table.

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

## Crates

| crate | | purpose |
|-------|-|---------|
| [`byte-baker`](https://crates.io/crates/byte-baker) | [docs.rs](https://docs.rs/byte-baker) | the `bytebaker` command; `bytebaker build` compiles a recipe into a standalone program |
| [`byte-baker-core`](https://crates.io/crates/byte-baker-core) | [docs.rs](https://docs.rs/byte-baker-core) | `Value` types, operations, recipe AST, DSL parser and printer, executor (native and wasm) |
| [`byte-baker-macros`](https://crates.io/crates/byte-baker-macros) | [docs.rs](https://docs.rs/byte-baker-macros) | `main!`/`recipe!`: recipes checked at compile time |

The web app (`crates/bb-web`, Leptos, built with trunk) isn't published as a crate.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the toolchain setup, tests and hooks,
and [docs/DESIGN.md](docs/DESIGN.md) for the architecture.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

The web app and the release archives include the licences of the third-party
crates Byte Baker is built from (`licenses.html` in the app,
`THIRD-PARTY-LICENSES.html` in the archives; `mise run licenses` writes them).
