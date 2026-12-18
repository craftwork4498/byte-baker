use std::cmp::Ordering;

use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "first",
        category: Category::List,
        description: "First item of a list.",
        args: &[],
        input: Kind::List,
        output: Kind::Any,
        run: Runner::Sync(|v, _| nth_of(v.into_list()?, 0)),
    },
    OpDef {
        name: "last",
        category: Category::List,
        description: "Last item of a list.",
        args: &[],
        input: Kind::List,
        output: Kind::Any,
        run: Runner::Sync(|v, _| nth_of(v.into_list()?, -1)),
    },
    OpDef {
        name: "nth",
        category: Category::List,
        description: "Item at an index (negative counts from the end).",
        args: &[ArgSpec::int("index", 0, "Index")],
        input: Kind::List,
        output: Kind::Any,
        run: Runner::Sync(|v, a| nth_of(v.into_list()?, a.int("index"))),
    },
    OpDef {
        name: "slice",
        category: Category::List,
        description: "Sub-list from start (inclusive) to end (exclusive; 0 = to the end). Negative indexes count from the end.",
        args: &[ArgSpec::int("start", 0, "Start index"), ArgSpec::int("end", 0, "End index (0 = end)")],
        input: Kind::List,
        output: Kind::List,
        run: Runner::Sync(slice),
    },
    OpDef {
        name: "count",
        category: Category::List,
        description: "Number of items in a list.",
        args: &[],
        input: Kind::List,
        output: Kind::Number,
        run: Runner::Sync(|v, _| Ok(Value::from(v.into_list()?.len()))),
    },
    OpDef {
        name: "unique",
        category: Category::List,
        description: "Remove duplicate items, keeping the first occurrence.",
        args: &[],
        input: Kind::List,
        output: Kind::List,
        run: Runner::Sync(unique),
    },
    OpDef {
        name: "union",
        category: Category::List,
        description: "Items in any of the lists, in order of first appearance, without duplicates. Takes a list of lists, such as the output of fork.",
        args: &[],
        input: Kind::List,
        output: Kind::List,
        run: Runner::Sync(|v, _| set_op(v, SetOp::Union)),
    },
    OpDef {
        name: "intersection",
        category: Category::List,
        description: "Items in every list, in the order of the first list, without duplicates. Takes a list of lists, such as the output of fork.",
        args: &[],
        input: Kind::List,
        output: Kind::List,
        run: Runner::Sync(|v, _| set_op(v, SetOp::Intersection)),
    },
    OpDef {
        name: "difference",
        category: Category::List,
        description: "Items of the first list that are in none of the others, without duplicates. Takes a list of lists, such as the output of fork.",
        args: &[],
        input: Kind::List,
        output: Kind::List,
        run: Runner::Sync(|v, _| set_op(v, SetOp::Difference)),
    },
    OpDef {
        name: "symmetric_difference",
        category: Category::List,
        description: "Items in exactly one of the lists, in order of first appearance. Takes a list of lists, such as the output of fork.",
        args: &[],
        input: Kind::List,
        output: Kind::List,
        run: Runner::Sync(|v, _| set_op(v, SetOp::SymmetricDifference)),
    },
    OpDef {
        name: "sort",
        category: Category::List,
        description: "Sort a list. Numbers sort numerically, everything else by text; numeric=true parses text as numbers (like sort -n). Stable: equal keys keep their order, also with reverse=true (like sort -s).",
        args: &[
            ArgSpec::bool("reverse", false, "Descending order"),
            ArgSpec::bool("numeric", false, "Compare as numbers (non-numbers sort last)"),
            ArgSpec::text("by", "", "Path of the sort key within each item, e.g. \"1\" or \"count\""),
        ],
        input: Kind::List,
        output: Kind::List,
        run: Runner::Sync(sort),
    },
    OpDef {
        name: "flatten",
        category: Category::List,
        description: "Flatten one level of nested lists.",
        args: &[],
        input: Kind::List,
        output: Kind::List,
        run: Runner::Sync(|v, _| {
            Ok(Value::List(
                v.into_list()?
                    .into_iter()
                    .flat_map(|x| match x {
                        Value::List(l) => l,
                        x => vec![x],
                    })
                    .collect(),
            ))
        }),
    },
    OpDef {
        name: "frequencies",
        category: Category::List,
        description: "Count occurrences (like sort | uniq -c). Returns a list of {value, count}, most common first.",
        args: &[ArgSpec::text("by", "", "Path of the key within each item (empty = the item itself)")],
        input: Kind::List,
        output: Kind::List,
        run: Runner::Sync(frequencies),
    },
    OpDef {
        name: "collect",
        category: Category::List,
        description: "Gather records: with `bytebaker run --lines` (or several files) the steps before run on each record, \
                      in parallel, and the steps after run once on the list of their results (like awk's END). \
                      Unlike --slurp, the input is never held in memory whole. On a single value it makes a one-item list.",
        args: &[],
        input: Kind::Any,
        output: Kind::List,
        run: Runner::Sync(|v, _| Ok(Value::List(vec![v]))),
    },
    OpDef {
        name: "aggregate",
        category: Category::List,
        description: "Group items by a key and fold each group's values in one pass (like awk '{s[$1] += $2}'). \
                      Returns a list of {key, value}, in first-seen key order.",
        args: &[
            ArgSpec::text("by", "", "Path of the group key within each item (empty = one group)"),
            ArgSpec::text("value", "", "Path of the value within each item (empty = the item itself)"),
            ArgSpec::choice(
                "using",
                &["sum", "count", "min", "max", "mean", "first", "last", "list", "unique"],
                "sum",
                "How each group's values are combined",
            ),
        ],
        input: Kind::List,
        output: Kind::List,
        run: Runner::Sync(aggregate),
    },
    OpDef {
        name: "group_by",
        category: Category::List,
        description: "Group items into a map keyed by a field (path within each item, e.g. \"0\" or \"host\").",
        args: &[ArgSpec::text_req("by", "Path of the key within each item")],
        input: Kind::List,
        output: Kind::Map,
        run: Runner::Sync(group_by),
    },
];

