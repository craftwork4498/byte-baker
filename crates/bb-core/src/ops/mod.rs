//! Built-in operations, grouped by category.

pub mod archive;
pub mod asn1;
pub mod binfmt;
pub mod bitwise;
pub mod bson;
pub mod ciphers;
pub mod codecs;
pub mod compress;
pub mod data;
pub mod diff;
pub(crate) mod digests;
pub mod encoding;
pub mod extract;
pub mod formats;
pub mod hash;
pub mod jwt;
pub mod kdf;
pub mod keys;
pub mod keytools;
pub mod list;
pub mod logic;
pub mod math;
pub mod mime;
#[cfg(feature = "net")]
pub mod net;
pub mod netaddr;
pub mod numeric;
pub mod password;
pub mod pgp;
pub mod pubkey;
pub mod ssh;
pub mod state;
pub mod symmetric;
#[cfg(feature = "exec")]
pub mod system;
pub mod text;
pub mod textfmt;
pub mod time;
pub mod x509;
pub mod yaml;

use crate::registry::OpDef;

/// All operation groups; the registry is built from this.
pub static ALL: &[&[OpDef]] = &[
    encoding::OPS,
    codecs::OPS,
    numeric::OPS,
    bitwise::OPS,
    text::OPS,
    textfmt::OPS,
    diff::OPS,
    extract::OPS,
    hash::OPS,
    symmetric::OPS,
    ciphers::OPS,
    kdf::OPS,
    password::OPS,
    x509::OPS,
    jwt::OPS,
    pubkey::OPS,
    keytools::OPS,
    ssh::OPS,
    pgp::OPS,
    compress::OPS,
    archive::OPS,
    data::OPS,
    formats::OPS,
    mime::OPS,
    binfmt::OPS,
    yaml::OPS,
    bson::OPS,
    asn1::OPS,
    list::OPS,
    math::OPS,
    time::OPS,
    logic::OPS,
    state::OPS,
    #[cfg(feature = "net")]
    net::OPS,
    netaddr::OPS,
    #[cfg(feature = "exec")]
    system::OPS,
];

pub(crate) mod prelude {
    pub use crate::error::{Error, Result};
    pub use crate::registry::{ArgSpec, Args, Category, Dflt, OpDef, Runner};
    pub use crate::value::{Kind, Value};
}

#[cfg(test)]
pub(crate) mod test_util {
    use crate::{Ctx, Node, Recipe, Value, run};

    /// Run a single op on text input, panicking on error.
    pub fn op(name: &str, input: impl Into<Value>, args: &[(&'static str, Value)]) -> Value {
        try_op(name, input, args).unwrap_or_else(|e| panic!("{e}")).expect("record was skipped")
    }

    pub fn try_op(name: &str, input: impl Into<Value>, args: &[(&'static str, Value)]) -> crate::Outcome {
        let r = Recipe { steps: vec![Node::op_with(name, args.iter().cloned())] };
        futures::executor::block_on(run(&r, input.into(), &Ctx::new(false)))
    }
}
