//! Evaluation of jq filters. Every expression produces a (possibly empty)
//! list of outputs; evaluation is eager.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::parse::{AssignOp, BinOp, Expr, Pattern, StrPart};
use crate::{Env, Value};

/// A jq error. Like jq, errors carry a value (usually a message string) that
/// `try ... catch` receives.
#[derive(Debug, Clone)]
pub struct JqError(pub Value);

type R<T = Vec<Value>> = Result<T, JqError>;
type Path = Vec<Value>;

fn err<T>(msg: impl Into<String>) -> R<T> {
    Err(JqError(Value::Text(msg.into())))
}

/// Supported `@format`s.
pub const FORMATS: &[&str] =
    &["text", "json", "csv", "tsv", "html", "uri", "urid", "sh", "base64", "base64d", "base32", "base32d"];

/// Builtin functions and the argument counts they accept.
const BUILTINS: &[(&str, &[usize])] = &[
    ("empty", &[0]),
    ("not", &[0]),
    ("length", &[0]),
    ("utf8bytelength", &[0]),
    ("keys", &[0]),
    ("keys_unsorted", &[0]),
    ("values", &[0]),
    ("has", &[1]),
    ("in", &[1]),
    ("contains", &[1]),
    ("inside", &[1]),
    ("add", &[0, 1]),
    ("any", &[0, 1, 2]),
    ("all", &[0, 1, 2]),
    ("flatten", &[0, 1]),
    ("range", &[1, 2, 3]),
    ("floor", &[0]),
    ("ceil", &[0]),
    ("round", &[0]),
    ("sqrt", &[0]),
    ("abs", &[0]),
    ("fabs", &[0]),
    ("pow", &[2]),
    ("log", &[0]),
    ("exp", &[0]),
    ("tostring", &[0]),
    ("tonumber", &[0]),
    ("ascii_downcase", &[0]),
    ("ascii_upcase", &[0]),
    ("ltrimstr", &[1]),
    ("rtrimstr", &[1]),
    ("startswith", &[1]),
    ("endswith", &[1]),
    ("trim", &[0]),
    ("ltrim", &[0]),
    ("rtrim", &[0]),
    ("split", &[1, 2]),
    ("join", &[1]),
    ("test", &[1, 2]),
    ("capture", &[1, 2]),
    ("scan", &[1, 2]),
    ("sub", &[2, 3]),
    ("gsub", &[2, 3]),
    ("explode", &[0]),
    ("implode", &[0]),
    ("index", &[1]),
    ("rindex", &[1]),
    ("indices", &[1]),
    ("IN", &[1, 2]),
    ("trimstr", &[1]),
    ("skip", &[2]),
    ("sort", &[0]),
    ("sort_by", &[1]),
    ("group_by", &[1]),
    ("unique", &[0]),
    ("unique_by", &[1]),
    ("min", &[0]),
    ("max", &[0]),
    ("min_by", &[1]),
    ("max_by", &[1]),
    ("reverse", &[0]),
    ("first", &[0, 1]),
    ("last", &[0, 1]),
    ("nth", &[1, 2]),
    ("limit", &[2]),
    ("until", &[2]),
    ("to_entries", &[0]),
    ("from_entries", &[0]),
    ("with_entries", &[1]),
    ("map", &[1]),
    ("map_values", &[1]),
    ("select", &[1]),
    ("recurse", &[0, 1]),
    ("walk", &[1]),
    ("tojson", &[0]),
    ("fromjson", &[0]),
    ("type", &[0]),
    ("arrays", &[0]),
    ("objects", &[0]),
    ("iterables", &[0]),
    ("booleans", &[0]),
    ("numbers", &[0]),
    ("strings", &[0]),
    ("nulls", &[0]),
    ("scalars", &[0]),
    ("error", &[0, 1]),
    ("isempty", &[1]),
    ("getpath", &[1]),
    ("setpath", &[2]),
    ("delpaths", &[1]),
    ("del", &[1]),
    ("path", &[1]),
    ("paths", &[0, 1]),
    ("leaf_paths", &[0]),
    ("pick", &[1]),
    ("toarray", &[0]),
    ("splits", &[1, 2]),
    ("ascii", &[0]),
];

pub fn builtin_arity(name: &str) -> Option<&'static [usize]> {
    BUILTINS.iter().find(|(n, _)| *n == name).map(|(_, a)| *a)
}

/// Variables bound with `as`, `reduce` and `foreach`.
#[derive(Clone, Default)]
pub struct Vars(Option<Rc<(String, Value, Vars)>>);

impl Vars {
    fn bind(&self, name: &str, v: Value) -> Vars {
        Vars(Some(Rc::new((name.to_owned(), v, self.clone()))))
    }

    fn get(&self, name: &str) -> Option<&Value> {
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

const MAX_DEPTH: usize = 2000;

pub struct Eval<'a> {
    /// The record's recipe variables (`$file`, `$line`, `save`d values),
    /// visible to the filter when not shadowed by jq variables.
    pub env: Option<&'a Env>,
    pub depth: std::cell::Cell<usize>,
}

// ---------- value helpers ----------

pub fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

pub fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Int(_) | Value::Float(_) => "number",
        Value::Text(_) | Value::Bytes(_) => "string",
        Value::List(_) => "array",
        Value::Map(_) => "object",
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

/// A float result, as an integer when it is one exactly.
fn num_val(f: f64) -> Value {
    if f.fract() == 0.0 && f.abs() < 9.007_199_254_740_992e15 { Value::Int(f as i64) } else { Value::Float(f) }
}

pub fn to_json(v: &Value) -> String {
    v.to_json().to_string()
}

pub fn tostring(v: &Value) -> String {
    match v {
        Value::Text(s) => s.clone(),
        v => to_json(v),
    }
}

/// Short rendering of a value for error messages.
fn show(v: &Value) -> String {
    let s = to_json(v);
    if s.chars().count() > 20 { format!("{}...", s.chars().take(17).collect::<String>()) } else { s }
}

fn typed(v: &Value) -> String {
    format!("{} ({})", type_name(v), show(v))
}

fn rank(v: &Value) -> u8 {
    match v {
        Value::Null => 0,
        Value::Bool(false) => 1,
        Value::Bool(true) => 2,
        Value::Int(_) | Value::Float(_) => 3,
        Value::Text(_) | Value::Bytes(_) => 4,
        Value::List(_) => 5,
        Value::Map(_) => 6,
    }
}

/// jq's total order: null < false < true < numbers < strings < arrays < objects.
pub fn compare(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => x.cmp(y),
        (Value::Int(_) | Value::Float(_), Value::Int(_) | Value::Float(_)) => {
            num(a).unwrap().partial_cmp(&num(b).unwrap()).unwrap_or(Ordering::Equal)
        }
        (Value::Text(x), Value::Text(y)) => x.cmp(y),
        (Value::List(x), Value::List(y)) => {
            for (p, q) in x.iter().zip(y) {
                match compare(p, q) {
                    Ordering::Equal => {}
                    o => return o,
                }
            }
            x.len().cmp(&y.len())
        }
        (Value::Map(x), Value::Map(y)) => {
            let keys = x.keys().cmp(y.keys());
            if keys != Ordering::Equal {
                return keys;
            }
            for (p, q) in x.values().zip(y.values()) {
                match compare(p, q) {
                    Ordering::Equal => {}
                    o => return o,
                }
            }
            Ordering::Equal
        }
        _ => rank(a).cmp(&rank(b)),
    }
}