fn resolve(len: usize, i: i64) -> Option<usize> {
    let i = if i < 0 { len as i64 + i } else { i };
    usize::try_from(i).ok().filter(|&i| i < len)
}

fn nth_of(mut l: Vec<Value>, i: i64) -> Result<Value> {
    let len = l.len();
    resolve(len, i)
        .map(|i| l.swap_remove(i))
        .ok_or_else(|| Error::op(format!("index {i} out of range for list of {len}")))
}

fn slice(v: Value, a: &Args) -> Result<Value> {
    let l = v.into_list()?;
    let len = l.len() as i64;
    let norm = |i: i64| if i < 0 { (len + i).max(0) } else { i.min(len) } as usize;
    let start = norm(a.int("start"));
    let end = match a.int("end") {
        0 => l.len(),
        e => norm(e),
    };
    Ok(Value::List(if start < end { l[start..end].to_vec() } else { vec![] }))
}

fn unique(v: Value, _: &Args) -> Result<Value> {
    let mut seen = std::collections::HashSet::new();
    Ok(Value::List(v.into_list()?.into_iter().filter(|x| seen.insert(item_key(x))).collect()))
}

/// A hashable key that tells items apart exactly as `==` does (so 1 and "1"
/// differ): their JSON form, which includes the type.
fn item_key(x: &Value) -> String {
    serde_json::to_string(x).unwrap_or_else(|_| format!("{x:?}"))
}

#[derive(Clone, Copy)]
enum SetOp {
    Union,
    Intersection,
    Difference,
    SymmetricDifference,
}

fn set_op(v: Value, op: SetOp) -> Result<Value> {
    use std::collections::{HashMap, HashSet};
    let key = item_key;
    let lists = v
        .into_list()?
        .into_iter()
        .map(|l| l.into_list().map_err(|_| Error::op("expected a list of lists")))
        .collect::<Result<Vec<_>>>()?;
    let total = lists.len();
    // How many lists each item appears in, and whether it is in the first.
    let mut seen_in: HashMap<String, usize> = HashMap::new();
    let mut in_first: HashSet<String> = HashSet::new();
    let mut order: Vec<(String, Value)> = Vec::new();
    for (i, list) in lists.into_iter().enumerate() {
        let mut this: HashSet<String> = HashSet::new();
        for x in list {
            let k = key(&x);
            if !this.insert(k.clone()) {
                continue;
            }
            if i == 0 {
                in_first.insert(k.clone());
            }
            let count = seen_in.entry(k.clone()).or_insert(0);
            if *count == 0 {
                order.push((k, x));
            }
            *count += 1;
        }
    }
    let keep = |k: &str| {
        let n = seen_in[k];
        match op {
            SetOp::Union => true,
            SetOp::Intersection => n == total,
            SetOp::Difference => n == 1 && in_first.contains(k),
            SetOp::SymmetricDifference => n == 1,
        }
    };
    Ok(Value::List(order.into_iter().filter(|(k, _)| keep(k)).map(|(_, x)| x).collect()))
}

