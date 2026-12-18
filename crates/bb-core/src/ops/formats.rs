//! Structured text and binary formats: CSV.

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
