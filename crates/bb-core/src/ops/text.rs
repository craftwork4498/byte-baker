use regex::Regex;

use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "upper",
        category: Category::Text,
        description: "Convert text to upper case.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, _| Ok(change_case(v.into_text()?, true).into())),
    },
    OpDef {
        name: "lower",
        category: Category::Text,
        description: "Convert text to lower case.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, _| Ok(v.into_text()?.to_lowercase().into())),
    },
    OpDef {
        name: "reverse",
        category: Category::Text,
        description: "Reverse text (by character), bytes, or a list.",
        args: &[],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(reverse),
    },
    OpDef {
        name: "trim",
        category: Category::Text,
        description: "Strip leading and trailing whitespace.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, _| Ok(v.into_text()?.trim().to_string().into())),
    },
    OpDef {
        name: "remove_whitespace",
        category: Category::Text,
        description: "Remove whitespace anywhere in the text, e.g. to clean up wrapped base64 or spaced-out hex. \
                      Choose which kinds: spaces, tabs, newlines (\\n and \\r), and other Unicode whitespace \
                      (form feed, vertical tab, no-break space, …).",
        args: &[
            ArgSpec::bool("spaces", true, "Remove spaces"),
            ArgSpec::bool("tabs", true, "Remove tabs"),
            ArgSpec::bool("newlines", true, "Remove line feeds and carriage returns"),
            ArgSpec::bool("other", true, "Remove other whitespace (form feed, vertical tab, no-break space, …)"),
        ],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(remove_whitespace),
    },
    OpDef {
        name: "replace",
        category: Category::Text,
        description: "Replace matches of a pattern. Regex replacements can use $1, ${name}. With a block instead of \
                      `with`, run steps on each match and put the results back: \
                      `replace(r\"[A-Za-z0-9+/]{20,}=*\") { from_base64 }`. Substitute, sed, subsection.",
        args: &[
            ArgSpec::text_req("pattern", "Pattern to find"),
            ArgSpec::text("with", "", "Replacement"),
            ArgSpec::bool("regex", true, "Treat pattern as a regular expression"),
            ArgSpec::bool("all", true, "Replace all matches (otherwise only the first)"),
        ],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(replace),
    },
    OpDef {
        name: "regex_extract",
        category: Category::Text,
        description: "Extract regex matches (or a capture group) as a list.",
        args: &[
            ArgSpec::text_req("pattern", "Regular expression"),
            ArgSpec::int("group", 0, "Capture group to extract (0 = whole match)"),
        ],
        input: Kind::Text,
        output: Kind::List,
        run: Runner::Sync(regex_extract),
    },
    OpDef {
        name: "split",
        category: Category::Text,
        description: "Split text into a list.",
        args: &[
            ArgSpec::text("delimiter", ",", "Delimiter"),
            ArgSpec::bool("regex", false, "Treat delimiter as a regular expression"),
            ArgSpec::bool("skip_empty", false, "Drop empty items"),
        ],
        input: Kind::Text,
        output: Kind::List,
        run: Runner::Sync(split),
    },
    OpDef {
        name: "lines",
        category: Category::Text,
        description: "Split text into a list of lines (handles \\n and \\r\\n; drops a trailing empty line).",
        args: &[ArgSpec::bool("skip_empty", false, "Drop blank lines")],
        input: Kind::Text,
        output: Kind::List,
        run: Runner::Sync(lines),
    },
    OpDef {
        name: "join",
        category: Category::Text,
        description: "Join a list into text.",
        args: &[ArgSpec::text("delimiter", "\n", "Separator")],
        input: Kind::List,
        output: Kind::Text,
        run: Runner::Sync(join),
    },
    OpDef {
        name: "length",
        category: Category::Text,
        description: "Length: characters for text, bytes for bytes, items for lists/maps.",
        args: &[],
        input: Kind::Any,
        output: Kind::Number,
        run: Runner::Sync(length),
    },
    OpDef {
        name: "rot13",
        category: Category::Text,
        description: "Caesar-rotate ASCII letters.",
        args: &[ArgSpec::int("amount", 13, "Rotation amount")],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(rot13),
    },
    OpDef {
        name: "rot47",
        category: Category::Text,
        description: "Rotate printable ASCII characters (! to ~) by 47, which also scrambles digits and punctuation. Applying it twice restores the text.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, _| {
            Ok(Value::Text(
                v.into_text()?
                    .chars()
                    .map(|c| if ('!'..='~').contains(&c) { (b'!' + (c as u8 - b'!' + 47) % 94) as char } else { c })
                    .collect(),
            ))
        }),
    },
    OpDef {
        name: "prepend",
        category: Category::Text,
        description: "Add text to the start.",
        args: &[ArgSpec::text_req("text", "Text to add")],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, a| Ok(format!("{}{}", a.str("text"), v.into_text()?).into())),
    },
    OpDef {
        name: "append",
        category: Category::Text,
        description: "Add text to the end.",
        args: &[ArgSpec::text_req("text", "Text to add")],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, a| Ok(format!("{}{}", v.into_text()?, a.str("text")).into())),
    },
    OpDef {
        name: "format",
        category: Category::Text,
        description: "Fill a template: {} is the whole value; {key} / {0} pick map keys or list items.",
        args: &[ArgSpec::text_req("template", "Template, e.g. \"host={}\"")],
        input: Kind::Any,
        output: Kind::Text,
        run: Runner::Sync(|v, a| Ok(template(a.str("template"), &v, a.env())?.into())),
    },
    OpDef {
        name: "fields",
        category: Category::Text,
        description: "Split into fields like awk: by runs of whitespace (default), or by a delimiter / regex.",
        args: &[
            ArgSpec::text("delimiter", "", "Field separator (empty = whitespace runs)"),
            ArgSpec::bool("regex", false, "Treat delimiter as a regular expression"),
        ],
        input: Kind::Text,
        output: Kind::List,
        run: Runner::Sync(fields),
    },
    OpDef {
        name: "substring",
        category: Category::Text,
        description: "Characters from start (inclusive) to end (exclusive; 0 = to the end), like cut -c. Negative counts from the end.",
        args: &[ArgSpec::int("start", 0, "Start index"), ArgSpec::int("end", 0, "End index (0 = end)")],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(substring),
    },
];

