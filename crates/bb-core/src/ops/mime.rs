//! MIME: RFC 2047 encoded words, and whole messages (RFC 5322 headers,
//! RFC 2045 transfer encodings, RFC 2046 multipart, RFC 2231 parameters).

use std::collections::BTreeMap;

use std::sync::LazyLock;

use data_encoding::{BASE64, Encoding};

use super::codecs::from_quoted_printable;
use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "mime_decode",
        category: Category::Encoding,
        description: "Decode the RFC 2047 encoded words in text, as found in email headers: \
                      \"=?UTF-8?B?w6l0w6k=?=\" and \"=?iso-8859-1?Q?=E9t=E9?=\" both give \"été\". Text outside the \
                      words is kept; spaces between two adjacent words are dropped, as the RFC says, and words \
                      split in the middle of a character are joined first. Character sets: UTF-8, US-ASCII, \
                      UTF-16, and ISO-8859-1/Latin-1, which is read as Windows-1252 as browsers do; anything \
                      else is read as UTF-8, with U+FFFD for bytes that don't fit. Malformed words are left as \
                      they are. Also known as MIME header decoding or \"MIME Decoding\"; `mime_encode` is the \
                      reverse, and `mime_parse` decodes whole messages.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, _| Ok(Value::Text(decode_words(&v.into_text()?)))),
    },
    OpDef {
        name: "mime_encode",
        category: Category::Encoding,
        description: "Encode text as RFC 2047 encoded words in UTF-8, for email headers such as Subject: \
                      \"été\" -> \"=?UTF-8?B?w6l0w6k=?=\". `B` is base64; `Q` is quoted-printable-like, readable \
                      for mostly-ASCII text (\"=?UTF-8?Q?=C3=A9t=C3=A9?=\"). Long text is split into words of \
                      at most 75 characters, at character boundaries, separated by spaces. `mime_decode` is the \
                      reverse.",
        args: &[ArgSpec::choice("encoding", &["B", "Q"], "B", "B (base64) or Q (quoted-printable style)")],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(mime_encode),
    },
    OpDef {
        name: "mime_parse",
        category: Category::Data,
        description: "Parse an email or other MIME message (an .eml file) into a map. `headers` has one entry \
                      per header, named in lower case, unfolded and with encoded words decoded (a list when a \
                      header repeats, as `received` does). `content_type` is the type in lower case \
                      (\"text/plain\" by default) and `params` its parameters (`charset`, `boundary`...). \
                      `disposition` (\"attachment\", \"inline\") and `filename` appear when the part has them, \
                      with RFC 2231 and encoded-word file names decoded. Multipart parts have `parts`, a list of \
                      maps like this one; other parts have a `body` with the transfer encoding (base64, \
                      quoted-printable) undone: text for text/* parts, decoded from their charset as \
                      `mime_decode` does, and bytes otherwise. With `flat`, returns a list of every part that \
                      isn't multipart instead, in order, which suits pulling out attachments: \
                      `mime_parse(flat=true) | filter (get(\"filename\", default=\"\"))`. An attached message \
                      (message/rfc822) is kept as its body; run `mime_parse` on it again. Nesting is limited \
                      to 32 levels.",
        args: &[ArgSpec::bool("flat", false, "Return a list of the leaf parts instead of a tree")],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(mime_parse),
    },
];

/// Base64 that, like mail clients, accepts non-zero bits after the last byte.
static LENIENT_BASE64: LazyLock<Encoding> = LazyLock::new(|| {
    let mut spec = BASE64.specification();
    spec.check_trailing_bits = false;
    spec.encoding().expect("valid base64 specification")
});

// ---------- character sets ----------