fn cmp(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Int(_) | Value::Float(_), Value::Int(_) | Value::Float(_)) => {
            a.as_f64().unwrap_or(0.0).total_cmp(&b.as_f64().unwrap_or(0.0))
        }
        _ => a.render_bytes(false).cmp(&b.render_bytes(false)),
    }
}

fn sort(v: Value, a: &Args) -> Result<Value> {
    let mut l = v.into_list()?;
    let by = a.str("by");
    let reverse = a.bool("reverse");
    // Reversing the comparison (not the result) keeps ties in input order,
    // like `sort -rs`.
    let dir = |o: Ordering| if reverse { o.reverse() } else { o };
    if a.bool("numeric") {
        // Keys are worked out once per item, not once per comparison.
        let mut keyed: Vec<(NumKey, Value)> = l
            .into_iter()
            .map(|x| {
                let k = if by.is_empty() { Some(&x) } else { super::data::get_path(&x, by) };
                let num = k.and_then(|k| k.as_f64().ok()).filter(|f| !f.is_nan());
                let key = match num {
                    Some(f) => NumKey::Num(f),
                    None => NumKey::Other(k.cloned().unwrap_or(Value::Null)),
                };
                (key, x)
            })
            .collect();
        keyed.sort_by(|(p, _), (q, _)| {
            dir(match (p, q) {
                (NumKey::Num(p), NumKey::Num(q)) => p.total_cmp(q),
                (NumKey::Num(_), NumKey::Other(_)) => Ordering::Less,
                (NumKey::Other(_), NumKey::Num(_)) => Ordering::Greater,
                (NumKey::Other(p), NumKey::Other(q)) => cmp(p, q),
            })
        });
        l = keyed.into_iter().map(|(_, x)| x).collect();
    } else if by.is_empty() {
        l.sort_by(|x, y| dir(cmp(x, y)));
    } else {
        let mut keyed: Vec<(Value, Value)> = l.into_iter().map(|x| (key_of(&x, by), x)).collect();
        keyed.sort_by(|(p, _), (q, _)| dir(cmp(p, q)));
        l = keyed.into_iter().map(|(_, x)| x).collect();
    }
    Ok(Value::List(l))
}

/// A numeric sort key: numbers first, then everything else in text order.
enum NumKey {
    Num(f64),
    Other(Value),
}

fn key_of(item: &Value, by: &str) -> Value {
    if by.is_empty() { item.clone() } else { super::data::get_path(item, by).cloned().unwrap_or(Value::Null) }
}

fn key_text(v: Value) -> String {
    match v {
        Value::Text(s) => s,
        other => String::from_utf8_lossy(&other.render_bytes(false)).into_owned(),
    }
}

fn frequencies(v: Value, a: &Args) -> Result<Value> {
    let mut counts: Vec<(Value, i64)> = Vec::new();
    let mut index: std::collections::HashMap<Vec<u8>, usize> = std::collections::HashMap::new();
    for item in v.into_list()? {
        let k = key_of(&item, a.str("by"));
        let id = k.render_bytes(false);
        match index.get(&id) {
            Some(&i) => counts[i].1 += 1,
            None => {
                index.insert(id, counts.len());
                counts.push((k, 1));
            }
        }
    }
    // Stable: ties keep first-seen order.
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    Ok(Value::List(
        counts
            .into_iter()
            .map(|(value, count)| {
                Value::Map(std::collections::BTreeMap::from([
                    ("value".to_string(), value),
                    ("count".to_string(), Value::Int(count)),
                ]))
            })
            .collect(),
    ))
}

enum Acc {
    Num(f64),
    Count(i64),
    Mean(f64, i64),
    One(Value),
    List(Vec<Value>),
    Unique(Vec<Value>, std::collections::HashSet<String>),
}

