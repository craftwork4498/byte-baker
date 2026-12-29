//! YAML: parsing with `saphyr-parser`'s events into values (YAML 1.2 core
//! schema, with a budget on alias expansion), and a hand-written emitter.

use std::collections::{BTreeMap, HashMap};

use data_encoding::BASE64;
use saphyr_parser::{Event, Parser, ScalarStyle, Tag};

use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "yaml_parse",
        category: Category::Data,
        description: "Parse YAML into values, by the YAML 1.2 core schema: `null`, `~` and empty values are null, \
                      `true`/`false` booleans, `42`, `0x2a` and `0o52` integers, `1.5`, `.inf` and `.nan` floats, \
                      and everything else text (so `yes`, `no` and `on` stay text, unlike YAML 1.1; integers \
                      beyond 64 bits stay text too). Quoted scalars are always text. Anchors and aliases \
                      (`&a`, `*a`) are expanded, up to a million values in all, and `<<` merge keys work as in \
                      Docker Compose and CI files. Keys that aren't text become text. `!!binary` gives bytes, \
                      `!!str`, `!!int`, `!!float`, `!!bool` and `!!null` force a type, and other tags (such as \
                      CloudFormation's `!Ref`) give {tag, value}. Several documents (`---`) are an error unless \
                      `all` is set, which returns a list of them. Keys come out sorted, since maps are. \
                      `yaml_format` is the reverse; for YAML to JSON, follow with `json_stringify`.",
        args: &[ArgSpec::bool("all", false, "Return every document of a multi-document stream as a list")],
        input: Kind::Text,
        output: Kind::Any,
        run: Runner::Sync(yaml_parse),
    },
    OpDef {
        name: "yaml_format",
        category: Category::Data,
        description: "Write a value as YAML, in block style with two-space indents: maps as `key: value` lines \
                      (keys sorted), lists as `- item` lines, multi-line text as `|` literal blocks, and other text \
                      plain where that reads back the same, else double-quoted. Text that YAML 1.1 readers would \
                      take for something else (`yes`, `no`, `on`, `0777`, `1_000`) is quoted too, so PyYAML and \
                      older tools read it as text. Bytes that aren't UTF-8 are written as `!!binary` base64, \
                      and {tag, value} maps whose tag starts with `!` as tagged nodes (`!Ref name`), which is \
                      what `yaml_parse` gives for them. Use `json_parse` first for JSON to YAML; `yaml_parse` is \
                      the reverse.",
        args: &[],
        input: Kind::Any,
        output: Kind::Text,
        run: Runner::Sync(|v, _| Ok(Value::Text(yaml_format(&v)))),
    },
];

/// The most values aliases may expand to, against "billion laughs" input.
const MAX_NODES: usize = 1_000_000;
/// How deeply collections may nest.
const MAX_DEPTH: usize = 256;

// ---------- parsing ----------

/// A collection being built.
enum Frame {
    Seq { anchor: usize, tag: Option<Tag>, items: Vec<Value> },
    Map { anchor: usize, tag: Option<Tag>, map: BTreeMap<String, Value>, key: Option<Key>, merges: Vec<Value> },
}

enum Key {
    Text(String),
    Merge,
}

struct Loader {
    anchors: HashMap<usize, (Value, usize)>,
    stack: Vec<Frame>,
    docs: Vec<Value>,
    nodes: usize,
}

fn count(v: &Value) -> usize {
    let mut n = 0;
    let mut todo = vec![v];
    while let Some(v) = todo.pop() {
        n += 1;
        match v {
            Value::List(l) => todo.extend(l),
            Value::Map(m) => todo.extend(m.values()),
            _ => {}
        }
    }
    n
}

fn key_text(v: Value) -> String {
    match v {
        Value::Text(s) => s,
        v @ (Value::List(_) | Value::Map(_)) => v.to_json().to_string(),
        other => other.into_text().unwrap_or_default(),
    }
}

fn tagged(tag: &Tag, v: Value) -> Value {
    Value::Map(BTreeMap::from([("tag".into(), Value::Text(tag.to_string())), ("value".into(), v)]))
}

