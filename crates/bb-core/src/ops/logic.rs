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
    Ok((n.is_empty() || h.windows(n.len()).any(|w| w == n.as_slice())).into())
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