impl Acc {
    fn new(using: &str, v: Value) -> Result<Acc> {
        Ok(match using {
            "sum" | "min" | "max" => Acc::Num(v.as_f64()?),
            "count" => Acc::Count(1),
            "mean" => Acc::Mean(v.as_f64()?, 1),
            "first" | "last" => Acc::One(v),
            "list" => Acc::List(vec![v]),
            _ => Acc::Unique(vec![], Default::default()).add(using, v)?,
        })
    }

    fn add(mut self, using: &str, v: Value) -> Result<Acc> {
        match (&mut self, using) {
            (Acc::Num(s), "sum") => *s += v.as_f64()?,
            (Acc::Num(s), "min") => *s = s.min(v.as_f64()?),
            (Acc::Num(s), "max") => *s = s.max(v.as_f64()?),
            (Acc::Count(n), _) => *n += 1,
            (Acc::Mean(s, n), _) => {
                *s += v.as_f64()?;
                *n += 1;
            }
            (Acc::One(_), "first") => {}
            (Acc::One(x), _) => *x = v,
            (Acc::List(l), _) => l.push(v),
            (Acc::Unique(l, seen), _) => {
                if seen.insert(item_key(&v)) {
                    l.push(v);
                }
            }
            _ => unreachable!(),
        }
        Ok(self)
    }

    fn finish(self) -> Value {
        match self {
            Acc::Num(x) => super::math::num(x),
            Acc::Count(n) => Value::Int(n),
            Acc::Mean(s, n) => super::math::num(s / n as f64),
            Acc::One(v) => v,
            Acc::List(l) | Acc::Unique(l, _) => Value::List(l),
        }
    }
}

fn aggregate(v: Value, a: &Args) -> Result<Value> {
    let (by, path, using) = (a.str("by"), a.str("value"), a.str("using"));
    let mut groups: Vec<(Value, Option<Acc>)> = Vec::new();
    let mut index: std::collections::HashMap<Vec<u8>, usize> = std::collections::HashMap::new();
    for item in v.into_list()? {
        let k = if by.is_empty() { Value::Null } else { key_of(&item, by) };
        let val = if path.is_empty() { item } else { key_of(&item, path) };
        let i = *index.entry(k.render_bytes(false)).or_insert_with(|| {
            groups.push((k, None));
            groups.len() - 1
        });
        let acc = &mut groups[i].1;
        *acc = Some(match acc.take() {
            None => Acc::new(using, val)?,
            Some(acc) => acc.add(using, val)?,
        });
    }
    Ok(Value::List(
        groups
            .into_iter()
            .map(|(key, acc)| {
                Value::Map(std::collections::BTreeMap::from([
                    ("key".to_string(), key),
                    ("value".to_string(), acc.map_or(Value::Null, Acc::finish)),
                ]))
            })
            .collect(),
    ))
}

