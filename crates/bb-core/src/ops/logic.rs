use super::prelude::*;
use super::text::compile;

const CI: ArgSpec = ArgSpec::bool("ignore_case", false, "Case-insensitive comparison");

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "contains",
        category: Category::Logic,
        description: "True if the value contains the text (bytes are searched as bytes; lists check items).",
        args: &[ArgSpec::text_req("text", "Needle"), CI],
        input: Kind::Any,
        output: Kind::Bool,
        run: Runner::Sync(contains),
    },
    OpDef {
        name: "matches",
        category: Category::Logic,
        description: "True if the text matches a regular expression.",
        args: &[ArgSpec::text_req("pattern", "Regular expression")],
        input: Kind::Text,
        output: Kind::Bool,
        run: Runner::Sync(|v, a| Ok(compile(a.str("pattern"))?.is_match(&v.into_text()?).into())),
    },
    OpDef {
        name: "starts_with",
        category: Category::Logic,
        description: "True if the value starts with the text.",
        args: &[ArgSpec::text_req("text", "Prefix"), CI],
        input: Kind::Bytes,
        output: Kind::Bool,
        run: Runner::Sync(|v, a| {
            let (h, n) = fold(v.into_bytes(), a);
            Ok(h.starts_with(&n).into())
        }),
    },
    OpDef {
        name: "ends_with",
        category: Category::Logic,
        description: "True if the value ends with the text.",
        args: &[ArgSpec::text_req("text", "Suffix"), CI],
        input: Kind::Bytes,
        output: Kind::Bool,
        run: Runner::Sync(|v, a| {
            let (h, n) = fold(v.into_bytes(), a);
            Ok(h.ends_with(&n).into())
        }),
    },
    OpDef {
        name: "equals",
        category: Category::Logic,
        description: "True if the value (as text) equals the given text.",
        args: &[ArgSpec::text_req("text", "Expected value"), CI],
        input: Kind::Bytes,
        output: Kind::Bool,
        run: Runner::Sync(|v, a| {
            let (h, n) = fold(v.into_bytes(), a);
            Ok((h == n).into())
        }),
    },
    OpDef {
        name: "compare",
        category: Category::Logic,
        description: "Compare the value numerically.",
        args: &[
            ArgSpec::choice("op", &["==", "!=", "<", "<=", ">", ">="], ">", "Operator"),
            ArgSpec {
                name: "value",
                kind: crate::registry::ArgKind::Float,
                default: Dflt::Float(0.0),
                help: "Right-hand side",
            },
        ],
        input: Kind::Number,
        output: Kind::Bool,
        run: Runner::Sync(compare),
    },
    OpDef {
        name: "is_hex",
        category: Category::Logic,
        description: "True if the text is non-empty, even-length hex (whitespace ignored).",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bool,
        run: Runner::Sync(|v, _| {
            let d: Vec<u8> = v.into_bytes().into_iter().filter(|c| !c.is_ascii_whitespace()).collect();
            Ok((!d.is_empty() && d.len().is_multiple_of(2) && d.iter().all(u8::is_ascii_hexdigit)).into())
        }),
    },
    OpDef {
        name: "is_base64",
        category: Category::Logic,
        description: "True if the text is non-empty, valid Base64 (standard or URL alphabet).",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bool,
        run: Runner::Sync(is_base64),
    },
    OpDef {
        name: "is_utf8",
        category: Category::Logic,
        description: "True if the bytes are valid UTF-8.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bool,
        run: Runner::Sync(|v, _| Ok(std::str::from_utf8(&v.into_bytes()).is_ok().into())),
    },
    OpDef {
        name: "stop",
        category: Category::Logic,
        description: "End the run after this record: no more records are read (like sed's q, or head). \
                      The record's result is still output; use `stop | skip` to drop it too (like sed's Q).",
        args: &[],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(|v, a| {
            a.env().stop();
            Ok(v)
        }),
    },
    OpDef {
        name: "not",
        category: Category::Logic,
        description: "Logical negation of the value's truthiness.",
        args: &[],
        input: Kind::Any,
        output: Kind::Bool,
        run: Runner::Sync(|v, _| Ok((!v.truthy()).into())),
    },
];