/// A plain scalar by the YAML 1.2 core schema.
fn resolve(s: &str) -> Value {
    match s {
        "" | "~" | "null" | "Null" | "NULL" => return Value::Null,
        "true" | "True" | "TRUE" => return Value::Bool(true),
        "false" | "False" | "FALSE" => return Value::Bool(false),
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => return Value::Float(f64::INFINITY),
        "-.inf" | "-.Inf" | "-.INF" => return Value::Float(f64::NEG_INFINITY),
        ".nan" | ".NaN" | ".NAN" => return Value::Float(f64::NAN),
        _ => {}
    }
    if let Some(v) = resolve_int(s) {
        return v;
    }
    if is_float(s)
        && let Ok(f) = s.parse::<f64>()
    {
        return Value::Float(f);
    }
    Value::Text(s.to_string())
}

fn resolve_int(s: &str) -> Option<Value> {
    let (digits, radix) = if let Some(h) = s.strip_prefix("0x") {
        (h, 16)
    } else if let Some(o) = s.strip_prefix("0o") {
        (o, 8)
    } else {
        let body = s.strip_prefix(['-', '+']).unwrap_or(s);
        if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // Too large for 64 bits: keep the text.
        return Some(s.parse::<i64>().map_or_else(|_| Value::Text(s.to_string()), Value::Int));
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    Some(i64::from_str_radix(digits, radix).map_or_else(|_| Value::Text(s.to_string()), Value::Int))
}

/// `[-+]? ( \. [0-9]+ | [0-9]+ ( \. [0-9]* )? ) ( [eE] [-+]? [0-9]+ )?`
fn is_float(s: &str) -> bool {
    let b = s.strip_prefix(['-', '+']).unwrap_or(s).as_bytes();
    let digits = |b: &[u8], i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start
    };
    let mut i = 0;
    let int = digits(b, &mut i);
    if i < b.len() && b[i] == b'.' {
        i += 1;
        if digits(b, &mut i) == 0 && int == 0 {
            return false;
        }
    } else if int == 0 {
        return false;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        if digits(b, &mut i) == 0 {
            return false;
        }
    }
    i == b.len()
}

/// A scalar with a core-schema tag (`!!int 3`), or `None` for other tags.
fn core_scalar(s: &str, suffix: &str) -> Option<Result<Value>> {
    let bad = |t: &str| Err(Error::op(format!("{s:?} is not a valid !!{t}")));
    Some(match suffix {
        "str" => Ok(Value::Text(s.to_string())),
        "null" => Ok(Value::Null),
        "bool" => match resolve(s) {
            v @ Value::Bool(_) => Ok(v),
            _ => bad("bool"),
        },
        "int" => match resolve_int(s) {
            Some(v @ Value::Int(_)) => Ok(v),
            _ => bad("int"),
        },
        "float" => match resolve(s) {
            Value::Int(i) => Ok(Value::Float(i as f64)),
            v @ Value::Float(_) => Ok(v),
            _ => bad("float"),
        },
        "binary" => {
            let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
            BASE64.decode(clean.as_bytes()).map(Value::Bytes).or_else(|_| bad("binary"))
        }
        // !!map, !!seq, !!timestamp, !!set, ...: the value as it is.
        _ => Ok(resolve(s)),
    })
}

impl Loader {
    /// A finished node: store its anchor and add it to its parent.
    fn push(&mut self, v: Value, anchor: usize, merge_key: bool) -> Result<()> {
        if anchor != 0 {
            let n = count(&v);
            self.anchors.insert(anchor, (v.clone(), n));
        }
        match self.stack.last_mut() {
            None => self.docs.push(v),
            Some(Frame::Seq { items, .. }) => items.push(v),
            Some(Frame::Map { map, key, merges, .. }) => match key.take() {
                None if merge_key => *key = Some(Key::Merge),
                None => *key = Some(Key::Text(key_text(v))),
                Some(Key::Merge) => merges.push(v),
                Some(Key::Text(k)) => {
                    map.insert(k, v);
                }
            },
        }
        Ok(())
    }

    fn open(&mut self, f: Frame) -> Result<()> {
        if self.stack.len() >= MAX_DEPTH {
            return Err(Error::op(format!("YAML nested more than {MAX_DEPTH} deep")));
        }
        self.stack.push(f);
        Ok(())
    }

