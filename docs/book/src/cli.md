# Running recipes with `bytebaker`

```text
bytebaker run RECIPE [INPUT...]      # RECIPE is a .bbk file; INPUTs are files, `-` is stdin
bytebaker run @NAME [INPUT...]       # a saved recipe (see "Saved recipes" below)
bytebaker run -e 'DSL' [INPUT...]    # inline recipe
bytebaker check RECIPE... [--fmt|-w] # validate, print or rewrite in canonical form
bytebaker check --test RECIPE...     # run the tests written in the recipes
bytebaker ops [NAME] [--json]        # list / describe operations
bytebaker ops --markdown DIR         # write the operation reference used by these docs
bytebaker recipes [NAME]             # list or print saved recipes; --import to add them
bytebaker share RECIPE               # print a link that opens the recipe in the web app
bytebaker build RECIPE               # compile into a standalone program
bytebaker completions SHELL          # print shell completions (bash, zsh, fish, elvish, powershell)
```

## Shell completions

`bytebaker completions SHELL` prints a completion script for bash, zsh,
fish, elvish or PowerShell. For example:

```sh
bytebaker completions bash > ~/.local/share/bash-completion/completions/bytebaker
bytebaker completions zsh > "${fpath[1]}/_bytebaker"
bytebaker completions fish > ~/.config/fish/completions/bytebaker.fish
```

They complete commands and flags. In bash, zsh and fish they also complete
saved recipe names after `run`, `check` and `share`: type `@` and press Tab.
The names are read when you press Tab (from `bytebaker recipes --names`), so
new recipes complete without regenerating the script. Elvish and PowerShell
don't complete names.

## Records

`bytebaker run` streams **records** through the recipe:

