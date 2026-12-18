# Getting started

## Install

```sh
cargo install byte-baker     # installs the `bytebaker` command
```

Or download a prebuilt binary from the
[Releases](https://github.com/craftwork4498/byte-baker/releases) page. To build
from a checkout, see
[CONTRIBUTING.md](https://github.com/craftwork4498/byte-baker/blob/main/CONTRIBUTING.md).

The command is `bytebaker`. For something shorter, add an alias such as
`alias bb=bytebaker`, unless you use Babashka, which installs its own `bb`.

## A first recipe

Steps are separated by newlines or `|`. Use `-e` to give a recipe inline:

```sh
$ echo aGVsbG8gd29ybGQ= | bytebaker run -e 'from_base64 | upper'
HELLO WORLD
```

Use `-l` (`--lines`) to treat every line as a separate record:

```sh
$ printf 'one\ntwo\n' | bytebaker run -le 'sha256 | substring(end=12)'
7692c3ad3540
3fc4ccfe7458
```

Save a recipe to a file, give it a shebang line, and run it directly:

```sh
$ cat > shout.bbk <<'BB'
#!/usr/bin/env -S bytebaker run --lines
trim
where not equals("")
upper
BB
$ chmod +x shout.bbk
$ printf 'hi\n\nthere\n' | ./shout.bbk
HI
THERE
```

## Exploring operations

```sh
bytebaker ops               # every operation, by category
bytebaker ops replace       # arguments and defaults for one operation
bytebaker run --help        # all flags, with shell-equivalent examples
```

The same information is in the [operation reference](ops/index.md).

## The web UI

```sh
mise run web         # dev server with live reload
mise run web:build   # static site in crates/bb-web/dist
```

Build a recipe in the UI, then open the **Script** tab to copy it or
download it as `recipe.bbk`.