    fn event(&mut self, ev: Event) -> Result<()> {
        match ev {
            Event::Scalar(s, style, anchor, tag) => {
                let v = match &tag {
                    Some(t) if t.is_yaml_core_schema() => core_scalar(&s, &t.suffix).expect("core")?,
                    Some(t) => {
                        tagged(t, if style == ScalarStyle::Plain { resolve(&s) } else { Value::Text(s.to_string()) })
                    }
                    None if style == ScalarStyle::Plain => resolve(&s),
                    None => Value::Text(s.to_string()),
                };
                let merge = tag.is_none() && style == ScalarStyle::Plain && s == "<<";
                let expecting_key = matches!(self.stack.last(), Some(Frame::Map { key: None, .. }));
                self.push(v, anchor, merge && expecting_key)?;
            }
            Event::Alias(id) => {
                let (v, n) = self.anchors.get(&id).cloned().ok_or_else(|| Error::op("alias to an unknown anchor"))?;
                self.nodes += n;
                if self.nodes > MAX_NODES {
                    return Err(Error::op(format!("aliases expand to more than {MAX_NODES} values")));
                }
                self.push(v, 0, false)?;
            }
            Event::SequenceStart(anchor, tag) => {
                self.open(Frame::Seq { anchor, tag: tag.map(|t| t.into_owned()), items: Vec::new() })?
            }
            Event::MappingStart(anchor, tag) => self.open(Frame::Map {
                anchor,
                tag: tag.map(|t| t.into_owned()),
                map: BTreeMap::new(),
                key: None,
                merges: Vec::new(),
            })?,
            Event::SequenceEnd | Event::MappingEnd => {
                let (v, anchor, tag) = match self.stack.pop().expect("balanced events") {
                    Frame::Seq { anchor, tag, items } => (Value::List(items), anchor, tag),
                    Frame::Map { anchor, tag, mut map, merges, .. } => {
                        // Merged keys never replace the map's own; earlier merges win.
                        for m in merges {
                            let sources = match m {
                                Value::List(l) => l,
                                other => vec![other],
                            };
                            for s in sources {
                                let Value::Map(sm) = s else {
                                    return Err(Error::op("a << merge key needs a map or a list of maps"));
                                };
                                for (k, v) in sm {
                                    map.entry(k).or_insert(v);
                                }
                            }
                        }
                        (Value::Map(map), anchor, tag)
                    }
                };
                let v = match tag {
                    Some(t) if !t.is_yaml_core_schema() => tagged(&t, v),
                    _ => v,
                };
                self.nodes += 1;
                self.push(v, anchor, false)?;
            }
            _ => {}
        }
        Ok(())
    }
}

fn yaml_parse(v: Value, a: &Args) -> Result<Value> {
    let text = v.into_text()?;
    let mut loader = Loader { anchors: HashMap::new(), stack: Vec::new(), docs: Vec::new(), nodes: 0 };
    for ev in Parser::new_from_str(&text) {
        let (ev, _) = ev.map_err(|e| Error::op(format!("invalid YAML: {e}")))?;
        loader.event(ev)?;
    }
    let mut docs = loader.docs;
    if a.bool("all") {
        return Ok(Value::List(docs));
    }
    match docs.len() {
        0 => Ok(Value::Null),
        1 => Ok(docs.remove(0)),
        n => Err(Error::op(format!("{n} YAML documents; use all=true to read them all"))),
    }
}

// ---------- writing ----------

/// Whether text can be written as a plain scalar and read back as the same
/// text, by YAML 1.2 and by YAML 1.1 readers such as PyYAML.
fn plain_ok(s: &str) -> bool {
    let Some(first) = s.chars().next() else { return false };
    if !matches!(resolve(s), Value::Text(_)) {
        return false;
    }
    // YAML 1.1 booleans and numbers (1_000, 0777, 0b11, 1:30, .5e3...).
    let lower = s.to_ascii_lowercase();
    if matches!(lower.as_str(), "y" | "n" | "yes" | "no" | "on" | "off" | "=" | "<<") {
        return false;
    }
    let numberish = s.trim_start_matches(['-', '+', '.']);
    if numberish.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_hexdigit() || "_:.+-xXoObB".contains(c))
    {
        return false;
    }
    if "-?:,[]{}#&*!|>'\"%@` \t".contains(first) {
        return false;
    }
    if s.ends_with([' ', '\t', ':']) || s.contains(": ") || s.contains(" #") || s.contains(":\t") {
        return false;
    }
    s.chars().all(|c| !c.is_control() && !matches!(c, '\u{feff}' | '\u{2028}' | '\u{2029}' | '\u{85}'))
}

fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\x{:02x}", c as u32)),
            '\u{85}' | '\u{feff}' | '\u{2028}' | '\u{2029}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Text that suits a `|` literal block: several lines, nothing that needs
/// escaping, and no leading space (which would need an indent indicator).
fn literal_ok(s: &str) -> bool {
    s.contains('\n')
        && !s.starts_with([' ', '\n'])
        && s.chars().all(|c| {
            c == '\n' || c == '\t' || !(c.is_control() || matches!(c, '\u{feff}' | '\u{2028}' | '\u{2029}' | '\u{85}'))
        })
}

fn scalar_text(s: &str) -> String {
    if plain_ok(s) { s.to_string() } else { quoted(s) }
}

fn float_text(f: f64) -> String {
    if f.is_nan() {
        ".nan".into()
    } else if f.is_infinite() {
        if f > 0.0 { ".inf".into() } else { "-.inf".into() }
    } else {
        // Debug keeps a ".0" on whole numbers, so they read back as floats.
        // YAML 1.1 also needs a "." and a signed exponent: 1e20 -> 1.0e+20.
        let d = format!("{f:?}");
        match d.split_once('e') {
            Some((m, e)) => {
                let m = if m.contains('.') { m.to_string() } else { format!("{m}.0") };
                let e = if e.starts_with('-') { e.to_string() } else { format!("+{e}") };
                format!("{m}e{e}")
            }
            None => d,
        }
    }
}

/// A tag for a {tag, value} map whose tag starts with `!`.
fn tag_of(m: &BTreeMap<String, Value>) -> Option<(&str, &Value)> {
    match (m.len(), m.get("tag"), m.get("value")) {
        (2, Some(Value::Text(t)), Some(v)) if t.starts_with('!') && !t.contains(char::is_whitespace) => {
            Some((t.as_str(), v))
        }
        _ => None,
    }
}

/// Write `v` after a `key:` or `- ` (or at the top level, `indent` 0 and
/// `inline` false). Scalars and empty collections go on the same line;
/// others start a new, indented block.
fn emit(out: &mut String, v: &Value, indent: usize, after_dash: bool) {
    let pad = " ".repeat(indent);
    if let Value::Map(m) = v
        && let Some((tag, inner)) = tag_of(m)
    {
        out.push_str(tag);
        match inner {
            Value::Map(im) if !im.is_empty() && tag_of(im).is_none() => {
                out.push('\n');
                emit_map(out, im, indent);
            }
            Value::List(l) if !l.is_empty() => {
                out.push('\n');
                emit_list(out, l, indent);
            }
            _ => {
                out.push(' ');
                emit(out, inner, indent, false);
            }
        }
        return;
    }
    match v {
        Value::Map(m) if !m.is_empty() => {
            if after_dash {
                // "- key: value" with the rest of the map lined up under it.
                let mut first = true;
                for (k, val) in m {
                    if !first {
                        out.push_str(&pad);
                    }
                    first = false;
                    emit_pair(out, k, val, indent);
                }
            } else {
                out.push('\n');
                emit_map(out, m, indent);
            }
        }
        Value::List(l) if !l.is_empty() => {
            out.push('\n');
            emit_list(out, l, indent);
        }
        Value::Map(_) => out.push_str("{}\n"),
        Value::List(_) => out.push_str("[]\n"),
        Value::Text(s) => emit_text(out, s, indent),
        Value::Bytes(b) => match std::str::from_utf8(b) {
            Ok(s) => emit_text(out, s, indent),
            Err(_) => {
                out.push_str("!!binary ");
                out.push_str(&BASE64.encode(b));
                out.push('\n');
            }
        },
        Value::Null => out.push_str("null\n"),
        Value::Bool(b) => out.push_str(if *b { "true\n" } else { "false\n" }),
        Value::Int(i) => out.push_str(&format!("{i}\n")),
        Value::Float(f) => {
            out.push_str(&float_text(*f));
            out.push('\n');
        }
    }
}

