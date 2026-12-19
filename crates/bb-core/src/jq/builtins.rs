//! jq's builtin functions: the table of names and argument counts the
//! parser checks calls against, and [`Eval::call`], which runs them.

use std::collections::BTreeMap;

use super::eval::{Eval, JqError, MAX_DEPTH, R, Vars, err};
use super::parse::{BinOp, Expr};
use super::value::{
    all_paths, arith, captures_object, compare, contains, delpaths, equal, flags, flatten, from_entries, getpath, has,
    index, indices, iterate, list, num, num_val, path_list, product, recurse_all, regex, setpath, split_str, text,
    to_entries, to_json, tostring, truthy, type_name, typed,
};
use crate::Value;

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

impl Eval<'_> {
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

    pub(super) fn call(&self, name: &str, args: &[Expr], input: &Value, vars: &Vars) -> R {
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
