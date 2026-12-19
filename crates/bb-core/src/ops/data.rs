use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "json_parse",
        category: Category::Data,
        description: "Parse JSON text into structured values.",
        args: &[],
        input: Kind::Text,
        output: Kind::Any,
        run: Runner::Sync(|v, _| {
            let s = v.into_text()?;
            Value::parse_json(&s).map_err(|e| Error::op(format!("invalid JSON: {e}")))
        }),
    },
    OpDef {
        name: "json_stringify",
        category: Category::Data,
        description: "Serialise a value as JSON text. Text input that is already JSON is re-formatted. \
                      Bytes that are valid UTF-8 become a string; other bytes become \
                      `{\"bytes\": \"<base64>\"}` so they can't be mistaken for text.",
        args: &[ArgSpec::bool("pretty", false, "Indent output")],
        input: Kind::Any,
        output: Kind::Text,
        run: Runner::Sync(json_stringify),
    },
    OpDef {
        name: "get",
        category: Category::Data,
        description: "Pick a field from maps/lists by dotted path, e.g. \"answers.0.data\". Negative indexes count from the end.",
        args: &[
            ArgSpec::text_req("path", "Dotted path"),
            ArgSpec {
                name: "default",
                kind: crate::registry::ArgKind::Text,
                default: Dflt::Null,
                help: "Value when missing (otherwise error)",
            },
        ],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(get),
    },
    OpDef {
        name: "jq",
        category: Category::Data,
        description: "Run a jq filter, e.g. `.items[] | {name, id}`. JSON text is parsed first. \
                      One result is returned as is, several as a list, none as null \
                      (so `where jq(\"select(.ok)\")` drops records). $file and other recipe variables are visible. \
                      Bytes in a list or map that aren't valid UTF-8 reach the filter as `{\"bytes\": \"<base64>\"}`. \
                      See the jq filters page for what is supported.",
        args: &[
            ArgSpec::text_req("filter", "jq filter"),
            ArgSpec::bool("all", false, "Always return a list of all results"),
        ],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(jq),
    },
    OpDef {
        name: "values",
        category: Category::Data,
        description: "List the values of a map, in key order (use `flatten` after it to combine lists).",
        args: &[],
        input: Kind::Map,
        output: Kind::List,
        run: Runner::Sync(|v, _| Ok(Value::List(v.into_map()?.into_values().collect()))),
    },
    OpDef {
        name: "keys",
        category: Category::Data,
        description: "List the keys of a map.",
        args: &[],
        input: Kind::Map,
        output: Kind::List,
        run: Runner::Sync(|v, _| Ok(Value::List(v.into_map()?.into_keys().map(Value::Text).collect()))),
    },
    OpDef {
        name: "to_text",
        category: Category::Data,
        description: "Convert to text (bytes must be UTF-8; containers become JSON).",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, _| Ok(v)),
    },
    OpDef {
        name: "to_bytes",
        category: Category::Data,
        description: "Convert to bytes (text as UTF-8; containers become JSON).",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| Ok(v)),
    },
    OpDef {
        name: "to_number",
        category: Category::Data,
        description: "Parse as a number.",
        args: &[],
        input: Kind::Number,
        output: Kind::Number,
        run: Runner::Sync(|v, _| Ok(v)),
    },
    OpDef {
        name: "const",
        category: Category::Data,
        description: "Replace the value with a constant.",
        args: &[
            ArgSpec::text("value", "", "Constant value"),
            ArgSpec::choice("as", &["text", "hex", "json"], "text", "How to interpret `value`"),
        ],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(constant),
    },
    OpDef {
        name: "entropy",
        category: Category::Data,
        description: "Shannon entropy in bits per byte (0-8).",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Number,
        run: Runner::Sync(entropy),
    },
    OpDef {
        name: "save",
        category: Category::Data,
        description: "Store the current value in a variable (read it back with $name or {$name}); the value passes through.",
        args: &[ArgSpec::text_req("name", "Variable name")],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(|v, a| {
            a.env().set(a.str("name"), v.clone());
            Ok(v)
        }),
    },
    OpDef {
        name: "load",
        category: Category::Data,
        description: "Replace the value with a variable. Built-ins in the CLI: $file, $name, $line, $index; $error inside catch; -v name=value. DSL shorthand: $name.",
        args: &[
            ArgSpec::text_req("name", "Variable name"),
            ArgSpec {
                name: "default",
                kind: crate::registry::ArgKind::Text,
                default: Dflt::Null,
                help: "Value if the variable is not set (otherwise error)",
            },
        ],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(|_, a| {
            a.env()
                .get(a.str("name"))
                .or_else(|| a.opt_str("default").map(Value::from))
                .ok_or_else(|| Error::op(format!("unknown variable ${}", a.str("name"))))
        }),
    },
];

fn json_stringify(v: Value, a: &Args) -> Result<Value> {
    let v = match v {
        Value::Text(s) => Value::parse_json(&s).unwrap_or(Value::Text(s)),
        Value::Bytes(b) => match String::from_utf8(b) {
            Ok(s) => Value::parse_json(&s).unwrap_or(Value::Text(s)),
            Err(e) => Value::Bytes(e.into_bytes()),
        },
        v => v,
    };
    Ok(v.render_json(a.bool("pretty")).into())
}