fn equal(a: &Value, b: &Value) -> bool {
    compare(a, b) == Ordering::Equal
}

fn index(t: &Value, k: &Value) -> R<Value> {
    match (t, k) {
        (Value::Null, Value::Text(_) | Value::Int(_) | Value::Float(_) | Value::Null) => Ok(Value::Null),
        (Value::Map(m), Value::Text(s)) => Ok(m.get(s).cloned().unwrap_or(Value::Null)),
        (Value::List(l), Value::Int(_) | Value::Float(_)) => {
            let n = num(k).unwrap().floor() as i64;
            let i = if n < 0 { n + l.len() as i64 } else { n };
            Ok(usize::try_from(i).ok().and_then(|i| l.get(i)).cloned().unwrap_or(Value::Null))
        }
        (_, Value::Text(s)) => err(format!("Cannot index {} with \"{s}\"", type_name(t))),
        _ => err(format!("Cannot index {} with {}", type_name(t), type_name(k))),
    }
}

fn slice_bounds(len: usize, from: &Value, to: &Value) -> R<(usize, usize)> {
    let len_f = len as f64;
    let clamp = |v: &Value, default: f64, round: fn(f64) -> f64| -> R<usize> {
        let f = match v {
            Value::Null => default,
            v => match num(v) {
                Some(f) => round(f),
                None => return err(format!("Start and end indices of a slice must be numbers, not {}", type_name(v))),
            },
        };
        let f = if f < 0.0 { f + len_f } else { f };
        Ok(f.clamp(0.0, len_f) as usize)
    };
    let a = clamp(from, 0.0, f64::floor)?;
    let b = clamp(to, len_f, f64::ceil)?;
    Ok((a, b.max(a)))
}

fn slice(t: &Value, from: &Value, to: &Value) -> R<Value> {
    match t {
        Value::Null => Ok(Value::Null),
        Value::List(l) => {
            let (a, b) = slice_bounds(l.len(), from, to)?;
            Ok(Value::List(l[a..b].to_vec()))
        }
        Value::Text(s) => {
            let chars: Vec<char> = s.chars().collect();
            let (a, b) = slice_bounds(chars.len(), from, to)?;
            Ok(Value::Text(chars[a..b].iter().collect()))
        }
        _ => err(format!("Cannot index {} with object", type_name(t))),
    }
}

fn iterate(t: &Value) -> R {
    match t {
        Value::List(l) => Ok(l.clone()),
        Value::Map(m) => Ok(m.values().cloned().collect()),
        _ => err(format!("Cannot iterate over {}", typed(t))),
    }
}

fn recurse_all(v: &Value, out: &mut Vec<Value>) {
    out.push(v.clone());
    match v {
        Value::List(l) => l.iter().for_each(|x| recurse_all(x, out)),
        Value::Map(m) => m.values().for_each(|x| recurse_all(x, out)),
        _ => {}
    }
}

fn deep_merge(mut a: BTreeMap<String, Value>, b: BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    for (k, v) in b {
        let merged = match (a.remove(&k), v) {
            (Some(Value::Map(x)), Value::Map(y)) => Value::Map(deep_merge(x, y)),
            (_, v) => v,
        };
        a.insert(k, merged);
    }
    a
}

fn arith(op: BinOp, l: Value, r: Value) -> R<Value> {
    use Value::*;
    let verb = match op {
        BinOp::Add => "added",
        BinOp::Sub => "subtracted",
        BinOp::Mul => "multiplied",
        BinOp::Div => "divided",
        BinOp::Mod => "divided (remainder)",
        _ => {
            let o = compare(&l, &r);
            return Ok(Bool(match op {
                BinOp::Eq => o == Ordering::Equal,
                BinOp::Ne => o != Ordering::Equal,
                BinOp::Lt => o == Ordering::Less,
                BinOp::Le => o != Ordering::Greater,
                BinOp::Gt => o == Ordering::Greater,
                _ => o != Ordering::Less,
            }));
        }
    };
    let fail = |l: &Value, r: &Value| err(format!("{} and {} cannot be {verb}", typed(l), typed(r)));
    match (op, l, r) {
        (BinOp::Add, Null, v) | (BinOp::Add, v, Null) => Ok(v),
        (op, Int(a), Int(b)) => match op {
            BinOp::Add => Ok(a.checked_add(b).map_or_else(|| num_val(a as f64 + b as f64), Int)),
            BinOp::Sub => Ok(a.checked_sub(b).map_or_else(|| num_val(a as f64 - b as f64), Int)),
            BinOp::Mul => Ok(a.checked_mul(b).map_or_else(|| num_val(a as f64 * b as f64), Int)),
            _ if b == 0 => err(format!("{a} and {b} cannot be {verb} because the divisor is zero")),
            BinOp::Div if a % b == 0 => Ok(Int(a / b)),
            BinOp::Div => Ok(Float(a as f64 / b as f64)),
            _ => Ok(Int(a.wrapping_rem(b))),
        },
        (op, l @ (Int(_) | Float(_)), r @ (Int(_) | Float(_))) => {
            let (a, b) = (num(&l).unwrap(), num(&r).unwrap());
            match op {
                BinOp::Add => Ok(num_val(a + b)),
                BinOp::Sub => Ok(num_val(a - b)),
                BinOp::Mul => Ok(num_val(a * b)),
                _ if b == 0.0 || (op == BinOp::Mod && b.trunc() == 0.0) => {
                    err(format!("{} and {} cannot be {verb} because the divisor is zero", show(&l), show(&r)))
                }
                BinOp::Div => Ok(num_val(a / b)),
                _ => Ok(Int((a.trunc() as i64).wrapping_rem(b.trunc() as i64))),
            }
        }
        (BinOp::Add, Text(a), Text(b)) => Ok(Text(a + &b)),
        (BinOp::Add, List(mut a), List(b)) => {
            a.extend(b);
            Ok(List(a))
        }
        (BinOp::Add, Map(mut a), Map(b)) => {
            a.extend(b);
            Ok(Map(a))
        }
        (BinOp::Sub, List(a), List(b)) => Ok(List(a.into_iter().filter(|x| !b.iter().any(|y| equal(x, y))).collect())),
        (BinOp::Mul, Map(a), Map(b)) => Ok(Map(deep_merge(a, b))),
        (BinOp::Mul, Text(s), n @ (Int(_) | Float(_))) | (BinOp::Mul, n @ (Int(_) | Float(_)), Text(s)) => {
            let n = num(&n).unwrap();
            if n <= 0.0 { Ok(Null) } else { Ok(Text(s.repeat((n.ceil() as usize).max(1)))) }
        }
        (BinOp::Div, Text(a), Text(b)) => Ok(split_str(&a, &b)),
        (_, l, r) => fail(&l, &r),
    }
}

