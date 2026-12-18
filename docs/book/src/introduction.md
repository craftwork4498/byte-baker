<h1 class="logo-title">
  <img class="logo-for-light" src="images/byte-baker-logo-light.svg" alt="Byte Baker" width="420">
  <img class="logo-for-dark" src="images/byte-baker-logo-dark.svg" alt="Byte Baker" width="420">
</h1>

Byte Baker is a data-processing workbench in the spirit of CyberChef, written
entirely in Rust. You build a **recipe** (a pipeline of operations such as
`from_base64`, `sha256`, `dns_lookup` or `regex_extract`, with branching) and
run it in two places:

- **In the browser.** A static web app where you drag operations into a
  recipe and see the output update as you type. On the hosted site it is
  [one level up from these docs](../).
- **On your machine.** The `bytebaker` command runs the same recipe over files,
  stdin or millions of lines, in parallel.

Both use the same engine, so a recipe behaves the same in either place. The
recipe language is plain text:

```bbk
#!/usr/bin/env -S bytebaker run --lines
# Decode base64 lines; pretty-print JSON, hexdump anything else.
from_base64
if is_utf8 {
  try { json_parse | json_stringify(pretty=true) }
} else {
  to_hex(delimiter=" ")
}
```

The web UI exports recipes in this form, and can also import them. Save one
as a file and it becomes an executable script.

Where to go next:

- [Getting started](getting-started.md): install `bytebaker` and run a first recipe.
- [The recipe language](dsl.md): values, steps, control flow and variables.
- [Coming from grep, sed, awk and xargs](shell-idioms.md): side-by-side translations.
- [Operations](ops/index.md): the full reference, generated from the code.
