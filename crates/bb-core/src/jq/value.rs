//! Value helpers for the jq evaluator and builtins: comparison,
//! arithmetic, indexing, paths, `@format`s and regexes.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::eval::{Path, R, err};
use super::parse::BinOp;
use crate::Value;

/// Supported `@format`s.
pub const FORMATS: &[&str] =
    &["text", "json", "csv", "tsv", "html", "uri", "urid", "sh", "base64", "base64d", "base32", "base32d"];

pub(super) fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

pub(super) fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Int(_) | Value::Float(_) => "number",
        Value::Text(_) | Value::Bytes(_) => "string",
        Value::List(_) => "array",
        Value::Map(_) => "object",
    }
}

pub(super) fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

/// A float result, as an integer when it is one exactly.
pub(super) fn num_val(f: f64) -> Value {
    if f.fract() == 0.0 && f.abs() < 9.007_199_254_740_992e15 { Value::Int(f as i64) } else { Value::Float(f) }
}

pub(super) fn to_json(v: &Value) -> String {
    v.to_json().to_string()
}

pub(super) fn tostring(v: &Value) -> String {
    match v {
        Value::Text(s) => s.clone(),
        v => to_json(v),
    }
}

/// Short rendering of a value for error messages.
pub(super) fn show(v: &Value) -> String {
    let s = to_json(v);
    if s.chars().count() > 20 { format!("{}...", s.chars().take(17).collect::<String>()) } else { s }
}

pub(super) fn typed(v: &Value) -> String {
    format!("{} ({})", type_name(v), show(v))
}

pub(super) fn rank(v: &Value) -> u8 {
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
pub(super) fn compare(a: &Value, b: &Value) -> Ordering {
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

pub(super) fn equal(a: &Value, b: &Value) -> bool {
    compare(a, b) == Ordering::Equal
}

pub(super) fn index(t: &Value, k: &Value) -> R<Value> {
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

pub(super) fn slice_bounds(len: usize, from: &Value, to: &Value) -> R<(usize, usize)> {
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

pub(super) fn slice(t: &Value, from: &Value, to: &Value) -> R<Value> {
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

pub(super) fn iterate(t: &Value) -> R {
    match t {
        Value::List(l) => Ok(l.clone()),
        Value::Map(m) => Ok(m.values().cloned().collect()),
        _ => err(format!("Cannot iterate over {}", typed(t))),
    }
}

pub(super) fn recurse_all(v: &Value, out: &mut Vec<Value>) {
    out.push(v.clone());
    match v {
        Value::List(l) => l.iter().for_each(|x| recurse_all(x, out)),
        Value::Map(m) => m.values().for_each(|x| recurse_all(x, out)),
        _ => {}
    }
}

pub(super) fn deep_merge(mut a: BTreeMap<String, Value>, b: BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    for (k, v) in b {
        let merged = match (a.remove(&k), v) {
            (Some(Value::Map(x)), Value::Map(y)) => Value::Map(deep_merge(x, y)),
            (_, v) => v,
        };
        a.insert(k, merged);
    }
    a
}

pub(super) fn arith(op: BinOp, l: Value, r: Value) -> R<Value> {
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

pub(super) fn split_str(s: &str, sep: &str) -> Value {
    if s.is_empty() {
        return Value::List(vec![]);
    }
    if sep.is_empty() {
        return Value::List(s.chars().map(|c| Value::Text(c.to_string())).collect());
    }
    Value::List(s.split(sep).map(Value::from).collect())
}

pub(super) fn contains(a: &Value, b: &Value) -> R<bool> {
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
pub(super) fn indices(hay: &Value, needle: &Value) -> R<Option<Vec<usize>>> {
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

pub(super) fn has(t: &Value, k: &Value) -> R<bool> {
    match (t, k) {
        (Value::Map(m), Value::Text(s)) => Ok(m.contains_key(s)),
        (Value::List(l), Value::Int(_) | Value::Float(_)) => {
            let n = num(k).unwrap();
            Ok(n >= 0.0 && (n as usize) < l.len())
        }
        _ => err(format!("Cannot check whether {} has a {} key", type_name(t), type_name(k))),
    }
}

pub(super) fn text(v: &Value, what: &str) -> R<String> {
    match v {
        Value::Text(s) => Ok(s.clone()),
        v => err(format!("{what} requires a string, not {}", typed(v))),
    }
}

/// Regex flags: a string, or null for none.
pub(super) fn flags(v: &Value) -> R<String> {
    match v {
        Value::Null => Ok(String::new()),
        v => text(v, "regex flags"),
    }
}

pub(super) fn list(v: &Value, what: &str) -> R<Vec<Value>> {
    match v {
        Value::List(l) => Ok(l.clone()),
        v => err(format!("{what} requires an array, not {}", typed(v))),
    }
}

pub(super) fn flatten(l: Vec<Value>, depth: f64, out: &mut Vec<Value>) {
    for v in l {
        match v {
            Value::List(inner) if depth > 0.0 => flatten(inner, depth - 1.0, out),
            v => out.push(v),
        }
    }
}

pub(super) fn getpath(v: &Value, path: &[Value]) -> R<Value> {
    let mut cur = v.clone();
    for k in path {
        if cur == Value::Null {
            return Ok(Value::Null);
        }
        cur = index(&cur, k)?;
    }
    Ok(cur)
}

pub(super) fn setpath(v: Value, path: &[Value], new: Value) -> R<Value> {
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

pub(super) fn delpath(v: Value, path: &[Value]) -> R<Value> {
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

pub(super) fn delpaths(mut v: Value, mut paths: Vec<Path>) -> R<Value> {
    // Delete deepest / highest-index paths first so earlier deletions don't shift later ones.
    paths.sort_by(|a, b| compare(&Value::List(b.clone()), &Value::List(a.clone())));
    for p in paths {
        v = delpath(v, &p)?;
    }
    Ok(v)
}

pub(super) fn path_list(v: &Value) -> R<Path> {
    match v {
        Value::List(l) => Ok(l.clone()),
        v => err(format!("Path must be specified as an array, not {}", type_name(v))),
    }
}

pub(super) fn all_paths(v: &Value, prefix: &mut Path, out: &mut Vec<(Path, Value)>) {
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

pub(super) fn to_entries(v: &Value) -> R {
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

pub(super) fn from_entries(v: &Value) -> R<Value> {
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

pub(super) fn format(name: &str, v: &Value) -> R<String> {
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

pub(super) fn regex(re: &str, flags: &str) -> R<(Rc<regex::Regex>, bool)> {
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

pub(super) fn captures_object(re: &regex::Regex, caps: &regex::Captures) -> Value {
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
pub(super) fn product(lists: Vec<Vec<Value>>) -> Vec<Vec<Value>> {
    let mut out = vec![Vec::new()];
    for l in lists {
        out = out
            .into_iter()
            .flat_map(|prefix| l.iter().map(move |v| [prefix.clone(), vec![v.clone()]].concat()))
            .collect();
    }
    out
}
