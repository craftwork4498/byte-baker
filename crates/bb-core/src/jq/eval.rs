//! Evaluation of jq filters. Every expression produces a (possibly empty)
//! list of outputs; evaluation is eager. Builtin functions are in
//! `builtins.rs` and the value helpers both use in `value.rs`.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::parse::{AssignOp, Expr, Pattern, StrPart};
use super::value::{
    all_paths, arith, delpaths, format, getpath, index, iterate, num_val, path_list, recurse_all, setpath, slice,
    tostring, truthy, type_name, typed,
};
use crate::{Env, Value};

/// A jq error. Like jq, errors carry a value (usually a message string) that
/// `try ... catch` receives.
#[derive(Debug, Clone)]
pub struct JqError(pub Value);

pub(super) type R<T = Vec<Value>> = Result<T, JqError>;
pub(super) type Path = Vec<Value>;

pub(super) fn err<T>(msg: impl Into<String>) -> R<T> {
    Err(JqError(Value::Text(msg.into())))
}

/// Variables bound with `as`, `reduce` and `foreach`.
#[derive(Clone, Default)]
pub struct Vars(Option<Rc<(String, Value, Vars)>>);

impl Vars {
    pub(super) fn bind(&self, name: &str, v: Value) -> Vars {
        Vars(Some(Rc::new((name.to_owned(), v, self.clone()))))
    }

    pub(super) fn get(&self, name: &str) -> Option<&Value> {
        let mut cur = self;
        while let Some(node) = &cur.0 {
            if node.0 == name {
                return Some(&node.1);
            }
            cur = &node.2;
        }
        None
    }
}

pub(super) const MAX_DEPTH: usize = 2000;

pub struct Eval<'a> {
    /// The record's recipe variables (`$file`, `$line`, `save`d values),
    /// visible to the filter when not shadowed by jq variables.
    pub env: Option<&'a Env>,
    pub depth: std::cell::Cell<usize>,
}

