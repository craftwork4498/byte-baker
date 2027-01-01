# byte-baker-core

The engine behind [Byte Baker](https://github.com/craftwork4498/byte-baker), a
CyberChef-style data workbench. It provides:

- `Value`, the typed data that flows between steps: null, bool, int, float,
  text, bytes, list and map, with safe conversions between them
- the operation registry (encodings, hashes, ciphers, password hashing and
  key derivation, RSA/ECDSA, X.509, CRLs, SSH keys, JWT and JWK, compression, text, lists, math, JSON/YAML/CSV/CBOR/MessagePack/BSON/
  protobuf, MIME email, jq filters, DNS and HTTP)
- the recipe language: a parser and printer for `.bbk` files
- an executor with branching (`if`, `fork`, `map`, `replace`, `filter`, `try`, `where`)
  and per-record variables

It compiles to WebAssembly as well as native code. The same engine runs the
[web UI](https://craftwork4498.github.io/byte-baker/app/) and the `bytebaker` command
(crate [`byte-baker`](https://crates.io/crates/byte-baker)).

## Example

```rust
use bb_core::{Ctx, Env, Plan, Value, dsl};

// Recipes are plain text; see the recipe language docs.
let recipe = dsl::parse("from_base64 | upper").unwrap();

// Compile once, then run on as many values as you like. `run` is async (network
// operations need it); recipes without network steps finish on the first poll.
let plan = Plan::new(&recipe).unwrap();
let ctx = Ctx::new(false); // false: network operations are disabled
let out = futures::executor::block_on(plan.run(Value::from("aGVsbG8="), &ctx, &Env::default()));
assert_eq!(out.unwrap(), Some(Value::from("HELLO")));

// jq filters can also be used on their own.
let doc = Value::from_json(serde_json::json!({"a": [1, 2], "b": [3]}));
assert_eq!(bb_core::jq::run("add | length", doc, None).unwrap(), [Value::Int(3)]);
```

The library is imported as `bb_core`.

## Embedding it

`register` adds your own operations beside the built-in ones: recipes can call
them, and the registry lists them with their arguments and descriptions, for
help and palettes.

Two features, both on by default, bring in the operations that reach outside the
process. Leave them out with `default-features = false`:

| Feature | Operations | Dependencies |
|---------|------------|--------------|
| `net` | `dns_lookup`, `http_get`, `http_request` | reqwest, and tokio except on wasm |
| `exec` | `exec` | tokio, except on wasm |

## Documentation

- [Book](https://craftwork4498.github.io/byte-baker/book/): the recipe
  language, the operation reference and the jq support
- [API docs](https://docs.rs/byte-baker-core)

## License

MIT or Apache-2.0, at your option.
