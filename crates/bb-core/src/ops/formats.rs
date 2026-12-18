//! Structured text and binary formats: CSV and protobuf.

use std::collections::BTreeMap;

use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "csv_parse",
        category: Category::Data,
        description: "Parse CSV (RFC 4180: quoted fields may hold delimiters, quotes as \"\" and newlines). \
                      With a header, each row becomes a map keyed by column name; without, a list of fields. \
                      Fields stay text. Blank lines are skipped.",
        args: &[
            ArgSpec::text("delimiter", ",", "Field separator: one character, or \"tab\""),
            ArgSpec::bool("header", true, "The first row names the columns"),
        ],
        input: Kind::Text,
        output: Kind::List,
        run: Runner::Sync(csv_parse),
    },
    OpDef {
        name: "csv_format",
        category: Category::Data,
        description: "Write CSV. Takes a list of maps (columns from `columns`, or every key in the order first seen), \
                      a list of lists, a single map, or a single list (one row). \
                      Fields are quoted only when needed; nested values are written as JSON.",
        args: &[
            ArgSpec::text("delimiter", ",", "Field separator: one character, or \"tab\""),
            ArgSpec::bool("header", true, "Write a header row (for maps)"),
            ArgSpec::text("columns", "", "Comma-separated columns to write, in order (maps only; empty = all)"),
        ],
        input: Kind::Any,
        output: Kind::Text,
        run: Runner::Sync(csv_format),
    },
    OpDef {
        name: "protobuf_decode",
        category: Category::Data,
        description: "Decode a protobuf message without its schema, into a map from field number to value \
                      (a list when a field repeats). Varints become integers; fixed-width fields integers or floats \
                      (`fixed`); length-delimited fields become text when they are printable, else a nested \
                      message when they parse as one, else bytes.",
        args: &[ArgSpec::choice("fixed", &["int", "float"], "int", "How to read 32- and 64-bit fixed fields")],
        input: Kind::Bytes,
        output: Kind::Map,
        run: Runner::Sync(protobuf_decode),
    },
    OpDef {
        name: "protobuf_encode",
        category: Category::Data,
        description: "Encode a map from field number to value as a protobuf message (JSON text is parsed first), \
                      the reverse of protobuf_decode: integers and booleans as varints, floats as 64-bit doubles, \
                      text and bytes length-delimited, maps as nested messages, lists as repeated fields, nulls left out.",
        args: &[],
        input: Kind::Any,
        output: Kind::Bytes,
        run: Runner::Sync(protobuf_encode),
    },
];

fn delimiter(a: &Args) -> Result<char> {
    match a.str("delimiter") {
        "tab" | "\\t" => Ok('\t'),
        d => {
            let mut c = d.chars();
            match (c.next(), c.next()) {
                (Some(ch), None) if ch != '"' && ch != '\n' && ch != '\r' => Ok(ch),
                _ => Err(Error::Arg(format!("`delimiter` must be one character (not a quote or newline), got {d:?}"))),
            }
        }
    }
}