fn split_str(s: &str, sep: &str) -> Value {
    if s.is_empty() {
        return Value::List(vec![]);
    }
    if sep.is_empty() {
        return Value::List(s.chars().map(|c| Value::Text(c.to_string())).collect());
    }
    Value::List(s.split(sep).map(Value::from).collect())
}

fn contains(a: &Value, b: &Value) -> R<bool> {
    Ok(match (a, b) {
        (Value::Map(x), Value::Map(y)) => {
            for (k, v) in y {
                match x.get(k) {
                    Some(av) if contains(av, v)? => {}
                    _ => return Ok(false),
                }
            }
            true
        }
        (Value::List(x), Value::List(y)) => {
            for v in y {
                let mut found = false;
                for av in x {
                    if contains(av, v)? {
                        found = true;
                        break;
                    }
                }
                if !found {
                    return Ok(false);
                }
            }
            true
        }
        (Value::Text(x), Value::Text(y)) => x.contains(y.as_str()),
        _ if rank(a) == rank(b) || (num(a).is_some() && num(b).is_some()) => equal(a, b),
        _ => return err(format!("{} and {} cannot have their containment checked", typed(a), typed(b))),
    })
}

/// Positions of `needle` in a string (in characters) or array (a sub-array,
/// or a single element). `None` for null input.
fn indices(hay: &Value, needle: &Value) -> R<Option<Vec<usize>>> {
    Ok(Some(match (hay, needle) {
        (Value::Null, _) | (_, Value::Null) => return Ok(None),
        (Value::Text(s), Value::Text(p)) => {
            if p.is_empty() {
                return Ok(None);
            }
            s.match_indices(p.as_str()).map(|(b, _)| s[..b].chars().count()).collect()
        }
        (Value::List(l), Value::List(p)) => {
            if p.is_empty() {
                return Ok(None);
            }
            (0..l.len().saturating_sub(p.len() - 1))
                .filter(|&i| l[i..i + p.len()].iter().zip(p).all(|(a, b)| equal(a, b)))
                .collect()
        }
        (Value::List(l), x) => (0..l.len()).filter(|&i| equal(&l[i], x)).collect(),
        (h, n) => return err(format!("Cannot determine the indices of {} in {}", typed(n), typed(h))),
    }))
}

fn has(t: &Value, k: &Value) -> R<bool> {
    match (t, k) {
        (Value::Map(m), Value::Text(s)) => Ok(m.contains_key(s)),
        (Value::List(l), Value::Int(_) | Value::Float(_)) => {
            let n = num(k).unwrap();
            Ok(n >= 0.0 && (n as usize) < l.len())
        }
        _ => err(format!("Cannot check whether {} has a {} key", type_name(t), type_name(k))),
    }
}

fn text(v: &Value, what: &str) -> R<String> {
    match v {
        Value::Text(s) => Ok(s.clone()),
        v => err(format!("{what} requires a string, not {}", typed(v))),
    }
}

/// Regex flags: a string, or null for none.
fn flags(v: &Value) -> R<String> {
    match v {
        Value::Null => Ok(String::new()),
        v => text(v, "regex flags"),
    }
}

fn list(v: &Value, what: &str) -> R<Vec<Value>> {
    match v {
        Value::List(l) => Ok(l.clone()),
        v => err(format!("{what} requires an array, not {}", typed(v))),
    }
}

fn flatten(l: Vec<Value>, depth: f64, out: &mut Vec<Value>) {
    for v in l {
        match v {
            Value::List(inner) if depth > 0.0 => flatten(inner, depth - 1.0, out),
            v => out.push(v),
        }
    }
}

fn getpath(v: &Value, path: &[Value]) -> R<Value> {
    let mut cur = v.clone();
    for k in path {
        if cur == Value::Null {
            return Ok(Value::Null);
        }
        cur = index(&cur, k)?;
    }
    Ok(cur)
}

fn setpath(v: Value, path: &[Value], new: Value) -> R<Value> {
    let Some((k, rest)) = path.split_first() else {
        return Ok(new);
    };
    match (v, k) {
        (v @ (Value::Null | Value::Map(_)), Value::Text(key)) => {
            let mut m = match v {
                Value::Map(m) => m,
                _ => BTreeMap::new(),
            };
            let child = m.remove(key).unwrap_or(Value::Null);
            m.insert(key.clone(), setpath(child, rest, new)?);
            Ok(Value::Map(m))
        }
        (v @ (Value::Null | Value::List(_)), Value::Int(_) | Value::Float(_)) => {
            let mut l = match v {
                Value::List(l) => l,
                _ => Vec::new(),
            };
            let n = num(k).unwrap().floor() as i64;
            let i = if n < 0 { n + l.len() as i64 } else { n };
            let Ok(i) = usize::try_from(i) else {
                return err("Out of bounds negative array index");
            };
            if i >= l.len() {
                if i > 10_000_000 {
                    return err("Array index too large");
                }
                l.resize(i + 1, Value::Null);
            }
            let child = std::mem::replace(&mut l[i], Value::Null);
            l[i] = setpath(child, rest, new)?;
            Ok(Value::List(l))
        }
        (v, k) => err(format!("Cannot update {} with {}", type_name(&v), type_name(k))),
    }
}