/// Upper- or lower-case `s`: in place when it's ASCII (the common case,
/// and the same answer), keeping the buffer for the writer.
fn change_case(mut s: String, upper: bool) -> String {
    match (s.is_ascii(), upper) {
        (true, true) => s.make_ascii_uppercase(),
        (true, false) => s.make_ascii_lowercase(),
        (false, true) => return s.to_uppercase(),
        (false, false) => return s.to_lowercase(),
    }
    s
}

/// Compile a regex, cached per thread: a recipe uses the same few patterns
/// for every record, and compiling costs far more than matching a line. It's
/// shared through an `Rc` because a cloned `Regex` starts with an empty match
/// cache, which is nearly as slow to rebuild.
pub(crate) fn compile(pattern: &str) -> Result<std::rc::Rc<Regex>> {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static CACHE: RefCell<HashMap<String, std::rc::Rc<Regex>>> = RefCell::default();
    }
    if let Some(re) = CACHE.with(|c| c.borrow().get(pattern).cloned()) {
        return Ok(re);
    }
    let re = std::rc::Rc::new(Regex::new(pattern).map_err(|e| Error::Arg(format!("invalid regex: {e}")))?);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 64 {
            c.clear();
        }
        c.insert(pattern.to_owned(), re.clone());
    });
    Ok(re)
}

fn reverse(v: Value, _: &Args) -> Result<Value> {
    Ok(match v {
        Value::Bytes(mut b) => {
            b.reverse();
            Value::Bytes(b)
        }
        Value::List(mut l) => {
            l.reverse();
            Value::List(l)
        }
        other => Value::Text(other.into_text()?.chars().rev().collect()),
    })
}

fn replace(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let pat = a.str("pattern");
    let with = a.str("with");
    let all = a.bool("all");
    Ok(if a.bool("regex") {
        let re = compile(pat)?;
        if all { re.replace_all(&s, with).into_owned() } else { re.replace(&s, with).into_owned() }
    } else if all {
        s.replace(pat, with)
    } else {
        s.replacen(pat, with, 1)
    }
    .into())
}