/// Split CSV text into rows of fields.
pub(crate) fn parse_rows(s: &str, delim: char) -> Result<Vec<Vec<String>>> {
    let s = s.strip_prefix('\u{feff}').unwrap_or(s);
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = s.chars().peekable();
    let mut line = 1;
    // Whether the current row has anything in it (so blank lines can be skipped).
    let mut started = false;
    while let Some(c) = chars.next() {
        match c {
            '"' if field.is_empty() => {
                started = true;
                let quote_line = line;
                loop {
                    match chars.next() {
                        Some('"') if chars.peek() == Some(&'"') => {
                            chars.next();
                            field.push('"');
                        }
                        Some('"') => break,
                        Some(c) => {
                            if c == '\n' {
                                line += 1;
                            }
                            field.push(c);
                        }
                        None => {
                            return Err(Error::op(format!(
                                "CSV: a quoted field opened on line {quote_line} is never closed"
                            )));
                        }
                    }
                }
            }
            c if c == delim => {
                started = true;
                row.push(std::mem::take(&mut field));
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                line += 1;
                if started {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                started = false;
            }
            c => {
                started = true;
                field.push(c);
            }
        }
    }
    if started {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

fn csv_parse(v: Value, a: &Args) -> Result<Value> {
    let rows = parse_rows(&v.into_text()?, delimiter(a)?)?;
    let text_row = |r: Vec<String>| Value::List(r.into_iter().map(Value::Text).collect());
    if !a.bool("header") {
        return Ok(Value::List(rows.into_iter().map(text_row).collect()));
    }
    let mut rows = rows.into_iter();
    let Some(head) = rows.next() else { return Ok(Value::List(vec![])) };
    // Repeated or blank names get a suffix / their position, so no column is lost.
    let mut names: Vec<String> = Vec::with_capacity(head.len());
    for (i, h) in head.into_iter().enumerate() {
        let base = if h.is_empty() { i.to_string() } else { h };
        let mut name = base.clone();
        let mut n = 2;
        while names.contains(&name) {
            name = format!("{base}_{n}");
            n += 1;
        }
        names.push(name);
    }
    Ok(Value::List(
        rows.map(|r| {
            let mut m = BTreeMap::new();
            let len = r.len();
            for (i, f) in r.into_iter().enumerate() {
                let key = names.get(i).cloned().unwrap_or_else(|| i.to_string());
                m.insert(key, Value::Text(f));
            }
            // Short rows still have every column.
            for name in names.iter().skip(len) {
                m.insert(name.clone(), Value::Text(String::new()));
            }
            Value::Map(m)
        })
        .collect(),
    ))
}

fn is_scalar(v: &Value) -> bool {
    !matches!(v, Value::List(_) | Value::Map(_))
}

fn cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
        v => v.clone().into_text().unwrap_or_default(),
    }
}

fn write_row(out: &mut String, fields: impl IntoIterator<Item = String>, delim: char) {
    if !out.is_empty() {
        out.push('\n');
    }
    for (i, f) in fields.into_iter().enumerate() {
        if i > 0 {
            out.push(delim);
        }
        if f.contains([delim, '"', '\n', '\r']) {
            out.push('"');
            out.push_str(&f.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(&f);
        }
    }
}

fn csv_format(v: Value, a: &Args) -> Result<Value> {
    let delim = delimiter(a)?;
    let rows = match v {
        Value::Map(m) => vec![Value::Map(m)],
        Value::List(l) if l.iter().all(is_scalar) && !l.is_empty() => vec![Value::List(l)],
        Value::List(l) => l,
        other => vec![Value::List(vec![other])],
    };
    let mut out = String::new();
    if rows.iter().any(|r| matches!(r, Value::Map(_))) {
        let columns: Vec<String> = match a.str("columns") {
            "" => {
                let mut cols: Vec<String> = Vec::new();
                for r in &rows {
                    if let Value::Map(m) = r {
                        cols.extend(m.keys().filter(|k| !cols.contains(k)).cloned().collect::<Vec<_>>());
                    }
                }
                cols
            }
            c => c.split(',').map(|s| s.trim().to_string()).collect(),
        };
        if a.bool("header") {
            write_row(&mut out, columns.iter().cloned(), delim);
        }
        for r in &rows {
            match r {
                Value::Map(m) => {
                    write_row(&mut out, columns.iter().map(|c| m.get(c).map(cell).unwrap_or_default()), delim)
                }
                other => {
                    return Err(Error::Type(format!(
                        "csv_format: expected every row to be a map, got {}",
                        other.kind()
                    )));
                }
            }
        }
    } else {
        for r in rows {
            match r {
                Value::List(fields) => write_row(&mut out, fields.iter().map(cell), delim),
                other => write_row(&mut out, [cell(&other)], delim),
            }
        }
    }
    Ok(Value::Text(out))
}

fn read_varint(b: &[u8], pos: &mut usize) -> Option<u64> {
    let mut out = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*pos)?;
        *pos += 1;
        out |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(out);
        }
    }
    None
}

