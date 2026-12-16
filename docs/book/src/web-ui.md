# The web UI

The UI is a static Leptos app compiled to WebAssembly. It needs no server:
host the `dist/` folder anywhere, or run `mise run web` locally.

- **Operations palette** (left): search, then drag an operation into the
  recipe or double-click to append it. Control flow (`if`, `where`, `map`, …)
  is listed first.
- **Recipe** (middle): nested cards. Drop steps into `if` bodies,
  conditions, `fork` branches and so on. Arguments get form fields generated
  from each operation's definition. In text fields, `\n` and `\t` mean
  newline and tab. The step that failed is outlined in red.
- **Input / Output** (right): type, paste, or drop a file. **per line** runs
  the recipe once per line, like `bb run --lines`, with `$line` set. The
  output can be shown as text (what `bb run` prints), JSON or a hexdump.
- **Script tab**: the recipe as `.bb` text. Edit it and press Apply
  (Ctrl+Enter) to update the visual editor, or download it to run with `bb`.

The recipe and per-line setting are saved in the URL, so a link reproduces
your setup, and in localStorage.

Differences from the CLI: the browser applies CORS to `http_*` operations,
`exec` and the system DNS resolver aren't available, and per-line mode runs
lines one at a time rather than in parallel.