/// Where `replace` with these arguments finds matches (for its block form).
pub(crate) fn matches(s: &str, a: &Args) -> Result<Vec<std::ops::Range<usize>>> {
    let pat = a.str("pattern");
    let n = if a.bool("all") { usize::MAX } else { 1 };
    Ok(if a.bool("regex") {
        compile(pat)?.find_iter(s).take(n).map(|m| m.range()).collect()
    } else {
        s.match_indices(pat).take(n).map(|(i, m)| i..i + m.len()).collect()
    })
}

fn regex_extract(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let re = compile(a.str("pattern"))?;
    let g = a.int("group").max(0) as usize;
    if g >= re.captures_len() {
        return Err(Error::Arg(format!("pattern has no group {g}")));
    }
    Ok(Value::List(
        re.captures_iter(&s).map(|c| c.get(g).map(|m| Value::from(m.as_str())).unwrap_or(Value::Null)).collect(),
    ))
}

fn split(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let d = a.str("delimiter");
    let parts: Vec<String> = if a.bool("regex") {
        compile(d)?.split(&s).map(str::to_owned).collect()
    } else if d.is_empty() {
        s.chars().map(String::from).collect()
    } else {
        s.split(d).map(str::to_owned).collect()
    };
    let skip = a.bool("skip_empty");
    Ok(Value::List(parts.into_iter().filter(|p| !skip || !p.is_empty()).map(Value::Text).collect()))
}

fn lines(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let skip = a.bool("skip_empty");
    Ok(Value::List(s.lines().filter(|l| !skip || !l.trim().is_empty()).map(Value::from).collect()))
}

fn join(v: Value, a: &Args) -> Result<Value> {
    let items = v.into_list()?;
    let parts = items.into_iter().map(Value::into_text).collect::<Result<Vec<_>>>()?;
    Ok(parts.join(a.str("delimiter")).into())
}

fn length(v: Value, _: &Args) -> Result<Value> {
    Ok(Value::from(match &v {
        Value::Bytes(b) => b.len(),
        Value::List(l) => l.len(),
        Value::Map(m) => m.len(),
        Value::Text(s) => s.chars().count(),
        _ => v.into_text()?.chars().count(),
    }))
}

fn rot13(v: Value, a: &Args) -> Result<Value> {
    let n = a.int("amount").rem_euclid(26) as u8;
    let s = v.into_text()?;
    Ok(s.chars()
        .map(|c| match c {
            'a'..='z' => ((c as u8 - b'a' + n) % 26 + b'a') as char,
            'A'..='Z' => ((c as u8 - b'A' + n) % 26 + b'A') as char,
            c => c,
        })
        .collect::<String>()
        .into())
}

/// Expand placeholders: `{}` is the value, `{key}` / `{0}` / `{a.b}` pick from it,
/// `{$var}` / `{$var.path}` read variables. `{{` and `}}` escape braces.
pub(crate) fn template(tpl: &str, v: &Value, env: &crate::exec::Env) -> Result<String> {
    let hint = match v {
        Value::Text(s) => s.len(),
        _ => 16,
    };
    render(tpl, hint, env, |out, key| push_text(out, super::data::get_path(v, key).unwrap_or(&Value::Null)))
}