fn group_by(v: Value, a: &Args) -> Result<Value> {
    let mut out: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
    for item in v.into_list()? {
        let k = key_text(key_of(&item, a.str("by")));
        match out.entry(k).or_insert_with(|| Value::List(vec![])) {
            Value::List(l) => l.push(item),
            _ => unreachable!(),
        }
    }
    Ok(Value::Map(out))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use crate::Value;

    fn ints(v: &[i64]) -> Value {
        Value::List(v.iter().map(|&i| Value::Int(i)).collect())
    }

    #[test]
    fn list_ops() {
        assert_eq!(op("last", ints(&[1, 2, 3]), &[]), Value::Int(3));
        assert_eq!(op("nth", ints(&[1, 2, 3]), &[("index", Value::Int(-2))]), Value::Int(2));
        assert!(try_op("first", ints(&[]), &[]).is_err());
        let lists = Value::List(vec![ints(&[1, 2, 3, 2]), ints(&[3, 4, 2]), ints(&[2, 5, 3])]);
        assert_eq!(op("union", lists.clone(), &[]), ints(&[1, 2, 3, 4, 5]));
        assert_eq!(op("intersection", lists.clone(), &[]), ints(&[2, 3]));
        let rows = crate::Value::from_json(serde_json::json!([["a", 1], ["b", "2"], ["a", 3.5], ["b", 2]]));
        let agg = |using: &str| {
            let v =
                op("aggregate", rows.clone(), &[("by", "0".into()), ("value", "1".into()), ("using", using.into())]);
            v.to_json().to_string()
        };
        assert_eq!(agg("sum"), r#"[{"key":"a","value":4.5},{"key":"b","value":4}]"#);
        assert_eq!(agg("count"), r#"[{"key":"a","value":2},{"key":"b","value":2}]"#);
        assert_eq!(agg("max"), r#"[{"key":"a","value":3.5},{"key":"b","value":2}]"#);
        assert_eq!(agg("last"), r#"[{"key":"a","value":3.5},{"key":"b","value":2}]"#);
        assert_eq!(agg("unique"), r#"[{"key":"a","value":[1,3.5]},{"key":"b","value":["2",2]}]"#);
        assert_eq!(
            op("aggregate", ints(&[1, 2, 3]), &[("using", "mean".into())]).to_json().to_string(),
            r#"[{"key":null,"value":2}]"#
        );
        assert_eq!(op("difference", lists.clone(), &[]), ints(&[1]));
        assert_eq!(op("symmetric_difference", lists, &[]), ints(&[1, 4, 5]));
        assert!(try_op("union", ints(&[1]), &[]).is_err());
        assert_eq!(
            op("slice", ints(&[1, 2, 3, 4]), &[("start", Value::Int(1)), ("end", Value::Int(-1))]),
            ints(&[2, 3])
        );
        assert_eq!(op("unique", ints(&[3, 1, 3, 2, 1]), &[]), ints(&[3, 1, 2]));
        let mixed = Value::List(vec![Value::Int(1), Value::from("1"), Value::Int(1), Value::Float(1.0)]);
        assert_eq!(op("unique", mixed, &[]), Value::List(vec![Value::Int(1), Value::from("1"), Value::Float(1.0)]));
        assert_eq!(op("sort", ints(&[10, 9, 100]), &[]), ints(&[9, 10, 100]));
        assert_eq!(op("flatten", Value::List(vec![ints(&[1]), Value::Int(2)]), &[]), ints(&[1, 2]));
    }

    #[test]
    fn grouping() {
        let words = Value::List(["b", "a", "b", "c", "b", "a"].iter().map(|s| Value::from(*s)).collect());
        let f = op("frequencies", words, &[]);
        assert_eq!(
            f.render_json(false),
            r#"[{"count":3,"value":"b"},{"count":2,"value":"a"},{"count":1,"value":"c"}]"#
        );
        let rows = Value::List(vec![
            Value::List(vec!["x".into(), Value::Int(1)]),
            Value::List(vec!["y".into(), Value::Int(2)]),
            Value::List(vec!["x".into(), Value::Int(3)]),
        ]);
        assert_eq!(
            op("group_by", rows, &[("by", "0".into())]).render_json(false),
            r#"{"x":[["x",1],["x",3]],"y":[["y",2]]}"#
        );
    }

    #[test]
    fn sort_options() {
        let v = Value::List(["10", "9", "100", "x"].iter().map(|s| Value::from(*s)).collect());
        assert_eq!(op("sort", v.clone(), &[]).render_json(false), r#"["10","100","9","x"]"#);
        assert_eq!(op("sort", v, &[("numeric", true.into())]).render_json(false), r#"["9","10","100","x"]"#);
        let rows =
            Value::List(vec![Value::List(vec!["a".into(), "5".into()]), Value::List(vec!["b".into(), "40".into()])]);
        let s = op("sort", rows, &[("by", "1".into()), ("numeric", true.into()), ("reverse", true.into())]);
        assert_eq!(s.render_json(false), r#"[["b","40"],["a","5"]]"#);

        // Stable both ways: ties keep their input order (like sort -s / sort -rs).
        let rows = crate::Value::from_json(serde_json::json!([["a", 2], ["b", 1], ["c", 2], ["d", "x"], ["e", 1]]));
        let names =
            |v: Value| v.into_list().unwrap().into_iter().map(|r| r.render_json(false)).collect::<Vec<_>>().join(" ");
        let sorted = |args: &[(&'static str, Value)]| names(op("sort", rows.clone(), args));
        let by1 = ("by", Value::from("1"));
        assert_eq!(sorted(&[by1.clone(), ("numeric", true.into())]), r#"["b",1] ["e",1] ["a",2] ["c",2] ["d","x"]"#);
        assert_eq!(
            sorted(&[by1.clone(), ("numeric", true.into()), ("reverse", true.into())]),
            r#"["d","x"] ["a",2] ["c",2] ["b",1] ["e",1]"#
        );
        assert_eq!(sorted(&[by1, ("reverse", true.into())]), r#"["d","x"] ["a",2] ["c",2] ["b",1] ["e",1]"#);
    }
}
