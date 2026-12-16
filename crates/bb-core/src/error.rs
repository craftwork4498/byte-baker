//! Error types.

use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// An error raised while running an operation.
#[derive(Debug, Clone, Error, PartialEq)]
pub enum Error {
    #[error("type error: {0}")]
    Type(String),
    #[error("invalid argument: {0}")]
    Arg(String),
    #[error("{0}")]
    Op(String),
    #[error("network error: {0}")]
    Net(String),
    #[error("network operations are disabled")]
    NetDisabled,
    #[error("unknown operation `{0}`")]
    UnknownOp(String),
}

impl Error {
    pub fn op(msg: impl std::fmt::Display) -> Self {
        Error::Op(msg.to_string())
    }
}

/// An error with the location of the failing recipe node.
#[derive(Debug, Clone, Error, PartialEq)]
#[error("{op} (at {path}): {error}")]
pub struct ExecError {
    /// Path to the failing node, e.g. `[NodePath]` rendered as `2.then.0`.
    pub path: crate::ast::NodePath,
    /// Name of the failing op or construct.
    pub op: String,
    pub error: Error,
}