/// Follow a dotted path through maps and lists.
pub(crate) fn get_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for key in path.split('.').filter(|k| !k.is_empty()) {
        cur = match cur {
            Value::Map(m) => m.get(key)?,
            Value::List(l) => {
                let i: i64 = key.parse().ok()?;
                let i = if i < 0 { l.len() as i64 + i } else { i };
                l.get(usize::try_from(i).ok()?)?
            }
            _ => return None,
        };
    }
    Some(cur)
}

/// Like [`get_path`], but moves the value out of `v` instead of cloning it
/// (`get` owns its input, and a clone of a big field is costly).
fn take_path(mut v: Value, path: &str) -> Option<Value> {
    for key in path.split('.').filter(|k| !k.is_empty()) {
        v = match v {
            Value::Map(mut m) => m.remove(key)?,
            Value::List(mut l) => {
                let i: i64 = key.parse().ok()?;
                let i = if i < 0 { l.len() as i64 + i } else { i };
                let i = usize::try_from(i).ok().filter(|&i| i < l.len())?;
                l.swap_remove(i)
            }
            _ => return None,
        };
    }
    Some(v)
}

/// `get` on a borrowed value, for conditions (`where (get("level") | ...)`):
/// clones only the field instead of the whole record. `None` for text input,
/// which `get` first parses as JSON.
pub(crate) fn get_ref(v: &Value, a: &Args) -> Option<Result<Value>> {
    if matches!(v, Value::Text(_)) {
        return None;
    }
    Some(match get_path(v, a.str("path")) {
        Some(x) => Ok(x.clone()),
        None => match a.get("default") {
            Value::Null => Err(Error::op(format!("path {:?} not found", a.str("path")))),
            d => Ok(d.clone()),
        },
    })
}

fn get(v: Value, a: &Args) -> Result<Value> {
    // Allow `get` directly on JSON text.
    let v = match v {
        Value::Text(s) => Value::parse_json(&s).unwrap_or(Value::Text(s)),
        v => v,
    };
    match take_path(v, a.str("path")) {
        Some(x) => Ok(x),
        None => match a.get("default") {
            Value::Null => Err(Error::op(format!("path {:?} not found", a.str("path")))),
            d => Ok(d.clone()),
        },
    }
}

fn jq(v: Value, a: &Args) -> Result<Value> {
    let input = match v {
        Value::Text(_) | Value::Bytes(_) => {
            let s = v.into_text()?;
            Value::parse_json(&s).map_err(|e| Error::op(format!("input is not valid JSON: {e}")))?
        }
        v => v,
    };
    let mut out = crate::jq::run(a.str("filter"), input, Some(a.env()))?;
    Ok(match out.len() {
        _ if a.bool("all") => Value::List(out),
        0 => Value::Null,
        1 => out.pop().unwrap(),
        _ => Value::List(out),
    })
}

fn constant(_: Value, a: &Args) -> Result<Value> {
    let s = a.str("value");
    match a.str("as") {
        "hex" => super::encoding::OPS
            .iter()
            .find(|o| o.name == "from_hex")
            .map(|o| match o.run {
                Runner::Sync(f) => f(Value::from(s), &Args::default()),
                Runner::Async(_) => unreachable!(),
            })
            .unwrap(),
        "json" => Value::parse_json(s).map_err(|e| Error::Arg(format!("invalid JSON: {e}"))),
        _ => Ok(Value::from(s)),
    }
}

fn entropy(v: Value, _: &Args) -> Result<Value> {
    let b = v.into_bytes();
    if b.is_empty() {
        return Ok(Value::Float(0.0));
    }
    let mut counts = [0usize; 256];
    for &x in &b {
        counts[x as usize] += 1;
    }
    let n = b.len() as f64;
    let h = counts.iter().filter(|&&c| c > 0).map(|&c| {
        let p = c as f64 / n;
        -p * p.log2()
    });
    Ok(Value::Float(h.sum()))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use crate::Value;

    #[test]
    fn json_and_get() {
        let v = op("json_parse", r#"{"a":[1,{"b":"x"}]}"#, &[]);
        assert_eq!(op("get", v.clone(), &[("path", "a.1.b".into())]), Value::from("x"));
        assert_eq!(op("get", v.clone(), &[("path", "a.-2".into())]), Value::Int(1));
        assert!(try_op("get", v.clone(), &[("path", "nope".into())]).is_err());
        assert_eq!(op("get", v.clone(), &[("path", "nope".into()), ("default", "d".into())]), Value::from("d"));
        assert_eq!(op("json_stringify", v, &[]), Value::from(r#"{"a":[1,{"b":"x"}]}"#));
        assert_eq!(op("json_stringify", r#"{ "z" : 1 }"#, &[]), Value::from(r#"{"z":1}"#));
    }

    #[test]
    fn json_floats_parse_exactly() {
        // serde_json's default float parser is off by one ulp here.
        let v = op("json_parse", "[3.4028234663852886e38, 0.1, 2.2250738585072014e-308]", &[]);
        let want = [3.4028234663852886e38, 0.1, 2.2250738585072014e-308];
        assert_eq!(v, Value::List(want.iter().map(|f| Value::Float(*f)).collect()));
    }

    #[test]
    fn misc() {
        assert_eq!(op("entropy", "aaaa", &[]), Value::Float(0.0));
        assert_eq!(op("entropy", "ab", &[]), Value::Float(1.0));
        assert_eq!(op("const", "x", &[("value", "ff00".into()), ("as", "hex".into())]), Value::Bytes(vec![0xff, 0]));
    }
}
