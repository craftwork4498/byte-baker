# The web UI

The UI is a static Leptos app compiled to WebAssembly. It needs no server:
host the `dist/` folder anywhere, or run `mise run web` locally.

- **Operations palette** (left): search, then drag an operation into the
  recipe or double-click to append it. Control flow (`if`, `where`, `map`, `replace { }`, …)
  is listed first. Each word you type must appear in an operation's name,
  description or category, so `from base64` finds `from_base64` and
  `bitwise` lists that whole category.
- **Recipe** (middle): nested cards. Drop steps into `if` bodies,
  conditions, `fork` branches and so on. Arguments get form fields generated
  from each operation's definition. In text fields, `\n` and `\t` mean
  newline and tab. Changes apply as you type. The step that failed is
  outlined in red.
  **# comment** in the palette adds a note: it does nothing, and stays in
  the recipe as a `# comment` line. Drag it by its grip.
- **On a phone** the app shows one panel at a time: switch between
  Operations, Recipe, Input and Output with the bar at the bottom. Tap an
  operation, then tap one of the "+ here" gaps in the recipe to put it there
  (inside an `if`, `where` or `map` too). The ↕ button on a step picks it up
  to move it the same way, and **Cancel** puts it back. Tapping a step's
  preview opens it in Output.
- **Step previews**: under each top-level step, a line shows its result's
  type, how long the step took, and the start of the value. Click it to see
  the whole value in Output (with the text, JSON and hexdump views, Copy and
  Save); click it again, or the ✕ by the step name, to go back to the final
  output. In per-line mode the previews show line 1, and steps after a
  `collect` show the gathered list. Steps inside `if`, `map` and the like
  aren't previewed separately. When a step fails (or is missing an
  argument), the steps before it still show their previews, so you can see
  what reached it. The **previews** checkbox above the recipe
  hides or shows them (remembered in this browser).
- **Looks like**: when the output (or the selected step's value) seems to
  be encoded, the Output pane suggests how to decode it, most likely first.
  A suggestion can be one step (`from_base64 81%`) or a chain found by
  trying decoders on each result in turn
  (`from_hex → from_base64 → rot13 76%`), like CyberChef's Magic. Hover for
  the reason behind each step; click to add the steps after the selected
  one, or at the end. The same search is available anywhere with the
  `magic` operation, and single-step guesses with `detect_encoding`:
  `echo aGVsbG8= | bytebaker run -e magic`.
- **Variables** (top right): values for `$name` and `{$name}`, like
  `bytebaker run -v name=value`. Values are text. If the recipe reads a variable
  that isn't set, the pane lists it; click it to add a row. The built-ins
  (`$file`, `$name`, `$line`, `$index`) are always set, and a variable
  can't override them, as on the command line.
- **Input / Output** (right): type, paste, or drop a file. **per line** runs
  the recipe once per line, like `bytebaker run --lines`, with `$line` set. The
  output can be shown as text (what `bytebaker run` prints), JSON or a hexdump.
- **Script tab**: the recipe as `.bbk` text. Edit it and press Apply
  (Ctrl+Enter) to update the visual editor, or download it to run with `bytebaker`.
  The example commands include your variables as `-v` flags.

- **Saved tab**: your library of recipes, kept in this browser. Type a
  name and press Save to store the current recipe with its variables and
  per-line setting; saving under an existing name updates it (the button
  says **Update**). Click a recipe to load it. ☆ marks a favourite, and
  favourites are listed first. Each recipe can be renamed, copied,
  downloaded as a `.bbk` script or deleted. The tab says whether the current
  recipe is saved, and loading asks before replacing an unsaved one.
  Tick **save the input as its example** to keep the input with the recipe;
  it's then in `.bbk` downloads (as an [`# input:` line](cli.md#share-links))
  and exports too, so don't tick it for private data. Loading a recipe brings
  its example along only if the input is empty, the sample or another
  recipe's example; **Use example** always does.
  **Export all** downloads the library as one JSON file; **Import…** takes
  that file or `.bbk` scripts, so you can move a library between browsers.
  Imported recipes never overwrite yours: one with a taken name is added as
  "name (2)". The same downloads run from the command line: see
  [Saved recipes](cli.md#saved-recipes).

The recipe, variables and per-line setting are saved in the URL, so a link
reproduces your setup, and in localStorage. A link with a recipe brings its
own variables; opening the bare address restores the ones you last used.
The input (text, or a dropped file up to 1 MB) belongs to the tab: a reload
brings it back, and each tab can have its own. A link or a new tab starts
with the link's input (or a sample), never one you used before; **Restore
last input** brings back the last one you used, in any tab.

A recipe that came from a link and makes network requests (`http_get`,
`dns_lookup`, …) doesn't send them until you click **Allow network**.
Otherwise a link could run its recipe on your input and send the result to
someone else's server. Once allowed, the tab remembers it; a new tab asks again, even for your own last recipe.

**Share** copies a link with the recipe, variables and per-line setting
compressed into it. Tick "include input" to put the input in the link as well
(up to 1 MiB). Everything is in the link itself, after the `#`, which browsers
don't send to the server, so nothing is uploaded. Very long links (with a big
input) may be cut off by some chat apps and mail clients. To make a link from
a `.bbk` file, use [`bytebaker share`](cli.md#share-links).

Differences from the CLI: the browser applies CORS to `http_*` operations,
`exec` and the system DNS resolver aren't available, and per-line mode runs
lines one at a time rather than in parallel.

**Licences** in the header opens the licences of the open-source crates the
app is built from. The CLI's release archives include the same page as
`THIRD-PARTY-LICENSES.html`.