fn delpath(v: Value, path: &[Value]) -> R<Value> {
    let Some((k, rest)) = path.split_first() else {
        return Ok(Value::Null);
    };
    match (v, k) {
        (Value::Null, _) => Ok(Value::Null),
        (Value::Map(mut m), Value::Text(key)) => {
            if rest.is_empty() {
                m.remove(key);
            } else if let Some(child) = m.remove(key) {
                m.insert(key.clone(), delpath(child, rest)?);
            }
            Ok(Value::Map(m))
        }
        (Value::List(mut l), Value::Int(_) | Value::Float(_)) => {
            let n = num(k).unwrap().floor() as i64;
            let i = if n < 0 { n + l.len() as i64 } else { n };
            if let Ok(i) = usize::try_from(i)
                && i < l.len()
            {
                if rest.is_empty() {
                    l.remove(i);
                } else {
                    let child = std::mem::replace(&mut l[i], Value::Null);
                    l[i] = delpath(child, rest)?;
                }
            }
            Ok(Value::List(l))
        }
        (v, k) => err(format!("Cannot delete field at {} of {}", show(k), type_name(&v))),
    }
}

fn delpaths(mut v: Value, mut paths: Vec<Path>) -> R<Value> {
    // Delete deepest / highest-index paths first so earlier deletions don't shift later ones.
    paths.sort_by(|a, b| compare(&Value::List(b.clone()), &Value::List(a.clone())));
    for p in paths {
        v = delpath(v, &p)?;
    }
    Ok(v)
}

fn path_list(v: &Value) -> R<Path> {
    match v {
        Value::List(l) => Ok(l.clone()),
        v => err(format!("Path must be specified as an array, not {}", type_name(v))),
    }
}

fn all_paths(v: &Value, prefix: &mut Path, out: &mut Vec<(Path, Value)>) {
    match v {
        Value::List(l) => {
            for (i, x) in l.iter().enumerate() {
                prefix.push(Value::Int(i as i64));
                out.push((prefix.clone(), x.clone()));
                all_paths(x, prefix, out);
                prefix.pop();
            }
        }
        Value::Map(m) => {
            for (k, x) in m {
                prefix.push(Value::Text(k.clone()));
                out.push((prefix.clone(), x.clone()));
                all_paths(x, prefix, out);
                prefix.pop();
            }
        }
        _ => {}
    }
}

fn to_entries(v: &Value) -> R {
    match v {
        Value::Map(m) => Ok(m
            .iter()
            .map(|(k, v)| {
                Value::Map(BTreeMap::from([("key".into(), Value::Text(k.clone())), ("value".into(), v.clone())]))
            })
            .collect()),
        Value::List(l) => Ok(l
            .iter()
            .enumerate()
            .map(|(i, v)| {
                Value::Map(BTreeMap::from([("key".into(), Value::Int(i as i64)), ("value".into(), v.clone())]))
            })
            .collect()),
        v => err(format!("{} has no keys", typed(v))),
    }
}

fn from_entries(v: &Value) -> R<Value> {
    let mut out = BTreeMap::new();
    for e in list(v, "from_entries")? {
        let Value::Map(m) = &e else {
            return err(format!("Cannot use {} as an entry", typed(&e)));
        };
        let pick = |names: &[&str]| names.iter().find_map(|n| m.get(*n).filter(|v| **v != Value::Null)).cloned();
        let key = match pick(&["key", "k", "name", "Name", "Key", "K"]) {
            Some(Value::Text(s)) => s,
            Some(v @ (Value::Int(_) | Value::Float(_) | Value::Bool(_))) => to_json(&v),
            Some(v) => return err(format!("Cannot use {} as object key", typed(&v))),
            None => return err("Cannot use null as object key"),
        };
        out.insert(key, pick(&["value", "v", "Value", "V"]).unwrap_or(Value::Null));
    }
    Ok(Value::Map(out))
}

fn format(name: &str, v: &Value) -> R<String> {
    use data_encoding::{BASE32, BASE64, BASE64_NOPAD};
    let row = |sep: &str, quote: &dyn Fn(&str) -> String| -> R<String> {
        let items = list(v, &format!("@{name}"))?;
        let cells = items
            .iter()
            .map(|x| match x {
                Value::Text(s) => Ok(quote(s)),
                Value::Null => Ok(String::new()),
                Value::List(_) | Value::Map(_) => err(format!("{} is not valid in a {name} row", typed(x))),
                x => Ok(to_json(x)),
            })
            .collect::<R<Vec<_>>>()?;
        Ok(cells.join(sep))
    };
    Ok(match name {
        "text" => tostring(v),
        "json" => to_json(v),
        "csv" => row(",", &|s| format!("\"{}\"", s.replace('"', "\"\"")))?,
        "tsv" => {
            row("\t", &|s| s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r"))?
        }
        "html" => tostring(v)
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\'', "&#39;")
            .replace('"', "&quot;"),
        "uri" => {
            const KEEP: &percent_encoding::AsciiSet =
                &percent_encoding::NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
            percent_encoding::utf8_percent_encode(&tostring(v), KEEP).to_string()
        }
        "urid" => match percent_encoding::percent_decode_str(&tostring(v)).decode_utf8() {
            Ok(s) => s.into_owned(),
            Err(_) => return err(format!("{} is not a valid uri encoding", typed(v))),
        },
        "sh" => {
            let quote = |x: &Value| match x {
                Value::Text(s) => Ok(format!("'{}'", s.replace('\'', "'\\''"))),
                Value::List(_) | Value::Map(_) => err(format!("{} can not be escaped for shell", typed(x))),
                x => Ok(to_json(x)),
            };
            match v {
                Value::List(l) => l.iter().map(quote).collect::<R<Vec<_>>>()?.join(" "),
                v => quote(v)?,
            }
        }
        "base64" => BASE64.encode(tostring(v).as_bytes()),
        "base32" => BASE32.encode(tostring(v).as_bytes()),
        "base64d" | "base32d" => {
            let s = tostring(v);
            let s = s.trim_end_matches('=');
            let bytes = if name == "base64d" {
                BASE64_NOPAD.decode(s.as_bytes())
            } else {
                data_encoding::BASE32_NOPAD.decode(s.as_bytes())
            };
            match bytes {
                Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                Err(_) => return err(format!("{} is not valid {}", typed(v), &name[..6])),
            }
        }
        _ => return err(format!("{name} is not a valid format")),
    })
}

