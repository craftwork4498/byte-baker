<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/craftwork4498/byte-baker/main/docs/book/src/images/byte-baker-logo-dark.svg">
  <img src="https://raw.githubusercontent.com/craftwork4498/byte-baker/main/docs/book/src/images/byte-baker-logo-light.svg" alt="Byte Baker" width="320">
</picture>

# byte-baker

`bb` runs [Byte Baker](https://github.com/craftwork4498/byte-baker) recipes
over files and stdin. Byte Baker is a CyberChef-style data workbench: you build
a recipe of typed steps, such as `from_base64`, `sha256`, `jq`, `dns_lookup`
or `regex_extract`, with branching. You can build it by dragging steps in the
[web UI](https://craftwork4498.github.io/byte-baker/) or write it as text,
then run it over bulk data with `bb`.

```sh
cargo install byte-baker
```

## Examples

```sh
# Decode, then upper-case
echo aGVsbG8= | bb run -e 'from_base64 | upper'

# grep -n, with typed steps: one record per line, keep matches, add file:line
bb run -l -e 'where contains("ERROR") | format("{$file}:{$line}: {}")' *.log

# jq over JSON Lines
bb run -l -e 'where jq(r#".level == "error""#) | jq(".msg")' app.jsonl

# Edit files in place, like sed -i (files with any error are left untouched)
bb run -i -l -e 'replace(r"\s+$", with="")' src/*.txt

# CPU-bound recipes use every core (-t 1 for one thread); output stays in order
bb run -l -e 'hash(algorithm="sha3-256")' wordlist.txt

# Run a recipe file; 20 records at a time for network-bound steps
bb run -j 20 -l examples/dns.bb domains.txt

# Compile a recipe into a standalone program (needs a Rust toolchain)
bb build passcheck.bb && ./passcheck wordlist.txt
```

Other commands: `bb check` validates and formats recipes, and `bb ops` lists
the operations.

## Documentation

The [Byte Baker book](https://craftwork4498.github.io/byte-baker/book/) covers
the recipe language, the CLI, translations of grep/sed/awk/xargs idioms, jq
filters and the full operation reference.

## Features

- `mimalloc` (default): use mimalloc as the global allocator. It makes
  multi-threaded runs several times faster than glibc's malloc. Without it
  (`--no-default-features`) `bb` uses the system allocator. Programs from
  `bb build` get the same allocator, because the library crate sets it.

## Safety

- `exec` runs programs only with `--allow-exec`, and never pastes data into a
  shell command.
- `--no-net` disables DNS and HTTP. Use it when running a recipe you didn't
  write.

## License

MIT or Apache-2.0, at your option.