/// A test op compiled once with its arguments, for conditions: it borrows
/// the value instead of taking it, and sets up its searcher or regex once
/// per plan rather than once per record. It must give the same answer as
/// the op.
pub(crate) enum Test {
    Contains(Box<memchr::memmem::Finder<'static>>),
    StartsWith(Vec<u8>),
    EndsWith(Vec<u8>),
    Equals(Vec<u8>),
    /// Any of the byte tests with `ignore_case`: the op's name and the
    /// lower-cased needle.
    Folded(&'static str, Vec<u8>),
    Matches(std::rc::Rc<regex::Regex>),
}

impl Test {
    /// The compiled form of op `name` with bound `args`, if it has one.
    pub(crate) fn new(name: &'static str, args: &Args) -> Option<Test> {
        if name == "matches" {
            return compile(args.str("pattern")).ok().map(Test::Matches);
        }
        let n = args.str("text").as_bytes();
        if !matches!(name, "contains" | "starts_with" | "ends_with" | "equals") {
            return None;
        }
        if args.bool("ignore_case") {
            return Some(Test::Folded(name, n.to_ascii_lowercase()));
        }
        Some(match name {
            "contains" => Test::Contains(Box::new(memchr::memmem::Finder::new(n).into_owned())),
            "starts_with" => Test::StartsWith(n.to_vec()),
            "ends_with" => Test::EndsWith(n.to_vec()),
            _ => Test::Equals(n.to_vec()),
        })
    }

    /// The answer for `v`, or `None` when the op must run (other types).
    pub(crate) fn test(&self, v: &Value) -> Option<Result<bool>> {
        if let (Test::Matches(re), Value::Text(s)) = (self, v) {
            return Some(Ok(re.is_match(s)));
        }
        let h: &[u8] = match v {
            Value::Text(s) => s.as_bytes(),
            Value::Bytes(b) => b,
            _ => return None,
        };
        Some(Ok(match self {
            Test::Contains(f) => f.find(h).is_some(),
            Test::StartsWith(n) => h.starts_with(n),
            Test::EndsWith(n) => h.ends_with(n),
            Test::Equals(n) => h == n.as_slice(),
            Test::Folded(name, n) => {
                let h = h.to_ascii_lowercase();
                match *name {
                    "contains" => memchr::memmem::find(&h, n).is_some(),
                    "starts_with" => h.starts_with(n),
                    "ends_with" => h.ends_with(n),
                    _ => h == *n,
                }
            }
            Test::Matches(_) => return None,
        }))
    }
}

fn fold(h: Vec<u8>, a: &Args) -> (Vec<u8>, Vec<u8>) {
    let n = a.str("text").as_bytes().to_vec();
    if a.bool("ignore_case") { (h.to_ascii_lowercase(), n.to_ascii_lowercase()) } else { (h, n) }
}

fn contains(v: Value, a: &Args) -> Result<Value> {
    if let Value::List(items) = v {
        let found = items.into_iter().any(|x| {
            let (h, n) = fold(x.into_bytes(), a);
            h == n
        });
        return Ok(found.into());
    }
    let (h, n) = fold(v.into_bytes(), a);
    Ok(memchr::memmem::find(&h, &n).is_some().into())
}

fn compare(v: Value, a: &Args) -> Result<Value> {
    let x = v.as_f64()?;
    let y = a.get("value").as_f64()?;
    Ok(match a.str("op") {
        "==" => x == y,
        "!=" => x != y,
        "<" => x < y,
        "<=" => x <= y,
        ">=" => x >= y,
        _ => x > y,
    }
    .into())
}

fn is_base64(v: Value, _: &Args) -> Result<Value> {
    let b: Vec<u8> = v.into_bytes().into_iter().filter(|c| !c.is_ascii_whitespace()).collect();
    let body_len = b.iter().position(|&c| c == b'=').unwrap_or(b.len());
    let (body, pad) = b.split_at(body_len);
    let ok = !body.is_empty()
        && pad.len() <= 2
        && pad.iter().all(|&c| c == b'=')
        && body.len() % 4 != 1
        && (pad.is_empty() || (body.len() + pad.len()) % 4 == 0)
        && body.iter().all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'-' | b'_'));
    Ok(ok.into())
}

#[cfg(test)]
mod tests {
    use super::super::test_util::op;
    use crate::Value;

    #[test]
    fn predicates() {
        let t = Value::Bool(true);
        let f = Value::Bool(false);
        assert_eq!(op("contains", "Hello", &[("text", "ELL".into()), ("ignore_case", true.into())]), t);
        assert_eq!(op("contains", "Hello", &[("text", "ELL".into())]), f);
        assert_eq!(op("matches", "abc123", &[("pattern", r"^\w+\d$".into())]), t);
        assert_eq!(op("is_base64", "Zm9v", &[]), t);
        assert_eq!(op("is_base64", "Zm9vY", &[]), f);
        assert_eq!(op("is_base64", "Zg==", &[]), t);
        assert_eq!(op("is_hex", "dead beef", &[]), t);
        assert_eq!(op("is_utf8", Value::Bytes(vec![0xff]), &[]), f);
        assert_eq!(op("compare", "5", &[("op", ">=".into()), ("value", Value::Float(5.0))]), t);
    }
}

#[cfg(test)]
mod predicate_tests {
    use super::*;
    use crate::{Env, registry};

    /// The borrowing tests give the same answers as the ops, or decline.
    #[test]
    fn predicates_agree_with_their_ops() {
        let values = [
            Value::from("hello world"),
            Value::from("HELLO"),
            Value::from(""),
            Value::Bytes(vec![0xff, b'h', b'e']),
            Value::Int(42),
            Value::List(vec![Value::from("hello")]),
            Value::from("naïve café"),
        ];
        let needles = ["", "hello", "HELLO", "he", "world", "42", "é", r"^h.*d$", r"\d+"];
        for name in ["contains", "starts_with", "ends_with", "equals", "matches"] {
            let def = registry().lookup(name).unwrap();
            let arg = def.args[0].name;
            for needle in needles {
                for ci in [false, true] {
                    let mut given = std::collections::BTreeMap::new();
                    given.insert(arg.to_string(), Value::from(needle));
                    if def.args.iter().any(|a| a.name == "ignore_case") {
                        given.insert("ignore_case".into(), Value::Bool(ci));
                    } else if ci {
                        continue;
                    }
                    let mut args = def.bind(&given).unwrap();
                    args.1 = Env::default();
                    let Some(test) = Test::new(def.name, &args) else {
                        assert!(name == "matches", "{name}({needle:?}) didn't compile");
                        continue;
                    };
                    for v in &values {
                        let Some(got) = test.test(v) else { continue };
                        let Runner::Sync(f) = def.run else { unreachable!() };
                        let want = v.clone().coerce(def.input).and_then(|v| f(v, &args)).map(|b| b.truthy());
                        assert_eq!(got.ok(), want.ok(), "{name}({needle:?}, ignore_case={ci}) on {v:?}");
                    }
                }
            }
        }
    }
}