fn regex(re: &str, flags: &str) -> R<(Rc<regex::Regex>, bool)> {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static CACHE: RefCell<HashMap<(String, String), Rc<regex::Regex>>> = RefCell::default();
    }
    let mut prefix = String::new();
    let mut global = false;
    for f in flags.chars() {
        match f {
            'g' => global = true,
            'i' | 'x' | 's' | 'm' => prefix.push(f),
            'n' => {}
            _ => return err(format!("{flags} is not a valid modifier string")),
        }
    }
    let key = (re.to_owned(), prefix.clone());
    if let Some(r) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return Ok((r, global));
    }
    let pattern = if prefix.is_empty() { re.to_owned() } else { format!("(?{prefix}){re}") };
    let compiled = match regex::Regex::new(&pattern) {
        Ok(r) => Rc::new(r),
        Err(e) => return err(format!("{re} (at offset 0) is not a valid regex: {e}")),
    };
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 64 {
            c.clear();
        }
        c.insert(key, compiled.clone());
    });
    Ok((compiled, global))
}

fn captures_object(re: &regex::Regex, caps: &regex::Captures) -> Value {
    Value::Map(
        re.capture_names()
            .enumerate()
            .filter_map(|(i, n)| {
                n.map(|n| (n.to_owned(), caps.get(i).map_or(Value::Null, |m| Value::Text(m.as_str().to_owned()))))
            })
            .collect(),
    )
}

