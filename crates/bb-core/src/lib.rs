//! Byte Baker core engine.
//!
//! - [`Value`]: the data types passed between operations
//! - [`mod@registry`]: operation metadata and lookup, and [`register`] to add your own operations
//! - [`ast`]: the recipe tree (steps, if/fork/map/filter/try)
//! - [`dsl`]: parsing and printing the `.bbk` recipe language
//! - [`exec`]: running a recipe against a value
//! - [`jq`]: the jq filter language used by the `jq` operation
//! - [`detect`]: guessing how a value is encoded (suggested decoding steps)
//! - [`library`]: the saved-recipe library and its JSON bundle format
//! - [`share`]: links that open a recipe in the web app
//!
//! # Features
//!
//! Both are on by default. Without them the operations aren't in the registry,
//! so recipes that use them don't parse.
//!
//! - `net`: `dns_lookup`, `http_get` and `http_request`. Brings in reqwest (and tokio, except on wasm).
//! - `exec`: the `exec` operation. Brings in tokio, except on wasm.
//!
//! # Example
//!
//! ```
//! use bb_core::{Ctx, Env, Plan, Value, dsl};
//!
//! // Recipes are plain text; see the recipe language docs.
//! let recipe = dsl::parse("from_base64 | upper").unwrap();
//!
//! // Compile once, then run on as many values as you like. `run` is async (network
//! // operations need it); recipes without network steps finish on the first poll.
//! let plan = Plan::new(&recipe).unwrap();
//! let ctx = Ctx::new(false); // false: network operations are disabled
//! let out = futures::executor::block_on(plan.run(Value::from("aGVsbG8="), &ctx, &Env::default()));
//! assert_eq!(out.unwrap(), Some(Value::from("HELLO")));
//!
//! // jq filters can also be used on their own.
//! let doc = Value::from_json(serde_json::json!({"a": [1, 2], "b": [3]}));
//! assert_eq!(bb_core::jq::run("add | length", doc, None).unwrap(), [Value::Int(3)]);
//! ```

pub mod ast;
pub mod detect;
pub mod dsl;
pub mod error;
pub mod exec;
pub mod jq;
pub mod library;
pub mod ops;
pub mod registry;
pub mod share;
pub mod value;

pub use ast::{BUILTIN_VARS, Cond, Node, NodePath, PathSeg, Recipe};
pub use detect::{Chain, Guess, detect, magic};
pub use error::{Error, ExecError, Result};
pub use exec::{Ctx, Env, Options, Outcome, Plan, Prefilter, RecordMeta, State, run, run_traced, run_with};
pub use registry::{ArgSpec, Args, Category, OpDef, RegisterError, Registry, register, registry, search_matches};
pub use value::{Kind, Value};