/// Windows-1252's characters for 0x80-0x9F (the rest is Latin-1); 0 = undefined.
const CP1252: [u16; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0, 0,
    0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

fn decode_charset(b: &[u8], charset: &str) -> String {
    let cs = charset.trim().trim_matches('"').to_ascii_lowercase();
    match cs.as_str() {
        "iso-8859-1" | "iso8859-1" | "latin1" | "latin-1" | "l1" | "windows-1252" | "cp1252" | "x-cp1252" => b
            .iter()
            .map(|&c| match c {
                0x80..=0x9f => char::from_u32(u32::from(CP1252[usize::from(c - 0x80)]))
                    .filter(|&ch| ch != '\0')
                    .unwrap_or(c as char),
                _ => c as char,
            })
            .collect(),
        "utf-16" | "utf-16le" | "utf-16be" => {
            let (big, body) = match b {
                [0xfe, 0xff, rest @ ..] => (true, rest),
                [0xff, 0xfe, rest @ ..] => (false, rest),
                _ => (cs == "utf-16be" || cs == "utf-16", b),
            };
            let units = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| if big { u16::from_be_bytes(c) } else { u16::from_le_bytes(c) });
            char::decode_utf16(units).map(|r| r.unwrap_or('\u{fffd}')).collect()
        }
        _ => String::from_utf8_lossy(b).into_owned(),
    }
}

// ---------- encoded words ----------

/// One `=?charset?enc?text?=` word at the start of `s`: (charset, bytes, length).
fn encoded_word(s: &str) -> Option<(String, Vec<u8>, usize)> {
    let rest = s.strip_prefix("=?")?;
    let q1 = rest.find('?')?;
    let charset = &rest[..q1];
    let enc = rest.get(q1 + 1..q1 + 2)?;
    if rest.get(q1 + 2..q1 + 3)? != "?" {
        return None;
    }
    let text_start = q1 + 3;
    let end = rest[text_start..].find("?=")? + text_start;
    let text = &rest[text_start..end];
    if charset.is_empty() || text.contains(|c: char| c.is_whitespace()) {
        return None;
    }
    let bytes = match enc {
        "B" | "b" => {
            let t = text.trim_end_matches('=');
            let padded = format!("{t}{}", "=".repeat((4 - t.len() % 4) % 4));
            LENIENT_BASE64.decode(padded.as_bytes()).ok()?
        }
        "Q" | "q" => from_quoted_printable(text.replace('_', " ").as_bytes()),
        _ => return None,
    };
    // RFC 2231 adds a language: "UTF-8*en".
    let charset = charset.split('*').next().unwrap_or(charset).to_ascii_lowercase();
    Some((charset, bytes, end + 4))
}

fn decode_words(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    // Bytes of adjacent words in the same charset, decoded together.
    let mut pending: Option<(String, Vec<u8>)> = None;
    let mut i = 0;
    let flush = |out: &mut String, pending: &mut Option<(String, Vec<u8>)>| {
        if let Some((cs, b)) = pending.take() {
            out.push_str(&decode_charset(&b, &cs));
        }
    };
    while i < s.len() {
        if let Some((cs, bytes, len)) = s[i..].starts_with("=?").then(|| encoded_word(&s[i..])).flatten() {
            match &mut pending {
                Some((pcs, pb)) if *pcs == cs => pb.extend(bytes),
                _ => {
                    flush(&mut out, &mut pending);
                    pending = Some((cs, bytes));
                }
            }
            i += len;
            // Whitespace between two encoded words is dropped.
            let ws = s[i..].len() - s[i..].trim_start().len();
            if ws > 0 && s[i + ws..].starts_with("=?") && encoded_word(&s[i + ws..]).is_some() {
                i += ws;
            }
            continue;
        }
        flush(&mut out, &mut pending);
        let c = s[i..].chars().next().expect("in bounds");
        out.push(c);
        i += c.len_utf8();
    }
    flush(&mut out, &mut pending);
    out
}