/// Render `tpl`: `{$name}` from `env`, any other `{key}` by `field`.
fn render(
    tpl: &str,
    hint: usize,
    env: &crate::exec::Env,
    mut field: impl FnMut(&mut String, &str) -> Result<()>,
) -> Result<String> {
    let mut out = String::with_capacity(tpl.len() + hint);
    let mut rest = tpl;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let (brace, after) = (rest.as_bytes()[i], &rest[i + 1..]);
        // `{{` and `}}` are literal braces, and so is a lone `}`.
        if after.as_bytes().first() == Some(&brace) || brace == b'}' {
            out.push(brace as char);
            rest = if after.as_bytes().first() == Some(&brace) { &after[1..] } else { after };
            continue;
        }
        let end = after.find('}').ok_or_else(|| Error::Arg("unclosed { in template".into()))?;
        let key = &after[..end];
        rest = &after[end + 1..];
        if let Some(var) = key.strip_prefix('$') {
            let (name, path) = var.split_once('.').unwrap_or((var, ""));
            let val = env.get(name).ok_or_else(|| Error::Arg(format!("unknown variable ${name}")))?;
            push_text(&mut out, super::data::get_path(&val, path).unwrap_or(&Value::Null))?;
        } else {
            field(&mut out, key)?;
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// Whether `format(tpl)` after `fields` only reads fields by number (`{2}`)
/// and variables, so [`format_fields`] can render it from the line.
pub(crate) fn formats_fields_by_number(tpl: &str) -> bool {
    let mut rest = tpl;
    while let Some(i) = rest.find(['{', '}']) {
        let (brace, after) = (rest.as_bytes()[i], &rest[i + 1..]);
        if after.as_bytes().first() == Some(&brace) || brace == b'}' {
            rest = if after.as_bytes().first() == Some(&brace) { &after[1..] } else { after };
            continue;
        }
        let Some(end) = after.find('}') else { return false };
        let key = &after[..end];
        if !(key.starts_with('$') || (!key.is_empty() && key.bytes().all(|b| b.is_ascii_digit()))) {
            return false;
        }
        rest = &after[end + 1..];
    }
    true
}

/// The fields of `s` as `fields` with args `a` splits it, as slices; `None`
/// if the delimiter is a bad regex.
pub(crate) fn field_slices<'a>(s: &'a str, a: &Args) -> Option<Vec<&'a str>> {
    let d = a.str("delimiter");
    Some(if d.is_empty() {
        if s.is_ascii() && !s.contains('\x0b') {
            s.split_ascii_whitespace().collect()
        } else {
            s.split_whitespace().collect()
        }
    } else if a.bool("regex") {
        compile(d).ok()?.split(s).collect()
    } else {
        s.split(d).collect()
    })
}

/// `fields(..) | format(tpl)` on text `s`, without making a value for each
/// field. `None` (run the two steps as usual) if the delimiter is a bad
/// regex. Only for templates that pass [`formats_fields_by_number`].
pub(crate) fn format_fields(s: &str, a: &Args, tpl: &str, env: &crate::exec::Env) -> Option<Result<String>> {
    let parts = field_slices(s, a)?;
    Some(render(tpl, s.len(), env, |out, key| {
        // A missing field renders as null, as `get_path` gives it.
        match key.parse::<usize>().ok().and_then(|i| parts.get(i)) {
            Some(f) => out.push_str(f),
            None => out.push_str("null"),
        }
        Ok(())
    }))
}

/// Append a value as text, as `into_text` would give it, without copying text.
fn push_text(out: &mut String, v: &Value) -> Result<()> {
    match v {
        Value::Text(s) => out.push_str(s),
        Value::Bytes(b) => match std::str::from_utf8(b) {
            Ok(s) => out.push_str(s),
            Err(_) => out.push_str(&v.clone().into_text()?),
        },
        Value::Int(i) => {
            use std::fmt::Write as _;
            let _ = write!(out, "{i}");
        }
        other => out.push_str(&other.clone().into_text()?),
    }
    Ok(())
}

/// Field `n` of `s`, split as `fields` would, without making the others;
/// `None` if there's no such field (or the delimiter is a bad regex).
pub(crate) fn nth_field(s: &str, a: &Args, n: usize) -> Option<String> {
    let d = a.str("delimiter");
    let field = if d.is_empty() {
        if s.is_ascii() && !s.contains('\x0b') {
            s.split_ascii_whitespace().nth(n)
        } else {
            s.split_whitespace().nth(n)
        }
    } else if a.bool("regex") {
        compile(d).ok()?.split(s).nth(n)
    } else {
        s.split(d).nth(n)
    };
    field.map(str::to_string)
}

fn fields(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let d = a.str("delimiter");
    let parts: Vec<Value> = if d.is_empty() {
        // The same split, by bytes. Unicode whitespace in ASCII is the ASCII
        // set plus vertical tab, which split_ascii_whitespace leaves alone.
        if s.is_ascii() && !s.contains('\x0b') {
            s.split_ascii_whitespace().map(Value::from).collect()
        } else {
            s.split_whitespace().map(Value::from).collect()
        }
    } else if a.bool("regex") {
        compile(d)?.split(&s).map(Value::from).collect()
    } else {
        s.split(d).map(Value::from).collect()
    };
    Ok(Value::List(parts))
}

fn substring(v: Value, a: &Args) -> Result<Value> {
    let chars: Vec<char> = v.into_text()?.chars().collect();
    let len = chars.len() as i64;
    let norm = |i: i64| if i < 0 { (len + i).max(0) } else { i.min(len) } as usize;
    let start = norm(a.int("start"));
    let end = match a.int("end") {
        0 => chars.len(),
        e => norm(e),
    };
    Ok(Value::Text(if start < end { chars[start..end].iter().collect() } else { String::new() }))
}

