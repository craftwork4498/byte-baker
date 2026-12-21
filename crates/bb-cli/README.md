<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/craftwork4498/byte-baker/main/docs/book/src/images/byte-baker-logo-dark.svg">
  <img src="https://raw.githubusercontent.com/craftwork4498/byte-baker/main/docs/book/src/images/byte-baker-logo-light.svg" alt="Byte Baker" width="320">
</picture>

# byte-baker

`bytebaker` runs [Byte Baker](https://github.com/craftwork4498/byte-baker) recipes
over files and stdin. Byte Baker is a CyberChef-style data workbench: you build
a recipe of typed steps, such as `from_base64`, `sha256`, `jq`, `dns_lookup`
or `regex_extract`, with branching. You can build it by dragging steps in the
[web UI](https://craftwork4498.github.io/byte-baker/app/) or write it as text,
then run it over bulk data with `bytebaker`.

```sh
cargo install byte-baker
```

## Examples

```sh
# Decode, then upper-case
echo aGVsbG8= | bytebaker run -e 'from_base64 | upper'

# grep -n, with typed steps: one record per line, keep matches, add file:line
bytebaker run -l -e 'where contains("ERROR") | format("{$file}:{$line}: {}")' *.log

# jq over JSON Lines
bytebaker run -l -e 'where jq(r#".level == "error""#) | jq(".msg")' app.jsonl

# Edit files in place, like sed -i (files with any error are left untouched)
bytebaker run -i -l -e 'replace(r"\s+$", with="")' src/*.txt

# CPU-bound recipes use every core (-t 1 for one thread); output stays in order
bytebaker run -l -e 'hash(algorithm="sha3-256")' wordlist.txt

# Run a recipe file; 20 records at a time for network-bound steps
bytebaker run -j 20 -l examples/dns.bbk domains.txt

# Compile a recipe into a standalone program (needs a Rust toolchain)
bytebaker build passcheck.bbk && ./passcheck wordlist.txt
```

Other commands: `bytebaker check` validates and formats recipes and runs their
tests (`# expect: INPUT => OUTPUT` lines), `bytebaker ops` lists the operations, and `bytebaker recipes` lists saved recipes (`.bbk` files in
`~/.config/byte-baker/recipes`, run with `bytebaker run @name`). `bytebaker share`
prints a link that opens a recipe in the web app.

## Documentation

The [Byte Baker book](https://craftwork4498.github.io/byte-baker/book/) covers
the recipe language, the CLI, translations of grep/sed/awk/xargs idioms, jq
filters and the full operation reference.

## Features

- `mimalloc` (default): use mimalloc as the global allocator. It makes
  multi-threaded runs several times faster than glibc's malloc. Without it
  (`--no-default-features`) `bytebaker` uses the system allocator. Programs from
  `bytebaker build` get the same allocator, because the library crate sets it.

## Safety

- `exec` runs programs only with `--allow-exec`, and never pastes data into a
  shell command.
- `--no-net` disables DNS and HTTP. Use it when running a recipe you didn't
  write.

## License

MIT or Apache-2.0, at your option.
