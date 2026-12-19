//! A jq-style filter language, used by the `jq` operation.
//!
//! Supports most of jq's expression language: paths (`.a.b`, `.[0]`, `.[]`,
//! `.[1:3]`, `..`, `?`), pipes and `,`, literals and string interpolation,
//! array/object construction, arithmetic and comparison, `and`/`or`/`//`,
//! `if`, `try`/`catch`, `reduce`, `foreach`, `as` bindings with
//! destructuring, assignment (`=`, `|=`, `+=`, ...), `@formats`, and the
//! common builtins. Not supported: `def`, `label`/`break`, `$ENV`, `input`,
//! date functions, and SQL-style or stream builtins. Object keys come out
//! sorted, because maps are ordered by key.

mod builtins;
mod eval;
mod lex;
mod parse;
mod value;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

pub use parse::Expr;

use crate::error::{Error, Result};
use crate::{Env, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct SyntaxError {
    pub pos: usize,
    pub msg: String,
}

impl SyntaxError {
    fn new(pos: usize, msg: impl Into<String>) -> Self {
        SyntaxError { pos, msg: msg.into() }
    }
}

/// Parse a filter (cached: recipes run the same filter on every record).
pub fn compile(filter: &str) -> Result<Rc<Expr>> {
    thread_local! {
        static CACHE: RefCell<HashMap<String, Rc<Expr>>> = RefCell::default();
    }
    if let Some(e) = CACHE.with(|c| c.borrow().get(filter).cloned()) {
        return Ok(e);
    }
    let len = filter.chars().count();
    let expr = lex::lex(filter).and_then(|toks| parse::parse(toks, len)).map_err(|e| {
        let before: String = filter.chars().take(e.pos).collect();
        let line = before.matches('\n').count() + 1;
        let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        let at = if filter.contains('\n') { format!("line {line}, column {col}") } else { format!("column {col}") };
        Error::Arg(format!("jq filter: {} (at {at})", e.msg))
    })?;
    let expr = Rc::new(expr);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 64 {
            c.clear();
        }
        c.insert(filter.to_owned(), expr.clone());
    });
    Ok(expr)
}

/// Run a filter on a value, returning all of its outputs. Variables not
/// bound by the filter are looked up in `env` (the record's recipe variables).
pub fn run(filter: &str, input: Value, env: Option<&Env>) -> Result<Vec<Value>> {
    let expr = compile(filter)?;
    let ev = eval::Eval { env, depth: Cell::new(0) };
    ev.eval(&expr, &normalize(input), &eval::Vars::default()).map_err(|eval::JqError(v)| {
        Error::op(match v {
            Value::Text(s) => s,
            v => format!("{} (not a string)", value::to_json(&v)),
        })
    })
}

/// jq has no bytes type: bytes that are UTF-8 become strings, others
/// `{"bytes": "<base64>"}`, as in JSON output.
pub(crate) fn normalize(v: Value) -> Value {
    match v {
        // As in `Value::to_json`: UTF-8 bytes are text, others a tagged object.
        Value::Bytes(b) => match String::from_utf8(b) {
            Ok(s) => Value::Text(s),
            Err(e) => {
                let b64 = data_encoding::BASE64.encode(e.as_bytes());
                Value::Map([("bytes".to_string(), Value::Text(b64))].into())
            }
        },
        Value::List(l) => Value::List(l.into_iter().map(normalize).collect()),
        Value::Map(m) => Value::Map(m.into_iter().map(|(k, v)| (k, normalize(v))).collect()),
        v => v,
    }
}

#[cfg(test)]
mod tests;