fn emit_text(out: &mut String, s: &str, indent: usize) {
    if !literal_ok(s) {
        out.push_str(&scalar_text(s));
        out.push('\n');
        return;
    }
    let body = s.trim_end_matches('\n');
    let trailing = s.len() - body.len();
    out.push_str(match trailing {
        0 => "|-",
        1 => "|",
        _ => "|+",
    });
    out.push('\n');
    let pad = " ".repeat(if indent == 0 { 2 } else { indent });
    for line in body.split('\n') {
        if !line.is_empty() {
            out.push_str(&pad);
            out.push_str(line);
        }
        out.push('\n');
    }
    for _ in 1..trailing {
        out.push('\n');
    }
}

fn emit_pair(out: &mut String, k: &str, v: &Value, indent: usize) {
    out.push_str(&scalar_text(k));
    out.push(':');
    let block = matches!(v, Value::Map(m) if !m.is_empty() && tag_of(m).is_none())
        || matches!(v, Value::List(l) if !l.is_empty());
    if !block {
        out.push(' ');
    }
    // Lists under a key are indented too, which every reader accepts.
    emit(out, v, indent + 2, false);
}

fn emit_map(out: &mut String, m: &BTreeMap<String, Value>, indent: usize) {
    let pad = " ".repeat(indent);
    for (k, v) in m {
        out.push_str(&pad);
        emit_pair(out, k, v, indent);
    }
}

fn emit_list(out: &mut String, l: &[Value], indent: usize) {
    let pad = " ".repeat(indent);
    for v in l {
        out.push_str(&pad);
        out.push('-');
        let nested_list = matches!(v, Value::List(inner) if !inner.is_empty());
        if nested_list {
            emit(out, v, indent + 2, false);
        } else {
            out.push(' ');
            emit(out, v, indent + 2, true);
        }
    }
}

