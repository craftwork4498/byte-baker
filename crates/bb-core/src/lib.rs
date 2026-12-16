//! Byte Baker core engine.
//!
//! - [`Value`]: the data types passed between operations
//! - [`registry`]: operation metadata and lookup
//! - [`ast`]: the recipe tree (steps, if/fork/map/filter/try)
//! - [`dsl`]: parsing and printing the `.bb` recipe language
//! - [`exec`]: running a recipe against a value

pub mod ast;
pub mod dsl;
pub mod error;
pub mod exec;
pub mod jq;
pub mod ops;
pub mod registry;
pub mod value;

pub use ast::{Cond, Node, NodePath, PathSeg, Recipe};
pub use error::{Error, ExecError, Result};
pub use exec::{Ctx, Env, Options, Outcome, Plan, RecordMeta, run, run_with};
pub use registry::{ArgSpec, Args, Category, OpDef, Registry, registry};
pub use value::{Kind, Value};