fn remove_whitespace(v: Value, a: &Args) -> Result<Value> {
    let (spaces, tabs, newlines, other) = (a.bool("spaces"), a.bool("tabs"), a.bool("newlines"), a.bool("other"));
    let s = v.into_text()?;
    let drop = |c: char| match c {
        ' ' => spaces,
        '\t' => tabs,
        '\n' | '\r' => newlines,
        c => other && c.is_whitespace(),
    };
    Ok(Value::Text(s.chars().filter(|&c| !drop(c)).collect()))
}

#[cfg(test)]
mod fields_tests {
    use super::super::test_util::op;
    use crate::Value;

    #[test]
    fn change_case_matches_std() {
        for s in ["", "abc XYZ 123 !~", "\x7f\0", "naïve CAFÉ", "straße", "ǅ İ ß"] {
            assert_eq!(super::change_case(s.into(), true), s.to_uppercase(), "{s:?}");
            assert_eq!(super::change_case(s.into(), false), s.to_lowercase(), "{s:?}");
        }
    }

    /// The template code before it was optimised, to check the new one against.
    fn template_reference(tpl: &str, v: &Value, env: &crate::exec::Env) -> crate::error::Result<String> {
        use crate::error::Error;
        let mut out = String::new();
        let mut chars = tpl.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '{' if chars.peek() == Some(&'{') => {
                    chars.next();
                    out.push('{');
                }
                '}' if chars.peek() == Some(&'}') => {
                    chars.next();
                    out.push('}');
                }
                '{' => {
                    let mut key = String::new();
                    loop {
                        match chars.next() {
                            Some('}') => break,
                            Some(c) => key.push(c),
                            None => return Err(Error::Arg("unclosed { in template".into())),
                        }
                    }
                    let picked = if let Some(var) = key.strip_prefix('$') {
                        let (name, path) = var.split_once('.').unwrap_or((var, ""));
                        let val = env.get(name).ok_or_else(|| Error::Arg(format!("unknown variable ${name}")))?;
                        crate::ops::data::get_path(&val, path).cloned().unwrap_or(Value::Null)
                    } else if key.is_empty() {
                        v.clone()
                    } else {
                        crate::ops::data::get_path(v, &key).cloned().unwrap_or(Value::Null)
                    };
                    out.push_str(&picked.into_text()?);
                }
                c => out.push(c),
            }
        }
        Ok(out)
    }

    #[test]
    fn template_matches_the_reference() {
        use crate::{Env, ops::text::template};
        let env = Env::new([
            ("n".to_string(), Value::Int(7)),
            ("m".to_string(), Value::parse_json(r#"{"a": [1, "x"]}"#).unwrap()),
        ]);
        let values = [
            Value::from("hi"),
            Value::Int(3),
            Value::Bytes(vec![0xff]),
            Value::Bytes(b"ok".to_vec()),
            Value::parse_json(r#"["a", 2, null, {"k": "v"}]"#).unwrap(),
            Value::parse_json(r#"{"k": "v", "n": 1.5}"#).unwrap(),
        ];
        let templates = [
            "",
            "plain",
            "{}",
            "<{}>",
            "{{}}",
            "{{{}}}",
            "}",
            "a}b",
            "{0} {1}",
            "{3.k}",
            "{k}-{n}",
            "{$n}",
            "{$m.a.1}",
            "{$missing}",
            "{unclosed",
            "{ x }",
            "é{}ü",
            "{}{}{}",
            "{{",
            "}}",
            "{{x}",
            "{x}}",
            "{$n.0}",
        ];
        for t in templates {
            for v in &values {
                let want = template_reference(t, v, &env);
                let got = template(t, v, &env);
                assert_eq!(got.as_ref().ok(), want.as_ref().ok(), "{t:?} on {v:?}");
                assert_eq!(got.is_err(), want.is_err(), "{t:?} on {v:?}");
            }
        }
    }

    #[test]
    fn nth_field_matches_fields() {
        use crate::{Env, registry};
        let def = registry().lookup("fields").unwrap();
        for (d, re) in [("", false), (",", false), (r"\s*;\s*", true), ("::", false)] {
            let mut given = std::collections::BTreeMap::new();
            given.insert("delimiter".to_string(), Value::from(d));
            given.insert("regex".to_string(), Value::Bool(re));
            let mut args = def.bind(&given).unwrap();
            args.1 = Env::default();
            for s in ["a b  c", " x,y,,z ", "p ; q;r", "1::2::", "", "é\u{a0}f g"] {
                let Value::List(all) = op("fields", s, &[("delimiter", d.into()), ("regex", re.into())]) else {
                    panic!()
                };
                for n in 0..6 {
                    assert_eq!(super::nth_field(s, &args, n).map(Value::from), all.get(n).cloned(), "{s:?} {d:?} {n}");
                }
            }
        }
    }

    #[test]
    fn ascii_fast_path_splits_like_unicode() {
        for s in ["a b", "  a\tb \n c\r\x0c d  ", "a\x0bb", "a\u{a0}b c", "", "   ", "x\u{85}y\u{2003}z"] {
            let want: Vec<Value> = s.split_whitespace().map(Value::from).collect();
            assert_eq!(op("fields", s, &[]), Value::List(want), "{s:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::op;
    use crate::Value;

    fn list(items: &[&str]) -> Value {
        Value::List(items.iter().map(|s| Value::from(*s)).collect())
    }

    #[test]
    fn remove_whitespace_by_kind() {
        let s = "de ad\tbe\r\nef\u{a0}\u{c}00";
        assert_eq!(op("remove_whitespace", s, &[]), Value::from("deadbeef00"));
        let keep = |k: &'static str| [(k, Value::Bool(false))];
        assert_eq!(op("remove_whitespace", s, &keep("spaces")), Value::from("de adbeef00"));
        assert_eq!(op("remove_whitespace", s, &keep("tabs")), Value::from("dead\tbeef00"));
        assert_eq!(op("remove_whitespace", s, &keep("newlines")), Value::from("deadbe\r\nef00"));
        assert_eq!(op("remove_whitespace", s, &keep("other")), Value::from("deadbeef\u{a0}\u{c}00"));
        assert_eq!(op("remove_whitespace", "", &[]), Value::from(""));
    }

    #[test]
    fn text_ops() {
        assert_eq!(op("upper", "abc", &[]), Value::from("ABC"));
        assert_eq!(op("reverse", "abc", &[]), Value::from("cba"));
        assert_eq!(op("replace", "a1b22", &[("pattern", r"\d+".into()), ("with", "#".into())]), Value::from("a#b#"));
        assert_eq!(
            op("regex_extract", "k=1 j=2", &[("pattern", r"(\w)=(\d)".into()), ("group", 2i64.into())]),
            list(&["1", "2"])
        );
        assert_eq!(op("split", "a,b,,c", &[("skip_empty", true.into())]), list(&["a", "b", "c"]));
        assert_eq!(op("lines", "a\r\nb\n", &[]), list(&["a", "b"]));
        assert_eq!(op("join", list(&["a", "b"]), &[("delimiter", "-".into())]), Value::from("a-b"));
        assert_eq!(op("length", "héllo", &[]), Value::Int(5));
        assert_eq!(op("rot13", "Hello", &[]), Value::from("Uryyb"));
        // Same as `tr '!-~' 'P-~!-O'`.
        assert_eq!(op("rot47", "Hello, World! 123", &[]), Value::from("w6==@[ (@C=5P `ab"));
        assert_eq!(op("rot47", op("rot47", "a~!z", &[]), &[]), Value::from("a~!z"));
        assert_eq!(op("format", "x", &[("template", "<{}> {{}}".into())]), Value::from("<x> {}"));
        assert_eq!(op("format", list(&["a", "b"]), &[("template", "{1}{0}".into())]), Value::from("ba"));
    }

    #[test]
    fn fields_and_substring() {
        assert_eq!(op("fields", "  a  b\tc ", &[]), list(&["a", "b", "c"]));
        assert_eq!(op("fields", "a:b::c", &[("delimiter", ":".into())]), list(&["a", "b", "", "c"]));
        assert_eq!(op("substring", "héllo", &[("start", Value::Int(1)), ("end", Value::Int(-1))]), Value::from("éll"));
    }
}