fn yaml_format(v: &Value) -> String {
    let mut out = String::new();
    match v {
        Value::Map(m) if !m.is_empty() && tag_of(m).is_none() => emit_map(&mut out, m, 0),
        Value::List(l) if !l.is_empty() => emit_list(&mut out, l, 0),
        other => emit(&mut out, other, 0, false),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use super::*;

    fn json(v: &Value) -> String {
        v.to_json().to_string()
    }

    fn parse(s: &str) -> String {
        json(&op("yaml_parse", s, &[]))
    }

    #[test]
    fn core_schema() {
        let doc = "a: ~\nb: null\nc:\nd: true\ne: False\nf: 42\ng: -0x2a\nh: 0x2a\ni: 0o52\nj: 1.5\nk: .5\nl: 1e3\n\
                   m: yes\nn: '42'\no: \"true\"\np: 99999999999999999999\nq: 1_000\nr: 0777\ns: 2001-12-14\nt: -.inf\n";
        assert_eq!(
            parse(doc),
            r#"{"a":null,"b":null,"c":null,"d":true,"e":false,"f":42,"g":"-0x2a","h":42,"i":42,"j":1.5,"k":0.5,"l":1000.0,"m":"yes","n":"42","o":"true","p":"99999999999999999999","q":"1_000","r":777,"s":"2001-12-14","t":null}"#
        );
        let v = op("yaml_parse", ".nan", &[]);
        assert!(matches!(v, Value::Float(f) if f.is_nan()));
    }

    #[test]
    fn structure_tags_and_aliases() {
        let doc = "base: &b {x: 1, y: 2}\nlist: [1, [2, 3], {k: v}]\nderived:\n  <<: *b\n  y: 3\n\
                   both:\n  <<: [*b, {z: 9, x: 0}]\nsame: *b\nquoted_merge: {'<<': 1}\n\
                   bin: !!binary aGk=\nstr: !!str 12\nf: !!float 3\nref: !Ref Bucket\n\
                   sub: !Sub\n  - '${A}'\n  - {A: 1}\n? [complex, key]\n: 1\n1: int key\nnull: k\n";
        assert_eq!(
            parse(doc),
            concat!(
                r#"{"1":"int key","[\"complex\",\"key\"]":1,"base":{"x":1,"y":2},"bin":"hi","both":{"x":1,"y":2,"z":9},"#,
                r#""derived":{"x":1,"y":3},"f":3.0,"list":[1,[2,3],{"k":"v"}],"null":"k","quoted_merge":{"<<":1},"#,
                r#""ref":{"tag":"!Ref","value":"Bucket"},"same":{"x":1,"y":2},"str":"12","#,
                r#""sub":{"tag":"!Sub","value":["${A}",{"A":1}]}}"#
            )
        );
        let bin = op("yaml_parse", "!!binary /wA=", &[]);
        assert_eq!(bin, Value::Bytes(vec![0xff, 0]));
        assert!(try_op("yaml_parse", "!!int abc", &[]).is_err());
        assert!(try_op("yaml_parse", "a: *nope", &[]).is_err());
    }

    #[test]
    fn documents_and_limits() {
        assert_eq!(op("yaml_parse", "", &[]), Value::Null);
        assert_eq!(op("yaml_parse", "# just a comment\n", &[]), Value::Null);
        assert!(try_op("yaml_parse", "a\n---\nb\n", &[]).is_err());
        assert_eq!(json(&op("yaml_parse", "a\n---\nb\n...\n", &[("all", Value::Bool(true))])), r#"["a","b"]"#);
        assert!(try_op("yaml_parse", "a: [1, 2\n", &[]).is_err());
        assert!(try_op("yaml_parse", "a: b: c\n", &[]).is_err());
        // Billion laughs: nine levels of nine aliases.
        let mut lol = String::from("a: &a [x, x, x, x, x, x, x, x, x]\n");
        for (prev, name) in "abcdefgh".chars().zip("bcdefghi".chars()) {
            lol.push_str(&format!("{name}: &{name} [{}]\n", vec![format!("*{prev}"); 9].join(", ")));
        }
        let err = try_op("yaml_parse", lol.as_str(), &[]).unwrap_err().to_string();
        assert!(err.contains("aliases expand"), "{err}");
        let deep = format!("{}1{}", "[".repeat(300), "]".repeat(300));
        assert!(try_op("yaml_parse", deep.as_str(), &[]).is_err());
    }

    #[test]
    fn formats() {
        let v = op(
            "json_parse",
            r#"{"name": "web", "ports": [80, 443], "env": {"A": "yes", "B": "1_000", "C": "", "D": "x: y"},
                "items": [{"a": 1, "b": [true, null]}, [1, 2], [], {}], "text": "line 1\nline 2\n", "f": 2.0,
                "nested": {"deep": {"k": "v"}}, "-dash": "-", "multi": "a\n\nb", "keep": "x\n\n"}"#,
            &[],
        );
        let y = op("yaml_format", v.clone(), &[]).into_text().unwrap();
        assert_eq!(
            y,
            "\"-dash\": \"-\"\nenv:\n  A: \"yes\"\n  B: \"1_000\"\n  C: \"\"\n  D: \"x: y\"\nf: 2.0\nitems:\n  - a: 1\n    b:\n      - true\n      - null\n  -\n    - 1\n    - 2\n  - []\n  - {}\nkeep: |+\n  x\n\nmulti: |-\n  a\n\n  b\nname: web\nnested:\n  deep:\n    k: v\nports:\n  - 80\n  - 443\ntext: |\n  line 1\n  line 2\n"
        );
        assert_eq!(op("yaml_parse", y.as_str(), &[]), v);
        for (v, want) in [
            (Value::Null, "null\n"),
            (Value::Text("hello".into()), "hello\n"),
            (Value::Text("42".into()), "\"42\"\n"),
            (Value::Text("tab\there\u{7}".into()), "\"tab\\there\\x07\"\n"),
            (Value::Bytes(vec![0xff, 0]), "!!binary /wA=\n"),
            (Value::Float(f64::NEG_INFINITY), "-.inf\n"),
            (Value::Float(1e300), "1.0e+300\n"),
            (Value::Float(-2.5e-7), "-2.5e-7\n"),
        ] {
            assert_eq!(op("yaml_format", v.clone(), &[]), Value::Text(want.into()), "{v:?}");
            assert_eq!(op("yaml_parse", want, &[]), v, "{want:?}");
        }
        // Tags round trip.
        let cfn = "Bucket: !Ref Name\nSub: !Sub\n  - ${A}\n  - A: 1\n";
        let v = op("yaml_parse", cfn, &[]);
        let back = op("yaml_format", v.clone(), &[]);
        assert_eq!(op("yaml_parse", back, &[]), v);
    }
}
