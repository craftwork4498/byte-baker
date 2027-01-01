# The recipe language

A recipe is a list of **steps**. Each step takes the current value and
produces a new one. Steps are separated by newlines, `|` or `;`, and `#`
starts a comment.

```bbk
trim | from_base64     # same as two lines
```

Comments are kept: `bytebaker check --write` and the web app (a "#" card
you can edit or drag) keep them where they are, and share links carry them.
They do nothing when the recipe runs. Comments inside an argument list,
between `fork` branches or just before `else` are dropped.

The comment lines at the very top of a file are its **header**: the `#!`
line, a description, tests (`# expect:`) and variables (`# var`). The header
describes the file rather than being part of the recipe, so the web app
doesn't show it as steps. Leave a blank line after the header before a
comment that belongs to the first step.

## Values and types

Values passing between steps have one of these types:

| Type | Examples |
|------|----------|
| `bytes` | file contents, `from_base64` output, digests with `output="bytes"` |
| `text` | lines, `to_hex` output |
| `int`, `float` | `length`, `sum`, `math` results |
| `bool` | `contains`, `matches`, `is_utf8` |
| `list` | `lines`, `split`, `fields`, `regex_extract`, `dns_lookup` |
| `map` | `json_parse` objects, `http_request` responses |
| `null` | missing values |

Each operation declares the input type it wants, and values are converted
automatically when that's safe:

- text ↔ bytes as UTF-8. Bytes that aren't valid UTF-8 cause an error rather
  than being silently corrupted; use `decode_text(lossy=true)` to opt in to
  lossy conversion.
- numbers ↔ text in decimal.
- lists and maps → text as JSON. Bytes inside them that aren't valid
  UTF-8 become `{"bytes": "<base64>"}`.

There is no separate date type. `date_parse` returns a map (`iso`, `unix`,
`tz`, `year`, `weekday`, …), and the other [Time](ops/time.md) operations
take that map, a Unix time or text:

```bbk
date_parse(tz="Europe/London") | date_add("1d") | date_format("%d %b %Y %H:%M %Z")
```

**Truthiness** (used by conditions): `null`, `false`, `0`, and empty
text, bytes, lists and maps are false. Everything else is true.

## Arguments

```bbk
to_hex(delimiter=":", case="upper")   # named
split(",")                            # positional, in the order the reference lists them
replace(r"\s+", with=" ")             # r"..." is a raw string: no escapes, handy for regexes
jq(r#".name == "ann""#)                # r#"..."# can contain double quotes
- upper                               # a leading "-" disables a step
```

Strings support `\n \t \r \\ \" \0 \xNN \u{1F600}`. Any argument can be
taken from a [variable](#variables): `equals($tail)`.

## Control flow

| Construct | Meaning |
|-----------|---------|
| `if c { … } elif c { … } else { … }` | branch |
| `where c` | keep the record only if `c` holds; otherwise drop it (grep) |
| `skip` | drop the record |
| `map { … }` | run the steps on each item of a list. Items that are dropped are removed, so `map` also filters |
| `replace(pattern) { … }` | run the steps on each match of `pattern` in text, and put the results back where the matches were |
| `filter c` | keep list items where `c` holds |
| `fork { branch { … } branch { … } }` | run each branch on a copy of the value; the result is a list. A dropped branch gives `null` |
| `try { … } catch { … }` | on error, run `catch` on the original value with `$error` set. With no `catch`, the value passes through unchanged |

A **condition** is itself a small pipeline, run on a *copy* of the value.
Its result's truthiness decides the branch, and the value itself is never
changed by a condition:

```bbk
if is_base64 { from_base64 }
where not starts_with("#")
where (fields | get("1") | compare(">", 28))     # parentheses for multi-step conditions
if $verbose { format("{$line}: {}") }            # a variable as a condition
```

### Working on part of the text

`replace` with a block changes the matches and leaves the rest alone. It takes
`replace`'s other arguments (`regex`, `all`) but not `with`:

```bbk
replace(r"[A-Za-z0-9+/]{20,}=*") { try { from_base64 | where is_utf8 } }   # decode base64 inside a log line
replace(r"\b1\d{9}\b") { date_format("%F %T") }                            # make Unix times readable
```

Each match is text, and so must each result be. A match the steps drop
(`where`, `skip`) is left as it was. An error stops the whole step, so use
`try` when some matches may not decode.

## Variables

| Variable | Set by |
|----------|--------|
| `$file`, `$name` | the input file's path and basename (`bytebaker run`) |
| `$line` | line number in `--lines` / `-0` mode |
| `$index` | record number across all inputs |
| `$files` | the list of input files (with `--slurp`, and after `collect`) |
| `$error` | the error message, inside `catch` |
| `-v name=value` | the command line, like `awk -v` |
| `# var name=value` | a line in the recipe file's leading comment block: a default that `-v` overrides (the web UI's `.bbk` downloads write these) |
| `save("name")` | the recipe: stores the current value and passes it on |

Read a variable as a step (`$name`), inside templates (`format("{$file}:{$line}")`,
`http_get(url="https://x/{$host}")`), with a dotted path into it
(`{$row.0}`), or as an argument (`equals($tail)`). Use
`load("name", default="…")` when a variable might not be set.

Inside `map` and `fork`, each item or branch gets its own copy of the
variables, so a `save` there doesn't affect anything outside it.

## Grammar

{{#include ../../DESIGN.md:grammar}}