fn mime_encode(v: Value, a: &Args) -> Result<Value> {
    let text = v.into_text()?;
    let q = a.str("encoding") == "Q";
    const PREFIX: usize = "=?UTF-8?B?".len() + "?=".len();
    let encode = |chunk: &str| -> String {
        if q {
            chunk
                .bytes()
                .map(|b| match b {
                    b' ' => "_".to_string(),
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'!' | b'*' | b'+' | b'-' | b'/' => {
                        (b as char).to_string()
                    }
                    _ => format!("={b:02X}"),
                })
                .collect()
        } else {
            BASE64.encode(chunk.as_bytes())
        }
    };
    let mut words = Vec::new();
    let mut start = 0;
    let mut end = 0;
    for (i, c) in text.char_indices() {
        let next = i + c.len_utf8();
        if PREFIX + encode(&text[start..next]).len() > 75 && end > start {
            words.push(encode(&text[start..end]));
            start = end;
        }
        end = next;
    }
    if end > start || words.is_empty() {
        words.push(encode(&text[start..end]));
    }
    let e = if q { 'Q' } else { 'B' };
    Ok(Value::Text(words.iter().map(|w| format!("=?UTF-8?{e}?{w}?=")).collect::<Vec<_>>().join(" ")))
}

// ---------- messages ----------

const MAX_DEPTH: usize = 32;

/// Split an entity into its header block and body at the first empty line.
fn split_entity(b: &[u8]) -> (&[u8], &[u8]) {
    let mut pos = 0;
    // An entity that starts with an empty line has no headers.
    for line in b.split_inclusive(|&c| c == b'\n') {
        if line == b"\n" || line == b"\r\n" {
            return (&b[..pos], &b[pos + line.len()..]);
        }
        pos += line.len();
    }
    (b, &[])
}

/// Header lines unfolded into (lower-case name, raw value).
fn parse_headers(block: &[u8]) -> Vec<(String, String)> {
    let text = match std::str::from_utf8(block) {
        Ok(s) => s.to_string(),
        Err(_) => decode_charset(block, "windows-1252"),
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some((_, v)) = out.last_mut() {
                v.push(' ');
                v.push_str(line.trim());
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            if !name.is_empty() && !name.contains(' ') {
                out.push((name.to_ascii_lowercase(), value.trim().to_string()));
            }
        }
    }
    out
}