impl Eval<'_> {
    pub fn eval(&self, e: &Expr, input: &Value, vars: &Vars) -> R {
        let depth = self.depth.get();
        if depth > MAX_DEPTH {
            return err("filter recursion is too deep");
        }
        self.depth.set(depth + 1);
        let res = self.eval_inner(e, input, vars);
        self.depth.set(depth);
        res
    }

    pub(super) fn first(&self, e: &Expr, input: &Value, vars: &Vars) -> R<Option<Value>> {
        Ok(self.eval(e, input, vars)?.into_iter().next())
    }

    pub(super) fn eval_inner(&self, e: &Expr, input: &Value, vars: &Vars) -> R {
        Ok(match e {
            Expr::Identity => vec![input.clone()],
            Expr::Recurse => {
                let mut out = Vec::new();
                recurse_all(input, &mut out);
                out
            }
            Expr::Literal(v) => vec![v.clone()],
            Expr::Str(fmt, parts) => {
                let mut out = vec![String::new()];
                for part in parts {
                    match part {
                        StrPart::Lit(s) => out.iter_mut().for_each(|o| o.push_str(s)),
                        StrPart::Interp(e) => {
                            let vals = self.eval(e, input, vars)?;
                            let mut next = Vec::with_capacity(out.len() * vals.len());
                            for o in &out {
                                for v in &vals {
                                    let s = match fmt {
                                        Some(f) => format(f, v)?,
                                        None => tostring(v),
                                    };
                                    next.push(format!("{o}{s}"));
                                }
                            }
                            out = next;
                        }
                    }
                }
                out.into_iter().map(Value::Text).collect()
            }
            Expr::Format(f) => vec![Value::Text(format(f, input)?)],
            Expr::Index(t, k) => {
                let keys = self.eval(k, input, vars)?;
                let mut out = Vec::new();
                for t in self.eval(t, input, vars)? {
                    for k in &keys {
                        out.push(index(&t, k)?);
                    }
                }
                out
            }
            Expr::Slice(t, from, to) => {
                let bound = |b: &Option<Box<Expr>>| match b {
                    Some(e) => self.eval(e, input, vars),
                    None => Ok(vec![Value::Null]),
                };
                let (froms, tos) = (bound(from)?, bound(to)?);
                let mut out = Vec::new();
                for t in self.eval(t, input, vars)? {
                    for b in &tos {
                        for a in &froms {
                            out.push(slice(&t, a, b)?);
                        }
                    }
                }
                out
            }
            Expr::Iterate(t) => {
                let mut out = Vec::new();
                for t in self.eval(t, input, vars)? {
                    out.extend(iterate(&t)?);
                }
                out
            }
            Expr::Try(body, handler) => match self.eval(body, input, vars) {
                Ok(v) => v,
                Err(JqError(e)) => match handler {
                    Some(h) => self.eval(h, &e, vars)?,
                    None => vec![],
                },
            },
            Expr::Array(None) => vec![Value::List(vec![])],
            Expr::Array(Some(e)) => vec![Value::List(self.eval(e, input, vars)?)],
            Expr::Object(entries) => {
                let mut out = vec![BTreeMap::new()];
                for (k, v) in entries {
                    let keys = self.eval(k, input, vars)?;
                    let vals = self.eval(v, input, vars)?;
                    let mut next = Vec::with_capacity(out.len() * keys.len() * vals.len());
                    for o in &out {
                        for k in &keys {
                            let Value::Text(k) = k else {
                                return err(format!("Object keys must be strings, not {}", typed(k)));
                            };
                            for v in &vals {
                                let mut o = o.clone();
                                o.insert(k.clone(), v.clone());
                                next.push(o);
                            }
                        }
                    }
                    out = next;
                }
                out.into_iter().map(Value::Map).collect()
            }
            Expr::Neg(e) => self
                .eval(e, input, vars)?
                .into_iter()
                .map(|v| match v {
                    Value::Int(i) => Ok(i.checked_neg().map_or_else(|| num_val(-(i as f64)), Value::Int)),
                    Value::Float(f) => Ok(Value::Float(-f)),
                    v => err(format!("{} cannot be negated", typed(&v))),
                })
                .collect::<R>()?,
            Expr::Pipe(a, b) => {
                let mut out = Vec::new();
                for x in self.eval(a, input, vars)? {
                    out.extend(self.eval(b, &x, vars)?);
                }
                out
            }
            Expr::Comma(a, b) => {
                let mut out = self.eval(a, input, vars)?;
                out.extend(self.eval(b, input, vars)?);
                out
            }
            Expr::Bin(op, a, b) => {
                let rs = self.eval(b, input, vars)?;
                let ls = self.eval(a, input, vars)?;
                let mut out = Vec::with_capacity(rs.len() * ls.len());
                for r in &rs {
                    for l in &ls {
                        out.push(arith(*op, l.clone(), r.clone())?);
                    }
                }
                out
            }
            Expr::And(a, b) | Expr::Or(a, b) => {
                let is_and = matches!(e, Expr::And(..));
                let mut out = Vec::new();
                for l in self.eval(a, input, vars)? {
                    if truthy(&l) != is_and {
                        out.push(Value::Bool(!is_and));
                    } else {
                        out.extend(self.eval(b, input, vars)?.iter().map(|r| Value::Bool(truthy(r))));
                    }
                }
                out
            }
            Expr::Alt(a, b) => {
                let ls: Vec<Value> = self.eval(a, input, vars).unwrap_or_default().into_iter().filter(truthy).collect();
                if ls.is_empty() { self.eval(b, input, vars)? } else { ls }
            }
            Expr::If(branches, otherwise) => self.eval_if(branches, otherwise.as_deref(), input, vars)?,
            Expr::Reduce(src, pat, init, update) => {
                let mut out = Vec::new();
                for mut acc in self.eval(init, input, vars)? {
                    for x in self.eval(src, input, vars)? {
                        for b in self.bind(pat, &x, vars)? {
                            acc = self.eval(update, &acc, &b)?.pop().unwrap_or(Value::Null);
                        }
                    }
                    out.push(acc);
                }
                out
            }
            Expr::Foreach(src, pat, init, update, extract) => {
                let mut out = Vec::new();
                for mut acc in self.eval(init, input, vars)? {
                    for x in self.eval(src, input, vars)? {
                        for b in self.bind(pat, &x, vars)? {
                            for new in self.eval(update, &acc, &b)? {
                                match extract {
                                    Some(ex) => out.extend(self.eval(ex, &new, &b)?),
                                    None => out.push(new.clone()),
                                }
                                acc = new;
                            }
                        }
                    }
                }
                out
            }
            Expr::As(src, pat, body) => {
                let mut out = Vec::new();
                for x in self.eval(src, input, vars)? {
                    for b in self.bind(pat, &x, vars)? {
                        out.extend(self.eval(body, input, &b)?);
                    }
                }
                out
            }
            Expr::Var(name) => match vars.get(name).cloned().or_else(|| self.env.and_then(|env| env.get(name))) {
                Some(v) => vec![super::normalize(v)],
                None => return err(format!("${name} is not defined")),
            },
            Expr::Call(name, args) => self.call(name, args, input, vars)?,
            Expr::Assign(op, lhs, rhs) => self.assign(*op, lhs, rhs, input, vars)?,
        })
    }

    pub(super) fn eval_if(&self, branches: &[(Expr, Expr)], otherwise: Option<&Expr>, input: &Value, vars: &Vars) -> R {
        let Some(((cond, then), rest)) = branches.split_first() else {
            return match otherwise {
                Some(e) => self.eval(e, input, vars),
                None => Ok(vec![input.clone()]),
            };
        };
        let mut out = Vec::new();
        for c in self.eval(cond, input, vars)? {
            if truthy(&c) {
                out.extend(self.eval(then, input, vars)?);
            } else {
                out.extend(self.eval_if(rest, otherwise, input, vars)?);
            }
        }
        Ok(out)
    }

    pub(super) fn bind(&self, pat: &Pattern, v: &Value, vars: &Vars) -> R<Vec<Vars>> {
        match pat {
            Pattern::Var(n) => Ok(vec![vars.bind(n, v.clone())]),
            Pattern::Array(items) => {
                if !matches!(v, Value::List(_) | Value::Null) {
                    return err(format!("Cannot index {} with number", type_name(v)));
                }
                let mut out = vec![vars.clone()];
                for (i, p) in items.iter().enumerate() {
                    let x = index(v, &Value::Int(i as i64))?;
                    out = out.iter().map(|b| self.bind(p, &x, b)).collect::<R<Vec<_>>>()?.concat();
                }
                Ok(out)
            }
            Pattern::Object(entries) => {
                let mut out = vec![vars.clone()];
                for (k, p) in entries {
                    let mut next = Vec::new();
                    for b in &out {
                        for key in self.eval(k, v, b)? {
                            next.extend(self.bind(p, &index(v, &key)?, b)?);
                        }
                    }
                    out = next;
                }
                Ok(out)
            }
        }
    }

    /// The paths (and values there) that a path expression like `.a[].b` refers to.
    pub(super) fn paths(&self, e: &Expr, input: &Value, vars: &Vars) -> R<Vec<(Path, Value)>> {
        Ok(match e {
            Expr::Identity => vec![(vec![], input.clone())],
            Expr::Recurse => {
                let mut out = vec![(vec![], input.clone())];
                all_paths(input, &mut vec![], &mut out);
                out
            }
            Expr::Index(t, k) => {
                let keys = self.eval(k, input, vars)?;
                let mut out = Vec::new();
                for (p, v) in self.paths(t, input, vars)? {
                    for k in &keys {
                        let mut p = p.clone();
                        p.push(k.clone());
                        out.push((p, index(&v, k)?));
                    }
                }
                out
            }
            Expr::Iterate(t) => {
                let mut out = Vec::new();
                for (p, v) in self.paths(t, input, vars)? {
                    match &v {
                        Value::List(l) => {
                            for (i, x) in l.iter().enumerate() {
                                out.push(([p.clone(), vec![Value::Int(i as i64)]].concat(), x.clone()));
                            }
                        }
                        Value::Map(m) => {
                            for (k, x) in m {
                                out.push(([p.clone(), vec![Value::Text(k.clone())]].concat(), x.clone()));
                            }
                        }
                        Value::Null => {}
                        v => return err(format!("Cannot iterate over {}", typed(v))),
                    }
                }
                out
            }
            Expr::Pipe(a, b) => {
                let mut out = Vec::new();
                for (p, v) in self.paths(a, input, vars)? {
                    for (q, w) in self.paths(b, &v, vars)? {
                        out.push(([p.clone(), q].concat(), w));
                    }
                }
                out
            }
            Expr::Comma(a, b) => {
                let mut out = self.paths(a, input, vars)?;
                out.extend(self.paths(b, input, vars)?);
                out
            }
            Expr::Try(body, _) => self.paths(body, input, vars).unwrap_or_default(),
            Expr::Alt(a, b) => {
                let ps: Vec<_> =
                    self.paths(a, input, vars).unwrap_or_default().into_iter().filter(|(_, v)| truthy(v)).collect();
                if ps.is_empty() { self.paths(b, input, vars)? } else { ps }
            }
            Expr::If(branches, otherwise) => {
                let Some(((cond, then), rest)) = branches.split_first() else {
                    return match otherwise {
                        Some(e) => self.paths(e, input, vars),
                        None => Ok(vec![(vec![], input.clone())]),
                    };
                };
                let mut out = Vec::new();
                for c in self.eval(cond, input, vars)? {
                    if truthy(&c) {
                        out.extend(self.paths(then, input, vars)?);
                    } else {
                        out.extend(self.paths(&Expr::If(rest.to_vec(), otherwise.clone()), input, vars)?);
                    }
                }
                out
            }
            Expr::As(src, pat, body) => {
                let mut out = Vec::new();
                for x in self.eval(src, input, vars)? {
                    for b in self.bind(pat, &x, vars)? {
                        out.extend(self.paths(body, input, &b)?);
                    }
                }
                out
            }
            Expr::Call(name, args) => match (name.as_str(), args.as_slice()) {
                ("empty", []) => vec![],
                ("select", [f]) => {
                    self.eval(f, input, vars)?.iter().filter(|c| truthy(c)).map(|_| (vec![], input.clone())).collect()
                }
                ("recurse", []) => self.paths(&Expr::Recurse, input, vars)?,
                ("first", [f]) => self.paths(f, input, vars)?.into_iter().take(1).collect(),
                ("last", [f]) => self.paths(f, input, vars)?.into_iter().last().into_iter().collect(),
                ("getpath", [p]) => {
                    let mut out = Vec::new();
                    for p in self.eval(p, input, vars)? {
                        let p = path_list(&p)?;
                        let v = getpath(input, &p).unwrap_or(Value::Null);
                        out.push((p, v));
                    }
                    out
                }
                _ => return err(format!("Invalid path expression: {name}")),
            },
            Expr::Literal(Value::Null) => vec![(vec![], Value::Null)],
            _ => return err("Invalid path expression"),
        })
    }

    pub(super) fn assign(&self, op: AssignOp, lhs: &Expr, rhs: &Expr, input: &Value, vars: &Vars) -> R {
        let paths: Vec<Path> = self.paths(lhs, input, vars)?.into_iter().map(|(p, _)| p).collect();
        if op == AssignOp::Update {
            let mut out = input.clone();
            let mut dels = Vec::new();
            for p in paths {
                let cur = getpath(&out, &p)?;
                match self.first(rhs, &cur, vars)? {
                    Some(new) => out = setpath(out, &p, new)?,
                    None => dels.push(p),
                }
            }
            return Ok(vec![delpaths(out, dels)?]);
        }
        let mut results = Vec::new();
        for r in self.eval(rhs, input, vars)? {
            let mut out = input.clone();
            for p in &paths {
                let new = match op {
                    AssignOp::Set => r.clone(),
                    AssignOp::Arith(bop) => arith(bop, getpath(&out, p)?, r.clone())?,
                    _ => {
                        let cur = getpath(&out, p)?;
                        if truthy(&cur) { cur } else { r.clone() }
                    }
                };
                out = setpath(out, p, new)?;
            }
            results.push(out);
        }
        Ok(results)
    }
}