/// Printable text: UTF-8 with no control characters except tab and newlines.
fn printable(b: &[u8]) -> Option<&str> {
    let s = std::str::from_utf8(b).ok()?;
    s.chars().all(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r')).then_some(s)
}

/// Parse a whole message, or say why not (with the byte offset).
fn parse_message(b: &[u8], float: bool, depth: usize) -> std::result::Result<BTreeMap<String, Value>, String> {
    let mut fields: BTreeMap<String, Value> = BTreeMap::new();
    let mut pos = 0;
    while pos < b.len() {
        let at = pos;
        let tag = read_varint(b, &mut pos).ok_or(format!("bad field tag at byte {at}"))?;
        let (field, wire) = (tag >> 3, tag & 7);
        if field == 0 || field > (1 << 29) - 1 {
            return Err(format!("invalid field number {field} at byte {at}"));
        }
        let take = |pos: &mut usize, n: usize| -> std::result::Result<&[u8], String> {
            let end = pos
                .checked_add(n)
                .filter(|&e| e <= b.len())
                .ok_or(format!("field {field} at byte {at} runs past the end"))?;
            let s = &b[*pos..end];
            *pos = end;
            Ok(s)
        };
        let value = match wire {
            0 => {
                Value::Int(read_varint(b, &mut pos).ok_or(format!("bad varint in field {field} at byte {at}"))? as i64)
            }
            1 => {
                let raw = u64::from_le_bytes(take(&mut pos, 8)?.try_into().expect("8 bytes"));
                if float { Value::Float(f64::from_bits(raw)) } else { Value::Int(raw as i64) }
            }
            5 => {
                let raw = u32::from_le_bytes(take(&mut pos, 4)?.try_into().expect("4 bytes"));
                if float { Value::Float(f64::from(f32::from_bits(raw))) } else { Value::Int(i64::from(raw)) }
            }
            2 => {
                let len = read_varint(b, &mut pos).ok_or(format!("bad length in field {field} at byte {at}"))?;
                let data = take(&mut pos, usize::try_from(len).map_err(|_| format!("field {field} is too long"))?)?;
                if let Some(s) = printable(data) {
                    Value::Text(s.to_string())
                } else if let Some(m) = (depth < 32).then(|| parse_message(data, float, depth + 1).ok()).flatten() {
                    Value::Map(m)
                } else {
                    Value::Bytes(data.to_vec())
                }
            }
            w => return Err(format!("unsupported wire type {w} in field {field} at byte {at}")),
        };
        match fields.get_mut(&field.to_string()) {
            Some(Value::List(l)) => l.push(value),
            Some(prev) => *prev = Value::List(vec![std::mem::replace(prev, Value::Null), value]),
            None => {
                fields.insert(field.to_string(), value);
            }
        }
    }
    Ok(fields)
}

fn protobuf_decode(v: Value, a: &Args) -> Result<Value> {
    parse_message(&v.into_bytes(), a.str("fixed") == "float", 0)
        .map(Value::Map)
        .map_err(|e| Error::op(format!("not a protobuf message: {e}")))
}

fn write_varint(out: &mut Vec<u8>, mut x: u64) {
    while x >= 0x80 {
        out.push((x as u8) | 0x80);
        x >>= 7;
    }
    out.push(x as u8);
}

fn encode_message(m: &BTreeMap<String, Value>, out: &mut Vec<u8>) -> Result<()> {
    let mut fields: Vec<(u64, &Value)> = Vec::with_capacity(m.len());
    for (k, v) in m {
        let n: u64 = k
            .parse()
            .ok()
            .filter(|n| (1..(1 << 29)).contains(n))
            .ok_or_else(|| Error::op(format!("protobuf field names are numbers from 1 to 536870911, got {k:?}")))?;
        fields.push((n, v));
    }
    fields.sort_by_key(|(n, _)| *n);
    for (n, v) in fields {
        match v {
            Value::List(items) => {
                for item in items {
                    encode_field(n, item, out)?;
                }
            }
            v => encode_field(n, v, out)?,
        }
    }
    Ok(())
}

fn encode_field(n: u64, v: &Value, out: &mut Vec<u8>) -> Result<()> {
    let len_delimited = |out: &mut Vec<u8>, data: &[u8]| {
        write_varint(out, n << 3 | 2);
        write_varint(out, data.len() as u64);
        out.extend_from_slice(data);
    };
    match v {
        Value::Null => {}
        Value::Bool(b) => {
            write_varint(out, n << 3);
            write_varint(out, u64::from(*b));
        }
        Value::Int(i) => {
            write_varint(out, n << 3);
            write_varint(out, *i as u64);
        }
        Value::Float(f) => {
            write_varint(out, n << 3 | 1);
            out.extend_from_slice(&f.to_le_bytes());
        }
        Value::Text(s) => len_delimited(out, s.as_bytes()),
        Value::Bytes(b) => len_delimited(out, b),
        Value::Map(m) => {
            let mut inner = Vec::new();
            encode_message(m, &mut inner)?;
            len_delimited(out, &inner);
        }
        Value::List(_) => return Err(Error::op(format!("protobuf field {n}: a list inside a list can't be encoded"))),
    }
    Ok(())
}

fn protobuf_encode(v: Value, _: &Args) -> Result<Value> {
    let m = match v {
        Value::Map(m) => m,
        other => match Value::from_json(
            serde_json::from_str(&other.into_text()?)
                .map_err(|e| Error::op(format!("expected a map or JSON object: {e}")))?,
        ) {
            Value::Map(m) => m,
            other => return Err(Error::op(format!("expected a map or JSON object, got {}", other.kind()))),
        },
    };
    let mut out = Vec::new();
    encode_message(&m, &mut out)?;
    Ok(Value::Bytes(out))
}

#[cfg(test)]
mod tests {
    use crate::ops::test_util::{op, try_op};
    use crate::value::Value;

    fn json(v: &Value) -> String {
        v.to_json().to_string()
    }

    #[test]
    fn parses_quotes_newlines_and_crlf() {
        let src = "name,note\r\n\"Smith, J\",\"said \"\"hi\"\"\nthen left\"\r\n\r\nbob,\n";
        let v = op("csv_parse", src, &[]);
        assert_eq!(json(&v), r#"[{"name":"Smith, J","note":"said \"hi\"\nthen left"},{"name":"bob","note":""}]"#);
        let v = op("csv_parse", "a,b\n1,2", &[("header", Value::Bool(false))]);
        assert_eq!(json(&v), r#"[["a","b"],["1","2"]]"#);
        let v = op("csv_parse", "a\tb c\n", &[("header", Value::Bool(false)), ("delimiter", "tab".into())]);
        assert_eq!(json(&v), r#"[["a","b c"]]"#);
    }

    #[test]
    fn ragged_rows_and_odd_headers() {
        let v = op("csv_parse", "\u{feff}a,a,\n1\n1,2,3,4\n", &[]);
        assert_eq!(json(&v), r#"[{"2":"","a":"1","a_2":""},{"2":"3","3":"4","a":"1","a_2":"2"}]"#);
        assert_eq!(json(&op("csv_parse", "", &[])), "[]");
        let e = try_op("csv_parse", "a\n\"open,1\n2", &[]).unwrap_err();
        assert!(e.to_string().contains("line 2"), "{e}");
        assert!(try_op("csv_parse", "a", &[("delimiter", ";;".into())]).is_err());
    }

    fn hex(s: &str) -> Value {
        Value::Bytes(data_encoding::HEXLOWER.decode(s.replace(' ', "").as_bytes()).unwrap())
    }

    #[test]
    fn decodes_protobuf() {
        // From the protobuf encoding guide: Test1 { a: 150 } and Test2 { b: "testing" }.
        assert_eq!(json(&op("protobuf_decode", hex("08 96 01"), &[])), r#"{"1":150}"#);
        assert_eq!(json(&op("protobuf_decode", hex("12 07 74 65 73 74 69 6e 67"), &[])), r#"{"2":"testing"}"#);
        // Test3 { c: Test1 { a: 150 } }, a repeated field, a negative int64 and fixed fields.
        let msg = "1a 03 08 96 01  20 01 20 02 20 03  28 ff ff ff ff ff ff ff ff ff 01  31 00 00 00 00 00 00 f8 3f  3d 00 00 20 40";
        assert_eq!(
            json(&op("protobuf_decode", hex(msg), &[])),
            r#"{"3":{"1":150},"4":[1,2,3],"5":-1,"6":4609434218613702656,"7":1075838976}"#
        );
        assert_eq!(
            json(&op("protobuf_decode", hex(msg), &[("fixed", "float".into())])),
            r#"{"3":{"1":150},"4":[1,2,3],"5":-1,"6":1.5,"7":2.5}"#
        );
        // Bytes that are neither text nor a message stay bytes.
        assert_eq!(op("protobuf_decode", hex("0a 02 ff 00"), &[]).into_map().unwrap()["1"], hex("ff 00"));
        for bad in ["08", "12 05 61", "0f", "00 01", ""] {
            let r = try_op("protobuf_decode", hex(bad), &[]);
            if bad.is_empty() {
                assert_eq!(json(&r.unwrap().unwrap()), "{}");
            } else {
                assert!(r.unwrap_err().to_string().contains("not a protobuf"), "{bad}");
            }
        }
    }

    #[test]
    fn encodes_protobuf() {
        let enc = |j: &str| data_encoding::HEXLOWER.encode(&op("protobuf_encode", j, &[]).into_bytes());
        // The encoding guide's examples again, the other way.
        assert_eq!(enc(r#"{"1": 150}"#), "089601");
        assert_eq!(enc(r#"{"2": "testing"}"#), "120774657374696e67");
        assert_eq!(enc(r#"{"3": {"1": 150}}"#), "1a03089601");
        // Fields in number order (10 after 2), repeats, negatives, bools, doubles; nulls skipped.
        let msg = r#"{"10": true, "2": [1, 2], "5": -1, "6": 1.5, "7": null}"#;
        assert_eq!(enc(msg), "1001100228ffffffffffffffffff0131000000000000f83f5001");
        // Round trip through protobuf_decode.
        let v =
            Value::from_json(serde_json::json!({"1": 150, "2": "testing", "3": {"1": [1, 2, 3], "4": "x"}, "5": -7}));
        let back = op("protobuf_decode", op("protobuf_encode", v.clone(), &[]), &[]);
        assert_eq!(back, v);
        assert!(try_op("protobuf_encode", r#"{"name": 1}"#, &[]).unwrap_err().to_string().contains("numbers"));
        assert!(try_op("protobuf_encode", r#"{"0": 1}"#, &[]).is_err());
        assert!(try_op("protobuf_encode", "[1]", &[]).is_err());
    }

    #[test]
    fn formats_rows_and_round_trips() {
        let src = "name,note\n\"Smith, J\",\"said \"\"hi\"\"\nthen left\"\nbob,";
        let parsed = op("csv_parse", src, &[]);
        assert_eq!(op("csv_format", parsed.clone(), &[]), Value::Text(src.into()));
        let v = op("csv_format", parsed, &[("columns", "note, name".into()), ("header", Value::Bool(false))]);
        assert_eq!(v, Value::Text("\"said \"\"hi\"\"\nthen left\",\"Smith, J\"\n,bob".into()));

        let rows = Value::from_json(serde_json::json!([["a", 1, null, true], ["x;y", {"k": 1}]]));
        assert_eq!(
            op("csv_format", rows, &[("delimiter", ";".into())]),
            Value::Text("a;1;;true\n\"x;y\";\"{\"\"k\"\":1}\"".into())
        );
        let one = Value::from_json(serde_json::json!(["a", "b c"]));
        assert_eq!(op("csv_format", one, &[]), Value::Text("a,b c".into()));
        let map = Value::from_json(serde_json::json!({"b": 2, "a": 1}));
        assert_eq!(op("csv_format", map, &[]), Value::Text("a,b\n1,2".into()));
    }
}
