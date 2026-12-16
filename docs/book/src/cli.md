# Running recipes with `bb`

```text
bb run RECIPE [INPUT...]      # RECIPE is a .bb file; INPUTs are files, `-` is stdin
bb run -e 'DSL' [INPUT...]    # inline recipe
bb check RECIPE [--fmt|-w]    # validate, print or rewrite in canonical form
bb ops [NAME] [--json]        # list / describe operations
bb ops --markdown DIR         # write the operation reference used by these docs
```

## Records

`bb run` streams **records** through the recipe:

| Mode | A record is |
|------|-------------|
| default | a whole file (as bytes) |
| `-l`, `--lines` | one line (text, or bytes if it isn't valid UTF-8) |
| `-0`, `--null` | one NUL-separated item |
| `-s`, `--slurp` | everything: one list of all lines or files, run once |

Records are read lazily and processed up to `-j` at a time (default 8).
Output keeps the input order, and memory stays bounded however big the
input is.

## Output

- Text and bytes are written raw.
- A **list prints one item per line**, so `regex_extract` acts like `grep -o`.
- Maps and numbers print as compact JSON. `--json` prints every output as
  JSON; `--jsonl` adds `source`, `line` and `input` to each record.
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

## Standalone programs

`bb build recipe.bb` compiles a recipe into a program that takes the same
flags as `bb run`. See [Standalone programs](build.md).

## Performance

Before running, a recipe is compiled into a plan: operations are looked up
and constant arguments bound once. Recipes that only use synchronous
operations (anything except network and `exec`) take a fast path that
doesn't use the async runtime. As a rough guide, on 2 million lines:

| Task | `bb` | awk |
|------|------|-----|
| `upper` every line | 0.52 s | 0.85 s |
| `where contains("ERROR") \| upper` | 0.55 s | 0.27 s |
| `fields \| get("2") \| math("*", 2)` | 0.81 s | 0.43 s |
| `format("{$file}:{$line}: {}")` | 0.92 s | 0.47 s |