| Mode | A record is |
|------|-------------|
| default | a whole file (as bytes) |
| `-l`, `--lines` | one line (text, or bytes if it isn't valid UTF-8) |
| `-0`, `--null` | one NUL-separated item |
| `-s`, `--slurp` | everything: one list of all lines or files, run once |

To aggregate, prefer a **`collect`** step over `--slurp`. Records run the steps
before `collect`, in parallel, and the steps after it run once on the list of
their results, like awk's `END` block:

```sh
# awk '{s[$9] += $10} END {for (k in s) print k, s[k]}' access.log
bytebaker run -l -e 'fields | slice(8, 10) | collect
  | aggregate(by="0", value="1", using="sum")
  | map { format("{key} {value}") }' access.log
```

`--slurp` reads the whole input into memory before the recipe starts, and its
`map` steps run on one core. With `collect`, only each record's result is kept.

Records are read lazily, and output always keeps the input order. Memory
stays bounded however big the input is (except for what `--slurp` and
`collect` gather).

- Recipes made only of synchronous operations (everything except network
  operations and `exec`) **use every CPU core**. One thread reads records
  in batches, worker threads run the recipe, and the results are written in
  order. `-t N` sets the number of worker threads (default: one per CPU;
  `-t 1` runs everything on one thread).
- Recipes with network or `exec` steps spend their time waiting, not
  computing. They run up to `-j` records at a time (default 8) on one thread,
  and a `map` over such steps runs up to `-j` items at a time.
- Recipes with **stateful** operations (`acc_add`, `acc_get`, `acc_set`,
  `between`, `changed`, `first_time`, `once`: see the State category) carry
  values from one record to the next, so their records run one at a time,
  in input order, whatever `-t` and `-j` say. The state is also visible to
  the steps after `collect`.

Batching doesn't delay a slow stream: a record is handed on as soon as the
input pauses, so `tail -f log | bytebaker run --line-buffered -l ...` prints each
line as it arrives.

## Output

- Text and bytes are written raw.
- A **list prints one item per line**, so `regex_extract` acts like `grep -o`.
- Maps and numbers print as compact JSON. `--json` prints every output as
  JSON; `--jsonl` adds `source`, `line` and `input` to each record.
- In JSON, bytes that are valid UTF-8 are written as a string. Other bytes
  are written as `{"bytes": "<base64>"}`, so `printf ff | bytebaker run
  --json -e from_hex` prints `{"bytes":"/w=="}` and can't be mistaken for
  the text `"ff"`. `json_stringify` and `jq` use the same rule.
- A record dropped by `where`/`skip` prints nothing.

## Flags

{{#include ../../DESIGN.md:cli_flags}}

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | success (closing stdout early, e.g. with `\| head`, also counts as success) |
| 1 | an error stopped the run (bad recipe, unreadable input, a failing record without `-k`) |
| 2 | with `-k`, at least one record failed |

## Safety

- **`--in-place`** writes each file atomically, so you get the old or the new
  version, never half of each. A file with any failing record is left
  untouched. Add `--backup .bak` to keep the original.
- **`exec`** runs programs only if you pass `--allow-exec`. Even then, data
  is passed as separate arguments (or as `$1` with `shell=true`), never pasted
  into a shell command, so input data can't inject commands.
- **`--no-net`** disables `dns_lookup` and `http_*`. Use it when running a
  recipe you didn't write.

## Saved recipes

Keep recipes you use often as `.bbk` files in `~/.config/byte-baker/recipes/`
(or `$XDG_CONFIG_HOME/byte-baker/recipes`, or set `BYTEBAKER_RECIPES`) and
run them by name:

```sh
bytebaker recipes                 # list them
bytebaker run @decode input.txt   # run decode.bbk
bytebaker recipes decode          # print it
bytebaker recipes --names         # just the names, one per line
```

Flags on a saved recipe's `#!/usr/bin/env -S bytebaker run ...` line (such as
`--lines`) apply when you run it by name, and `# var name=value` header lines
set default variables. Your own flags and `-v` override both.

Recipes downloaded from the web UI's **Saved** tab work as they are. To
bring over a whole library, use **Export all** in the web UI, then:

```sh
bytebaker recipes --import ~/Downloads/byte-baker-recipes.json
```

`--import` also takes `.bbk` files. It never overwrites a different recipe
with the same name unless you add `--force`.

## Testing recipes

Write tests in the comments at the top of a recipe, one per line, as
`# expect: INPUT => OUTPUT`:

```bbk
#!/usr/bin/env -S bytebaker run --lines
# Decode base64 lines, skipping blank ones.
# expect: aGk= => HI
# expect: "aGk=\naGV5" => "HI\nHEY"
# expect: "" =>
where length
from_base64
upper
```

```console
$ bytebaker check --test decode-lines.bbk
decode-lines.bbk: 3 of 3 tests passed
```

- Each side is taken as it stands, without the spaces around it. For line
  breaks, outer spaces or a ` => ` in the input, write a string in quotes as
  you would in a recipe (`"a\nb"`, `r"\d"`). To expect output that itself
  starts with a quote, put it in a string too: `"\"hi\""`.
- Nothing after `=>` means the recipe prints nothing, because `where` or
  `skip` dropped the record.
- The input is run as `bytebaker run` would run it from stdin, with the flags
  on the `#!` line and the variables from `# var` lines. A line break at the
  end of the output doesn't matter.
- An error in a record fails the test. To test for one, handle it in the
  recipe with `try { ... } catch { ... }`.
- Inputs and outputs are text. For binary data, start or end the recipe with
  a step such as `from_hex` or `to_hex`.
- Network operations and `exec` are off, even if the `#!` line allows them,
  unless you add `--allow-net` or `--allow-exec`.

The command fails if any test does, or if none of the recipes has a test, so
you can use it in CI: `bytebaker check --test recipes/*.bbk`.

## Share links

`bytebaker share` prints a link that opens a recipe in the web app, the same
link as the app's **Share** button:

```sh
bytebaker share decode.bbk                    # a file, or @name for a saved recipe
bytebaker share decode.bbk --input sample.txt # with an input to run it on (up to 1 MiB)
bytebaker share -le 'where contains("ERROR")' # an inline recipe, one line at a time
```

To give a recipe an example input, write it at the top as `# input: TEXT`.
`share` puts it in the link, so whoever opens it sees the recipe at work:

```bbk
# input: "aGk=\naGV5"
# expect: aGk= => HI
```

TEXT is written as in `# expect:` lines: as it stands, or as a string in
quotes for line breaks and outer spaces. `bytebaker run` ignores the line.
`--input` uses another input, and `--no-input` leaves it out. Inputs of
`# expect:` tests aren't shared unless you add `--example`, which uses the
first one when there is no `# input:` line.

The link carries the recipe, per-line mode (from `--lines` or the recipe's
`#!` line) and variables (`# var` lines, then your `-v`). Comments in the
recipe go with it, but not the header's description or tests. Nothing is uploaded: the data comes after the `#`, which browsers don't
send to the server. But anyone who has the link can read everything in it,
including the input and any keys written in the recipe.

Links point at the public web app. For a fork or an internal mirror, pass
`--url https://tools.example.com/app/` or set `BYTEBAKER_APP_URL`. You can also
[build `bytebaker`](releasing.md#forks-and-mirrors) with another default.

## Standalone programs

`bytebaker build recipe.bbk` compiles a recipe into a program that takes the same
flags as `bytebaker run`. See [Standalone programs](build.md).

## Performance

Before running, a recipe is compiled into a plan: operations are looked up
and constant arguments bound once. Recipes that only use synchronous
operations (anything except network and `exec`) take a fast path that
doesn't use the async runtime, and runs on every core.

When a recipe run with `--lines` or `-0` starts with
`where contains("text")` or `where matches("regex")`, bytebaker searches
whole blocks of input for it, as grep does, and skips the lines without a
match before splitting them out. Put the most selective test first to get
this:

```sh
# fast: lines without " 500 " are never split out or run
bytebaker run -l -e 'where contains(" 500 ") | fields | get("0")' access.log
```

It applies to a plain `contains` (not `ignore_case`) and to a `matches`
pattern without `^`, `$`, `\A` or `\z` anchors, but not to `not` or a
test on a field. Line numbers and `$index` still count every line, and a
line that isn't valid UTF-8 still reaches `matches`, which reports it.

See [Benchmarks](benchmarks.md) for timings against the shell pipelines
that recipes replace.