/// `type/subtype; a=1; b="x y"` into the lower-case value and its
/// parameters, with RFC 2231 continuations (`b*0=`, `b*1=`) and charsets
/// (`b*=utf-8''%C3%A9`) decoded.
fn parse_params(value: &str) -> (String, BTreeMap<String, String>) {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for c in value.chars() {
        if escaped {
            cur.push(c);
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
            cur.push(c);
        } else if c == ';' && !quoted {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    parts.push(cur);
    let main = parts[0].trim().to_ascii_lowercase();
    // name -> (section, extended, value), to join continuations in order.
    let mut pieces: BTreeMap<String, Vec<(u32, bool, String)>> = BTreeMap::new();
    for p in &parts[1..] {
        let Some((k, v)) = p.split_once('=') else { continue };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim();
        let v = if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') { &v[1..v.len() - 1] } else { v };
        let (k, extended) = match k.strip_suffix('*') {
            Some(base) => (base.to_string(), true),
            None => (k, false),
        };
        let (name, section) = match k.split_once('*') {
            Some((n, sec)) => match sec.parse::<u32>() {
                Ok(s) => (n.to_string(), s),
                Err(_) => continue,
            },
            None => (k, 0),
        };
        pieces.entry(name).or_default().push((section, extended, v.to_string()));
    }
    let mut params = BTreeMap::new();
    for (name, mut ps) in pieces {
        ps.sort_by_key(|p| p.0);
        let mut charset = String::new();
        let mut bytes = Vec::new();
        for (i, (_, extended, v)) in ps.iter().enumerate() {
            let mut v = v.as_str();
            if *extended {
                if i == 0
                    && let Some((cs, rest)) = v.split_once('\'')
                    && let Some((_lang, rest)) = rest.split_once('\'')
                {
                    charset = cs.to_string();
                    v = rest;
                }
                bytes.extend(percent_encoding::percent_decode_str(v));
            } else {
                bytes.extend_from_slice(v.as_bytes());
            }
        }
        params.insert(name, decode_charset(&bytes, if charset.is_empty() { "utf-8" } else { &charset }));
    }
    (main, params)
}

fn decode_body(body: &[u8], cte: &str) -> Vec<u8> {
    match cte {
        "base64" => {
            // Lenient, as mail clients are: skip anything that isn't base64.
            let mut clean: Vec<u8> =
                body.iter().copied().filter(|c| c.is_ascii_alphanumeric() || *c == b'+' || *c == b'/').collect();
            // A single leftover character can't encode a byte.
            if clean.len() % 4 == 1 {
                clean.pop();
            }
            let rem = clean.len() % 4;
            if rem != 0 {
                clean.resize(clean.len() + 4 - rem, b'=');
            }
            LENIENT_BASE64.decode(&clean).unwrap_or_default()
        }
        "quoted-printable" => from_quoted_printable(body),
        _ => body.to_vec(),
    }
}

/// The parts of a multipart body, between `--boundary` lines, without the
/// line break before each delimiter (RFC 2046 section 5.1.1).
fn split_multipart<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let delim = format!("--{boundary}");
    let mut parts = Vec::new();
    let mut start: Option<usize> = None;
    let mut pos = 0;
    for line in body.split_inclusive(|&c| c == b'\n') {
        let trimmed = line.trim_ascii_end();
        if let Some(rest) = trimmed.strip_prefix(delim.as_bytes()) {
            let closing = rest.starts_with(b"--");
            if rest.is_empty() || closing || rest.iter().all(u8::is_ascii_whitespace) {
                if let Some(s) = start {
                    // Drop the CRLF or LF that belongs to the delimiter.
                    let mut end = pos;
                    if end > s && body[end - 1] == b'\n' {
                        end -= 1;
                        if end > s && body[end - 1] == b'\r' {
                            end -= 1;
                        }
                    }
                    parts.push(&body[s..end]);
                }
                if closing {
                    return parts;
                }
                start = Some(pos + line.len());
            }
        }
        pos += line.len();
    }
    // No closing delimiter: the last part runs to the end.
    if let Some(s) = start {
        parts.push(&body[s..]);
    }
    parts
}

fn parse_entity(b: &[u8], depth: usize, leaves: &mut Option<Vec<Value>>) -> Result<Value> {
    if depth > MAX_DEPTH {
        return Err(Error::op(format!("MIME parts are nested more than {MAX_DEPTH} deep")));
    }
    let (head, body) = split_entity(b);
    let raw = parse_headers(head);
    let mut headers: BTreeMap<String, Value> = BTreeMap::new();
    for (name, value) in &raw {
        let v = Value::Text(decode_words(value));
        match headers.get_mut(name) {
            Some(Value::List(l)) => l.push(v),
            Some(prev) => *prev = Value::List(vec![std::mem::replace(prev, Value::Null), v]),
            None => {
                headers.insert(name.clone(), v);
            }
        }
    }
    let first = |name: &str| raw.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    let (mut ctype, params) = first("content-type").map(parse_params).unwrap_or_default();
    if !ctype.contains('/') {
        ctype = "text/plain".into();
    }
    let mut m = BTreeMap::new();
    if let Some((disp, dparams)) = first("content-disposition").map(parse_params) {
        if let Some(f) = dparams.get("filename") {
            m.insert("filename".to_string(), Value::Text(decode_words(f)));
        }
        if !disp.is_empty() {
            m.insert("disposition".to_string(), Value::Text(disp));
        }
    }
    if !m.contains_key("filename")
        && let Some(n) = params.get("name")
    {
        m.insert("filename".to_string(), Value::Text(decode_words(n)));
    }
    m.insert("headers".to_string(), Value::Map(headers));
    m.insert("content_type".to_string(), Value::Text(ctype.clone()));
    let boundary = params.get("boundary").filter(|b| !b.is_empty()).cloned();
    m.insert(
        "params".to_string(),
        Value::Map(params.iter().map(|(k, v)| (k.clone(), Value::Text(v.clone()))).collect()),
    );
    match boundary.filter(|_| ctype.starts_with("multipart/")) {
        Some(boundary) => {
            let mut parts = Vec::new();
            for part in split_multipart(body, &boundary) {
                parts.push(parse_entity(part, depth + 1, leaves)?);
            }
            m.insert("parts".to_string(), Value::List(parts));
        }
        None => {
            let cte = first("content-transfer-encoding").unwrap_or("").trim().to_ascii_lowercase();
            let data = decode_body(body, &cte);
            let value = if ctype.starts_with("text/") {
                Value::Text(decode_charset(&data, params.get("charset").map_or("us-ascii", String::as_str)))
            } else {
                Value::Bytes(data)
            };
            m.insert("body".to_string(), value);
            if let Some(l) = leaves {
                l.push(Value::Map(m));
                return Ok(Value::Null);
            }
        }
    }
    Ok(Value::Map(m))
}

fn mime_parse(v: Value, a: &Args) -> Result<Value> {
    let b = v.into_bytes();
    let mut leaves = a.bool("flat").then(Vec::new);
    let tree = parse_entity(&b, 0, &mut leaves)?;
    Ok(leaves.map_or(tree, Value::List))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use super::*;

    fn text(s: &str) -> Value {
        Value::Text(s.into())
    }

    // Expected results from Python 3's email.header.decode_header and
    // make_header, and RFC 2047 section 8.
    #[test]
    fn decodes_words() {
        for (input, want) in [
            ("=?UTF-8?B?w6l0w6k=?=", "été"),
            ("=?iso-8859-1?Q?=E9t=E9?=", "été"),
            ("=?ISO-8859-1?Q?a?=", "a"),
            ("=?ISO-8859-1?Q?a?= b", "a b"),
            ("=?ISO-8859-1?Q?a?= =?ISO-8859-1?Q?b?=", "ab"),
            ("=?ISO-8859-1?Q?a?=  \n  =?ISO-8859-1?Q?b?=", "ab"),
            ("=?ISO-8859-1?Q?a_b?=", "a b"),
            ("=?ISO-8859-1?Q?a?= =?ISO-8859-2?Q?_b?=", "a b"),
            ("Re: =?utf-8?q?caf=C3=A9?= time", "Re: café time"),
            // A character split across two words.
            ("=?UTF-8?B?4oKs?= =?UTF-8?B?4oI=?= =?UTF-8?B?rA==?=", "€€"),
            // Non-zero bits after the last byte are allowed, as Python does.
            ("=?UTF-8?B?4o?=", "\u{fffd}"),
            ("=?windows-1252?Q?=80?=", "€"),
            ("=?UTF-8*en?Q?hi?=", "hi"),
            ("=?bogus=?=", "=?bogus=?="),
            ("=?UTF-8?X?abc?=", "=?UTF-8?X?abc?="),
            ("plain", "plain"),
        ] {
            assert_eq!(op("mime_decode", input, &[]), text(want), "{input:?}");
        }
    }

    #[test]
    fn encodes_words() {
        assert_eq!(op("mime_encode", "été", &[]), text("=?UTF-8?B?w6l0w6k=?="));
        let q = [("encoding", text("Q"))];
        assert_eq!(op("mime_encode", "été ok?", &q), text("=?UTF-8?Q?=C3=A9t=C3=A9_ok=3F?="));
        let long = "Ünïcödé ".repeat(12);
        for enc in ["B", "Q"] {
            let e = op("mime_encode", long.as_str(), &[("encoding", text(enc))]).into_text().unwrap();
            assert!(e.split(' ').all(|w| w.len() <= 75 && w.starts_with("=?UTF-8?")), "{e}");
            assert!(e.contains(' '));
            assert_eq!(op("mime_decode", e.as_str(), &[]), text(&long), "{enc}");
        }
        assert_eq!(op("mime_encode", "", &[]), text("=?UTF-8?B??="));
    }

    const MESSAGE: &str = "From: =?UTF-8?Q?Ren=C3=A9?= <rene@example.com>\r\n\
        To: a@example.com\r\n\
        Subject: =?UTF-8?B?SGVsbG8g8J+Riw==?=\r\n\
        Received: from a\r\n\
        \tby b\r\n\
        Received: from c\r\n\
        MIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=\"XX\"\r\n\
        \r\n\
        preamble\r\n\
        --XX\r\n\
        Content-Type: multipart/alternative; boundary=YY\r\n\
        \r\n\
        --YY\r\n\
        Content-Type: text/plain; charset=iso-8859-1\r\n\
        Content-Transfer-Encoding: quoted-printable\r\n\
        \r\n\
        caf=E9 =\r\n\
        ok\r\n\
        --YY\r\n\
        Content-Type: text/html; charset=utf-8\r\n\
        \r\n\
        <p>hi</p>\r\n\
        --YY--\r\n\
        --XX\r\n\
        Content-Type: application/octet-stream; name=\"x.bin\"\r\n\
        Content-Disposition: attachment;\r\n\
        \tfilename*=UTF-8''r%C3%A9sum%C3%A9.bin\r\n\
        Content-Transfer-Encoding: base64\r\n\
        \r\n\
        AAEC\r\n\
        /w==\r\n\
        --XX--\r\n\
        epilogue\r\n";

    #[test]
    fn parses_a_message() {
        let m = op("mime_parse", MESSAGE, &[]).into_map().unwrap();
        let h = m["headers"].clone().into_map().unwrap();
        assert_eq!(h["from"], text("René <rene@example.com>"));
        assert_eq!(h["subject"], text("Hello 👋"));
        assert_eq!(h["received"], Value::List(vec![text("from a by b"), text("from c")]));
        assert_eq!(m["content_type"], text("multipart/mixed"));
        let parts = m["parts"].clone().into_list().unwrap();
        assert_eq!(parts.len(), 2);
        let alt = parts[0].clone().into_map().unwrap()["parts"].clone().into_list().unwrap();
        let plain = alt[0].clone().into_map().unwrap();
        assert_eq!(plain["body"], text("café ok"));
        assert_eq!(plain["params"].clone().into_map().unwrap()["charset"], text("iso-8859-1"));
        assert_eq!(alt[1].clone().into_map().unwrap()["body"], text("<p>hi</p>"));
        let att = parts[1].clone().into_map().unwrap();
        assert_eq!(att["filename"], text("résumé.bin"));
        assert_eq!(att["disposition"], text("attachment"));
        assert_eq!(att["body"], Value::Bytes(vec![0, 1, 2, 0xff]));

        let flat = op("mime_parse", MESSAGE, &[("flat", Value::Bool(true))]).into_list().unwrap();
        let types: Vec<Value> = flat.iter().map(|p| p.clone().into_map().unwrap()["content_type"].clone()).collect();
        assert_eq!(types, [text("text/plain"), text("text/html"), text("application/octet-stream")]);
    }

    #[test]
    fn odd_messages() {
        // LF line endings, no Content-Type, no closing boundary.
        let m = op("mime_parse", "Subject: x\n\nbody\n", &[]).into_map().unwrap();
        assert_eq!((m["content_type"].clone(), m["body"].clone()), (text("text/plain"), text("body\n")));
        let m = op("mime_parse", "Content-Type: multipart/mixed; boundary=b\n\n--b\n\none\n--b\n\ntwo\n", &[]);
        let parts = m.into_map().unwrap()["parts"].clone().into_list().unwrap();
        let bodies: Vec<Value> = parts.iter().map(|p| p.clone().into_map().unwrap()["body"].clone()).collect();
        assert_eq!(bodies, [text("one"), text("two\n")]);
        // RFC 2231 continuations, and a quoted name with an encoded word.
        let (t, p) = parse_params("attachment; filename*0*=utf-8''a%20; filename*1=\"b.txt\"");
        assert_eq!((t.as_str(), p["filename"].as_str()), ("attachment", "a b.txt"));
        let (_, p) = parse_params("text/plain; name=\"=?UTF-8?B?w6k=?=.txt\"; x=\"a;b\"");
        assert_eq!((decode_words(&p["name"]).as_str(), p["x"].as_str()), ("é.txt", "a;b"));
        // Nesting is bounded.
        let mut deep = String::new();
        for i in 0..40 {
            deep.push_str(&format!("Content-Type: multipart/mixed; boundary=b{i}\n\n--b{i}\n"));
        }
        assert!(try_op("mime_parse", deep.as_str(), &[]).is_err());
    }
}