/// All combinations of the outputs of each argument.
fn product(lists: Vec<Vec<Value>>) -> Vec<Vec<Value>> {
    let mut out = vec![Vec::new()];
    for l in lists {
        out = out
            .into_iter()
            .flat_map(|prefix| l.iter().map(move |v| [prefix.clone(), vec![v.clone()]].concat()))
            .collect();
    }
    out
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

    fn first(&self, e: &Expr, input: &Value, vars: &Vars) -> R<Option<Value>> {
        Ok(self.eval(e, input, vars)?.into_iter().next())
    }

    fn eval_inner(&self, e: &Expr, input: &Value, vars: &Vars) -> R {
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

    fn eval_if(&self, branches: &[(Expr, Expr)], otherwise: Option<&Expr>, input: &Value, vars: &Vars) -> R {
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

    fn bind(&self, pat: &Pattern, v: &Value, vars: &Vars) -> R<Vec<Vars>> {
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
    fn paths(&self, e: &Expr, input: &Value, vars: &Vars) -> R<Vec<(Path, Value)>> {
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

    fn assign(&self, op: AssignOp, lhs: &Expr, rhs: &Expr, input: &Value, vars: &Vars) -> R {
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

    /// Evaluate value arguments against `input` and call `f` for every combination.
    fn with_args(&self, args: &[Expr], input: &Value, vars: &Vars, f: impl Fn(&[Value]) -> R<Value>) -> R {
        let lists = args.iter().map(|a| self.eval(a, input, vars)).collect::<R<Vec<_>>>()?;
        product(lists).iter().map(|combo| f(combo)).collect()
    }

    /// Sort keys: all outputs of `f` for each item.
    fn keyed(&self, f: &Expr, items: Vec<Value>, vars: &Vars) -> R<Vec<(Value, Value)>> {
        let mut keyed =
            items.into_iter().map(|x| Ok((Value::List(self.eval(f, &x, vars)?), x))).collect::<R<Vec<_>>>()?;
        keyed.sort_by(|a, b| compare(&a.0, &b.0));
        Ok(keyed)
    }

    fn call(&self, name: &str, args: &[Expr], input: &Value, vars: &Vars) -> R {
        use Value::*;
        let one = |v: Value| Ok(vec![v]);
        let number = |f: fn(f64) -> f64| match num(input) {
            Some(n) => Ok(vec![num_val(f(n))]),
            None => err(format!("{} number required", typed(input))),
        };
        let by_type = |pred: fn(&Value) -> bool| Ok(if pred(input) { vec![input.clone()] } else { vec![] });
        match (name, args) {
            ("empty", []) => Ok(vec![]),
            ("not", []) => one(Bool(!truthy(input))),
            ("length", []) => one(match input {
                Null => Int(0),
                Bool(_) => return err("boolean (true) has no length"),
                Int(i) => Int(i.abs()),
                Float(f) => num_val(f.abs()),
                Text(s) => Int(s.chars().count() as i64),
                Bytes(b) => Int(b.len() as i64),
                List(l) => Int(l.len() as i64),
                Map(m) => Int(m.len() as i64),
            }),
            ("utf8bytelength", []) => one(Int(text(input, "utf8bytelength")?.len() as i64)),
            ("keys" | "keys_unsorted", []) => one(match input {
                Map(m) => List(m.keys().map(|k| Text(k.clone())).collect()),
                List(l) => List((0..l.len() as i64).map(Int).collect()),
                v => return err(format!("{} has no keys", typed(v))),
            }),
            ("values", []) => by_type(|v| *v != Null),
            ("has", [_]) => self.with_args(args, input, vars, |a| has(input, &a[0]).map(Bool)),
            ("in", [_]) => self.with_args(args, input, vars, |a| has(&a[0], input).map(Bool)),
            ("contains", [_]) => self.with_args(args, input, vars, |a| contains(input, &a[0]).map(Bool)),
            ("inside", [_]) => self.with_args(args, input, vars, |a| contains(&a[0], input).map(Bool)),
            ("add", []) => {
                let items = if *input == Null { vec![] } else { iterate(input)? };
                one(items.into_iter().try_fold(Null, |acc, x| arith(BinOp::Add, acc, x))?)
            }
            ("add", [f]) => {
                one(self.eval(f, input, vars)?.into_iter().try_fold(Null, |acc, x| arith(BinOp::Add, acc, x))?)
            }
            ("any" | "all", _) => {
                let want_any = name == "any";
                let (items, cond) = match args {
                    [] => (iterate(input)?, None),
                    [f] => (iterate(input)?, Some(f)),
                    [g, f] => (self.eval(g, input, vars)?, Some(f)),
                    _ => unreachable!(),
                };
                for x in items {
                    let hit = match cond {
                        None => truthy(&x),
                        Some(f) => self.eval(f, &x, vars)?.iter().any(truthy),
                    };
                    if hit == want_any {
                        return one(Bool(want_any));
                    }
                }
                one(Bool(!want_any))
            }
            ("flatten", []) => {
                let mut out = Vec::new();
                flatten(list(input, "flatten")?, f64::INFINITY, &mut out);
                one(List(out))
            }
            ("flatten", [_]) => self.with_args(args, input, vars, |a| {
                let depth = num(&a[0]).unwrap_or(-1.0);
                if depth < 0.0 {
                    return err("flatten depth must not be negative");
                }
                let mut out = Vec::new();
                flatten(list(input, "flatten")?, depth, &mut out);
                Ok(List(out))
            }),
            ("range", _) => {
                let lists = args.iter().map(|a| self.eval(a, input, vars)).collect::<R<Vec<_>>>()?;
                let mut out = Vec::new();
                for combo in product(lists) {
                    let nums = combo.iter().map(|v| num(v).ok_or(())).collect::<Result<Vec<_>, _>>();
                    let Ok(nums) = nums else {
                        return err("Range bounds must be numeric");
                    };
                    let (from, to, step) = match nums.as_slice() {
                        [n] => (0.0, *n, 1.0),
                        [a, b] => (*a, *b, 1.0),
                        [a, b, s] => (*a, *b, *s),
                        _ => unreachable!(),
                    };
                    if step == 0.0 {
                        continue;
                    }
                    let mut x = from;
                    while (step > 0.0 && x < to) || (step < 0.0 && x > to) {
                        if out.len() >= 10_000_000 {
                            return err("range produces too many values");
                        }
                        out.push(num_val(x));
                        x += step;
                    }
                }
                Ok(out)
            }
            ("floor", []) => number(f64::floor),
            ("ceil", []) => number(f64::ceil),
            ("round", []) => number(f64::round),
            ("sqrt", []) => number(f64::sqrt),
            ("abs" | "fabs", []) => number(f64::abs),
            ("log", []) => number(f64::ln),
            ("exp", []) => number(f64::exp),
            ("pow", [_, _]) => self.with_args(args, input, vars, |a| match (num(&a[0]), num(&a[1])) {
                (Some(x), Some(y)) => Ok(num_val(x.powf(y))),
                _ => err("pow requires numbers"),
            }),
            ("tostring", []) => one(Text(tostring(input))),
            ("tonumber", []) => one(match input {
                Int(_) | Float(_) => input.clone(),
                Text(s) => match s.trim().parse::<i64>() {
                    Ok(i) => Int(i),
                    Err(_) => match s.trim().parse::<f64>() {
                        Ok(f) => num_val(f),
                        Err(_) => return err(format!("Cannot parse '{s}' as a number")),
                    },
                },
                v => return err(format!("{} cannot be parsed as a number", typed(v))),
            }),
            ("ascii_downcase", []) => one(Text(text(input, "ascii_downcase")?.to_ascii_lowercase())),
            ("ascii_upcase", []) => one(Text(text(input, "ascii_upcase")?.to_ascii_uppercase())),
            ("ltrimstr" | "rtrimstr", [_]) => self.with_args(args, input, vars, |a| {
                Ok(match (input, &a[0]) {
                    (Text(s), Text(p)) => {
                        let stripped =
                            if name == "ltrimstr" { s.strip_prefix(p.as_str()) } else { s.strip_suffix(p.as_str()) };
                        Text(stripped.unwrap_or(s).to_owned())
                    }
                    _ => input.clone(),
                })
            }),
            ("startswith" | "endswith", [_]) => self.with_args(args, input, vars, |a| match (input, &a[0]) {
                (Text(s), Text(p)) => {
                    Ok(Bool(if name == "startswith" { s.starts_with(p.as_str()) } else { s.ends_with(p.as_str()) }))
                }
                _ => err(format!("{name}() requires string inputs")),
            }),
            ("trim", []) => one(Text(text(input, "trim")?.trim().to_owned())),
            ("ltrim", []) => one(Text(text(input, "ltrim")?.trim_start().to_owned())),
            ("rtrim", []) => one(Text(text(input, "rtrim")?.trim_end().to_owned())),
            ("split", [_]) => self.with_args(args, input, vars, |a| match (input, &a[0]) {
                (Text(s), Text(sep)) => Ok(split_str(s, sep)),
                _ => err("split input and separator must be strings"),
            }),
            ("split" | "splits", _) => {
                let parts = self.with_args(args, input, vars, |a| {
                    let s = text(input, "split")?;
                    let flags = a.get(1).map(flags).transpose()?.unwrap_or_default();
                    let (re, _) = regex(&text(&a[0], "split")?, &flags)?;
                    Ok(List(re.split(&s).map(Value::from).collect()))
                })?;
                if name == "splits" {
                    parts.iter().map(iterate).collect::<R<Vec<_>>>().map(|v| v.concat())
                } else {
                    Ok(parts)
                }
            }
            ("join", [_]) => self.with_args(args, input, vars, |a| {
                let sep = text(&a[0], "join separator")?;
                let parts = iterate(input)?
                    .iter()
                    .map(|x| match x {
                        Null => Ok(String::new()),
                        Text(s) => Ok(s.clone()),
                        Int(_) | Float(_) | Bool(_) => Ok(to_json(x)),
                        x => err(format!("Cannot join with {}", type_name(x))),
                    })
                    .collect::<R<Vec<_>>>()?;
                Ok(Text(parts.join(&sep)))
            }),
            ("test" | "capture" | "scan", _) => {
                let lists = args.iter().map(|a| self.eval(a, input, vars)).collect::<R<Vec<_>>>()?;
                let s = text(input, name)?;
                let mut out = Vec::new();
                for combo in product(lists) {
                    let flags = combo.get(1).map(flags).transpose()?.unwrap_or_default();
                    let (re, global) = regex(&text(&combo[0], name)?, &flags)?;
                    match name {
                        "test" => out.push(Bool(re.is_match(&s))),
                        "capture" => {
                            for caps in re.captures_iter(&s).take(if global { usize::MAX } else { 1 }) {
                                out.push(captures_object(&re, &caps));
                            }
                        }
                        _ => {
                            for caps in re.captures_iter(&s) {
                                out.push(if re.captures_len() > 1 {
                                    List(
                                        (1..caps.len())
                                            .map(|i| caps.get(i).map_or(Null, |m| Text(m.as_str().to_owned())))
                                            .collect(),
                                    )
                                } else {
                                    Text(caps[0].to_owned())
                                });
                            }
                        }
                    }
                }
                Ok(out)
            }
            ("sub" | "gsub", [re, repl, rest @ ..]) => {
                let s = text(input, name)?;
                let mut out = Vec::new();
                for re_v in self.eval(re, input, vars)? {
                    let flags = match rest.first() {
                        Some(f) => self.first(f, input, vars)?.as_ref().map(flags).transpose()?.unwrap_or_default(),
                        None => String::new(),
                    };
                    let (re, global) = regex(&text(&re_v, name)?, &flags)?;
                    let global = global || name == "gsub";
                    let mut result = String::new();
                    let mut last = 0;
                    for caps in re.captures_iter(&s).take(if global { usize::MAX } else { 1 }) {
                        let m = caps.get(0).unwrap();
                        result.push_str(&s[last..m.start()]);
                        let replacement = match self.first(repl, &captures_object(&re, &caps), vars)? {
                            Some(Text(r)) => r,
                            Some(v) => return err(format!("{} cannot be added to a string", typed(&v))),
                            None => String::new(),
                        };
                        result.push_str(&replacement);
                        last = m.end();
                    }
                    result.push_str(&s[last..]);
                    out.push(Text(result));
                }
                Ok(out)
            }
            ("explode", []) => one(List(text(input, "explode")?.chars().map(|c| Int(c as i64)).collect())),
            ("implode", []) => one(Text(
                list(input, "implode")?
                    .iter()
                    .map(|c| num(c).and_then(|n| char::from_u32(n as u32)).ok_or(()))
                    .collect::<Result<String, _>>()
                    .or_else(|_| err("implode input must be an array of codepoints"))?,
            )),
            ("ascii", []) => {
                one(Text(num(input).and_then(|n| char::from_u32(n as u32)).map(String::from).unwrap_or_default()))
            }
            ("index" | "rindex" | "indices", [_]) => self.with_args(args, input, vars, |a| {
                let found = indices(input, &a[0])?;
                Ok(match name {
                    "indices" => found.map_or(Null, |f| List(f.into_iter().map(|i| Int(i as i64)).collect())),
                    "index" => found.and_then(|f| f.first().copied()).map_or(Null, |i| Int(i as i64)),
                    _ => found.and_then(|f| f.last().copied()).map_or(Null, |i| Int(i as i64)),
                })
            }),
            ("IN", [src]) => {
                let found = self.eval(src, input, vars)?.iter().any(|x| equal(x, input));
                one(Bool(found))
            }
            ("IN", [src, set]) => {
                let set = self.eval(set, input, vars)?;
                let found = self.eval(src, input, vars)?.iter().any(|x| set.iter().any(|y| equal(x, y)));
                one(Bool(found))
            }
            ("trimstr", [_]) => self.with_args(args, input, vars, |a| {
                Ok(match (input, &a[0]) {
                    (Text(s), Text(p)) => {
                        let s = s.strip_prefix(p.as_str()).unwrap_or(s);
                        Text(s.strip_suffix(p.as_str()).unwrap_or(s).to_owned())
                    }
                    _ => input.clone(),
                })
            }),
            ("skip", [n, f]) => {
                let mut out = Vec::new();
                for n in self.eval(n, input, vars)? {
                    let Some(n) = num(&n).filter(|n| *n >= 0.0) else {
                        return err("skip doesn't support negative count");
                    };
                    out.extend(self.eval(f, input, vars)?.into_iter().skip(n as usize));
                }
                Ok(out)
            }
            ("sort", []) => {
                let mut l = list(input, "sort")?;
                l.sort_by(compare);
                one(List(l))
            }
            ("sort_by", [f]) => {
                one(List(self.keyed(f, list(input, "sort_by")?, vars)?.into_iter().map(|(_, x)| x).collect()))
            }
            ("group_by" | "unique_by", [f]) => {
                let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
                for (k, x) in self.keyed(f, list(input, name)?, vars)? {
                    match groups.last_mut() {
                        Some((gk, g)) if equal(gk, &k) => g.push(x),
                        _ => groups.push((k, vec![x])),
                    }
                }
                one(List(
                    groups
                        .into_iter()
                        .map(|(_, mut g)| if name == "group_by" { List(g) } else { g.swap_remove(0) })
                        .collect(),
                ))
            }
            ("unique", []) => {
                let mut l = list(input, "unique")?;
                l.sort_by(compare);
                l.dedup_by(|a, b| equal(a, b));
                one(List(l))
            }
            ("min" | "max", []) => {
                let l = list(input, name)?;
                let pick = if name == "min" { l.into_iter().min_by(compare) } else { l.into_iter().max_by(compare) };
                one(pick.unwrap_or(Null))
            }
            ("min_by" | "max_by", [f]) => {
                let keyed = self.keyed(f, list(input, name)?, vars)?;
                let pick = if name == "min_by" { keyed.into_iter().next() } else { keyed.into_iter().last() };
                one(pick.map_or(Null, |(_, x)| x))
            }
            ("reverse", []) => one(match input {
                Null => List(vec![]),
                Text(s) => Text(s.chars().rev().collect()),
                v => List(list(v, "reverse")?.into_iter().rev().collect()),
            }),
            ("first", []) => one(index(input, &Int(0))?),
            ("last", []) => one(index(input, &Int(-1))?),
            ("first", [f]) => Ok(self.first(f, input, vars)?.into_iter().collect()),
            ("last", [f]) => Ok(self.eval(f, input, vars)?.pop().into_iter().collect()),
            ("nth", [_]) => self.with_args(args, input, vars, |a| index(input, &a[0])),
            ("nth", [n, f]) => {
                let mut out = Vec::new();
                for n in self.eval(n, input, vars)? {
                    let Some(n) = num(&n).filter(|n| *n >= 0.0) else {
                        return err("Out of bounds negative array index");
                    };
                    out.extend(self.eval(f, input, vars)?.into_iter().nth(n as usize));
                }
                Ok(out)
            }
            ("limit", [n, f]) => {
                let mut out = Vec::new();
                for n in self.eval(n, input, vars)? {
                    let n = num(&n).unwrap_or(0.0).max(0.0) as usize;
                    if n > 0 {
                        out.extend(self.eval(f, input, vars)?.into_iter().take(n));
                    }
                }
                Ok(out)
            }
            ("until", [cond, update]) => {
                let mut x = input.clone();
                for _ in 0..1_000_000 {
                    if self.first(cond, &x, vars)?.is_some_and(|c| truthy(&c)) {
                        return one(x);
                    }
                    match self.first(update, &x, vars)? {
                        Some(next) => x = next,
                        None => return Ok(vec![]),
                    }
                }
                err("until did not terminate")
            }
            ("to_entries", []) => one(List(to_entries(input)?)),
            ("from_entries", []) => one(from_entries(input)?),
            ("with_entries", [f]) => {
                let mut mapped = Vec::new();
                for e in to_entries(input)? {
                    mapped.extend(self.eval(f, &e, vars)?);
                }
                one(from_entries(&List(mapped))?)
            }
            ("map", [f]) => {
                let mut out = Vec::new();
                for x in iterate(input)? {
                    out.extend(self.eval(f, &x, vars)?);
                }
                one(List(out))
            }
            ("map_values", [f]) => one(match input {
                Map(m) => {
                    let mut out = BTreeMap::new();
                    for (k, v) in m {
                        if let Some(new) = self.first(f, v, vars)? {
                            out.insert(k.clone(), new);
                        }
                    }
                    Map(out)
                }
                List(l) => List(
                    l.iter().map(|v| self.first(f, v, vars)).collect::<R<Vec<_>>>()?.into_iter().flatten().collect(),
                ),
                v => return err(format!("Cannot iterate over {}", typed(v))),
            }),
            ("select", [f]) => {
                Ok(self.eval(f, input, vars)?.iter().filter(|c| truthy(c)).map(|_| input.clone()).collect())
            }
            ("recurse", []) => {
                let mut out = Vec::new();
                recurse_all(input, &mut out);
                Ok(out)
            }
            ("recurse", [f]) => {
                let mut out = Vec::new();
                self.recurse_with(f, input, vars, &mut out)?;
                Ok(out)
            }
            ("walk", [f]) => self.walk(f, input, vars),
            ("tojson", []) => one(Text(to_json(input))),
            ("fromjson", []) => {
                let s = text(input, "fromjson")?;
                match serde_json::from_str(&s) {
                    Ok(j) => one(Value::from_json(j)),
                    Err(e) => err(format!("{s} (while parsing '{s}'): {e}")),
                }
            }
            ("type", []) => one(Text(type_name(input).into())),
            ("arrays", []) => by_type(|v| matches!(v, List(_))),
            ("objects", []) => by_type(|v| matches!(v, Map(_))),
            ("iterables", []) => by_type(|v| matches!(v, List(_) | Map(_))),
            ("booleans", []) => by_type(|v| matches!(v, Bool(_))),
            ("numbers", []) => by_type(|v| matches!(v, Int(_) | Float(_))),
            ("strings", []) => by_type(|v| matches!(v, Text(_))),
            ("nulls", []) => by_type(|v| matches!(v, Null)),
            ("scalars", []) => by_type(|v| !matches!(v, List(_) | Map(_))),
            ("error", []) => Err(JqError(input.clone())),
            ("error", [m]) => match self.first(m, input, vars)? {
                Some(m) => Err(JqError(m)),
                None => Ok(vec![]),
            },
            ("isempty", [f]) => one(Bool(self.eval(f, input, vars)?.is_empty())),
            ("getpath", [_]) => self.with_args(args, input, vars, |a| getpath(input, &path_list(&a[0])?)),
            ("setpath", [_, _]) => {
                self.with_args(args, input, vars, |a| setpath(input.clone(), &path_list(&a[0])?, a[1].clone()))
            }
            ("delpaths", [_]) => self.with_args(args, input, vars, |a| {
                let paths = list(&a[0], "delpaths")?.iter().map(path_list).collect::<R<Vec<_>>>()?;
                delpaths(input.clone(), paths)
            }),
            ("del", [f]) => {
                let paths = self.paths(f, input, vars)?.into_iter().map(|(p, _)| p).collect();
                one(delpaths(input.clone(), paths)?)
            }
            ("path", [f]) => Ok(self.paths(f, input, vars)?.into_iter().map(|(p, _)| List(p)).collect()),
            ("paths", []) => {
                let mut out = Vec::new();
                all_paths(input, &mut vec![], &mut out);
                Ok(out.into_iter().map(|(p, _)| List(p)).collect())
            }
            ("paths", [f]) => {
                let mut all = Vec::new();
                all_paths(input, &mut vec![], &mut all);
                let mut out = Vec::new();
                for (p, v) in all {
                    if self.eval(f, &v, vars)?.iter().any(truthy) {
                        out.push(List(p));
                    }
                }
                Ok(out)
            }
            ("leaf_paths", []) => {
                let mut all = Vec::new();
                all_paths(input, &mut vec![], &mut all);
                Ok(all.into_iter().filter(|(_, v)| !matches!(v, List(_) | Map(_))).map(|(p, _)| List(p)).collect())
            }
            ("pick", [f]) => {
                let mut out = Null;
                for (p, _) in self.paths(f, input, vars)? {
                    out = setpath(out, &p, getpath(input, &p)?)?;
                }
                one(out)
            }
            ("toarray", []) => one(match input {
                List(_) => input.clone(),
                v => List(vec![v.clone()]),
            }),
            _ => err(format!("{name}/{} is not defined", args.len())),
        }
    }

    fn recurse_with(&self, f: &Expr, v: &Value, vars: &Vars, out: &mut Vec<Value>) -> R<()> {
        if out.len() > 10_000_000 {
            return err("recurse produced too many values");
        }
        out.push(v.clone());
        for x in self.eval(f, v, vars)? {
            let depth = self.depth.get();
            if depth > MAX_DEPTH {
                return err("filter recursion is too deep");
            }
            self.depth.set(depth + 1);
            let res = self.recurse_with(f, &x, vars, out);
            self.depth.set(depth);
            res?;
        }
        Ok(())
    }

    fn walk(&self, f: &Expr, v: &Value, vars: &Vars) -> R {
        let inner = match v {
            Value::List(l) => {
                let mut out = Vec::new();
                for x in l {
                    out.extend(self.walk(f, x, vars)?);
                }
                Value::List(out)
            }
            Value::Map(m) => {
                let mut out = BTreeMap::new();
                for (k, x) in m {
                    if let Some(new) = self.walk(f, x, vars)?.into_iter().next() {
                        out.insert(k.clone(), new);
                    }
                }
                Value::Map(out)
            }
            v => v.clone(),
        };
        self.eval(f, &inner, vars)
    }
}
