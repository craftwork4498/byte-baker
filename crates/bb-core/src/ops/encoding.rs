use data_encoding::{BASE32, BASE32_NOPAD, BASE64, BASE64_NOPAD, BASE64URL, BASE64URL_NOPAD, HEXLOWER, HEXUPPER};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode, utf8_percent_encode};

use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "detect_encoding",
        category: Category::Encoding,
        description: "Guess how the value is encoded, like CyberChef's Magic: tries each decoder whose rules the value fits \
                      and scores how plausible the result looks. Returns the likely decoding steps as {step, op, score, reason}, \
                      best first (an empty list when nothing fits).",
        args: &[],
        input: Kind::Any,
        output: Kind::List,
        run: Runner::Sync(|v, _| Ok(Value::List(crate::detect(&v).iter().map(crate::Guess::to_value).collect()))),
    },
    OpDef {
        name: "magic",
        category: Category::Encoding,
        description: "Find chains of decoding steps, like CyberChef's Magic: follows the likeliest guesses of \
                      detect_encoding, then the guesses for each result, up to `depth` steps, and ranks each chain \
                      by how readable its final result is. Returns {recipe, score, steps, output}, best first \
                      (an empty list when nothing fits). Big inputs are judged on their first 64 KiB, so `output` \
                      is then of that part: run the recipe to decode all of it.",
        args: &[
            ArgSpec::int("depth", 3, "Longest chain to try (1-6)"),
            ArgSpec::int("results", 5, "Most chains to return"),
        ],
        input: Kind::Any,
        output: Kind::List,
        run: Runner::Sync(|v, a| {
            let depth = a.int("depth").clamp(1, 6) as usize;
            let results = a.int("results").max(1) as usize;
            Ok(Value::List(crate::magic(&v, depth).iter().take(results).map(crate::Chain::to_value).collect()))
        }),
    },
    OpDef {
        name: "to_hex",
        category: Category::Encoding,
        description: "Encode bytes as hexadecimal.",
        args: &[
            ArgSpec::text("delimiter", "", "Separator between bytes, e.g. \" \" or \":\""),
            ArgSpec::choice("case", &["lower", "upper"], "lower", "Letter case"),
        ],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(to_hex),
    },
    OpDef {
        name: "from_hex",
        category: Category::Encoding,
        description: "Decode hexadecimal to bytes. Whitespace, ':', ',', '-' and '0x'/'\\x' prefixes are ignored.",
        args: &[],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(from_hex),
    },
    OpDef {
        name: "to_base64",
        category: Category::Encoding,
        description: "Encode bytes as Base64.",
        args: &[
            ArgSpec::choice("alphabet", &["standard", "url"], "standard", "Standard (+/) or URL-safe (-_)"),
            ArgSpec::bool("padding", true, "Emit '=' padding"),
        ],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(to_base64),
    },
    OpDef {
        name: "from_base64",
        category: Category::Encoding,
        description: "Decode Base64 to bytes. Whitespace is ignored and padding is optional.",
        args: &[ArgSpec::choice(
            "alphabet",
            &["auto", "standard", "url"],
            "auto",
            "Alphabet; auto accepts both + / and - _",
        )],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(from_base64),
    },
    OpDef {
        name: "to_base32",
        category: Category::Encoding,
        description: "Encode bytes as Base32 (RFC 4648).",
        args: &[ArgSpec::bool("padding", true, "Emit '=' padding")],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(to_base32),
    },
    OpDef {
        name: "from_base32",
        category: Category::Encoding,
        description: "Decode Base32 (RFC 4648). Case-insensitive, padding optional.",
        args: &[],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(from_base32),
    },
    OpDef {
        name: "url_encode",
        category: Category::Encoding,
        description: "Percent-encode text for use in URLs.",
        args: &[ArgSpec::bool("all", false, "Encode every non-alphanumeric character (otherwise -._~ are kept)")],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(url_encode),
    },
    OpDef {
        name: "url_decode",
        category: Category::Encoding,
        description: "Decode percent-encoding. '+' is decoded as space.",
        args: &[],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(url_decode),
    },
    OpDef {
        name: "to_binary",
        category: Category::Encoding,
        description: "Encode bytes as 8-bit binary strings.",
        args: &[ArgSpec::text("delimiter", " ", "Separator between bytes")],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(to_binary),
    },
    OpDef {
        name: "from_binary",
        category: Category::Encoding,
        description: "Decode a string of 0s and 1s to bytes (non-binary characters are ignored).",
        args: &[],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(from_binary),
    },
    OpDef {
        name: "html_escape",
        category: Category::Encoding,
        description: "Escape & < > \" ' as HTML entities.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(html_escape),
    },
    OpDef {
        name: "html_unescape",
        category: Category::Encoding,
        description: "Decode named (basic), decimal and hex HTML entities.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(html_unescape),
    },
    OpDef {
        name: "decode_text",
        category: Category::Encoding,
        description: "Decode bytes to text using a character encoding.",
        args: &[
            ArgSpec::choice("encoding", &["utf8", "latin1", "utf16le", "utf16be"], "utf8", "Source encoding"),
            ArgSpec::bool("lossy", false, "Replace invalid sequences with U+FFFD instead of failing"),
        ],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(decode_text),
    },
    OpDef {
        name: "encode_text",
        category: Category::Encoding,
        description: "Encode text to bytes using a character encoding.",
        args: &[ArgSpec::choice("encoding", &["utf8", "latin1", "utf16le", "utf16be"], "utf8", "Target encoding")],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(encode_text),
    },
];

fn to_hex(v: Value, a: &Args) -> Result<Value> {
    let b = v.into_bytes();
    let enc = if a.str("case") == "upper" { &HEXUPPER } else { &HEXLOWER };
    let delim = a.str("delimiter");
    if delim.is_empty() {
        return Ok(enc.encode(&b).into());
    }
    let parts: Vec<String> = b.chunks(1).map(|c| enc.encode(c)).collect();
    Ok(parts.join(delim).into())
}

fn from_hex(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let s = s.replace("0x", "").replace("0X", "").replace("\\x", "");
    let digits: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && !matches!(c, b':' | b',' | b'-')).collect();
    if !digits.len().is_multiple_of(2) {
        return Err(Error::op(format!("odd number of hex digits ({})", digits.len())));
    }
    let mut out = Vec::with_capacity(digits.len() / 2);
    for (i, pair) in digits.chunks(2).enumerate() {
        let hi = hex_val(pair[0]);
        let lo = hex_val(pair[1]);
        match (hi, lo) {
            (Some(h), Some(l)) => out.push(h << 4 | l),
            _ => {
                return Err(Error::op(format!(
                    "invalid hex digit pair {:?} at byte {i}",
                    String::from_utf8_lossy(pair)
                )));
            }
        }
    }
    Ok(Value::Bytes(out))
}

fn hex_val(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

fn to_base64(v: Value, a: &Args) -> Result<Value> {
    let enc = match (a.str("alphabet"), a.bool("padding")) {
        ("url", true) => &BASE64URL,
        ("url", false) => &BASE64URL_NOPAD,
        (_, true) => &BASE64,
        (_, false) => &BASE64_NOPAD,
    };
    Ok(enc.encode(&v.into_bytes()).into())
}

fn from_base64(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let mut clean: String = s.chars().filter(|c| !c.is_whitespace() && *c != '=').collect();
    let url = match a.str("alphabet") {
        "url" => true,
        "standard" => false,
        _ => {
            if clean.contains(['-', '_']) {
                clean = clean.replace('-', "+").replace('_', "/");
            }
            false
        }
    };
    let enc = if url { &BASE64URL_NOPAD } else { &BASE64_NOPAD };
    enc.decode(clean.as_bytes()).map(Value::Bytes).map_err(|e| Error::op(format!("invalid base64: {e}")))
}

fn to_base32(v: Value, a: &Args) -> Result<Value> {
    let enc = if a.bool("padding") { &BASE32 } else { &BASE32_NOPAD };
    Ok(enc.encode(&v.into_bytes()).into())
}

fn from_base32(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let clean: String = s.chars().filter(|c| !c.is_whitespace() && *c != '=').map(|c| c.to_ascii_uppercase()).collect();
    BASE32_NOPAD.decode(clean.as_bytes()).map(Value::Bytes).map_err(|e| Error::op(format!("invalid base32: {e}")))
}

const URL_SAFE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

fn url_encode(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let set = if a.bool("all") { NON_ALPHANUMERIC } else { URL_SAFE };
    Ok(utf8_percent_encode(&s, set).to_string().into())
}

fn url_decode(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?.replace('+', " ");
    Ok(Value::Bytes(percent_decode(s.as_bytes()).collect()))
}

fn to_binary(v: Value, a: &Args) -> Result<Value> {
    let parts: Vec<String> = v.into_bytes().iter().map(|b| format!("{b:08b}")).collect();
    Ok(parts.join(a.str("delimiter")).into())
}

fn from_binary(v: Value, _: &Args) -> Result<Value> {
    let bits: Vec<u8> = v.into_text()?.bytes().filter(|c| matches!(c, b'0' | b'1')).collect();
    if !bits.len().is_multiple_of(8) {
        return Err(Error::op(format!("bit count {} is not a multiple of 8", bits.len())));
    }
    Ok(Value::Bytes(bits.chunks(8).map(|c| c.iter().fold(0u8, |acc, b| acc << 1 | (b - b'0'))).collect()))
}

fn html_escape(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    Ok(out.into())
}

fn html_unescape(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let end = rest[..rest.len().min(12)].find(';');
        let decoded = end.and_then(|end| {
            let ent = &rest[1..end];
            let ch = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            };
            ch.map(|c| (c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    Ok(out.into())
}

fn decode_text(v: Value, a: &Args) -> Result<Value> {
    let b = v.into_bytes();
    let lossy = a.bool("lossy");
    let s = match a.str("encoding") {
        "latin1" => b.iter().map(|&c| c as char).collect(),
        enc @ ("utf16le" | "utf16be") => {
            if !b.len().is_multiple_of(2) && !lossy {
                return Err(Error::op("odd byte length for UTF-16"));
            }
            let units = b.as_chunks::<2>().0.iter().map(|c| {
                if enc == "utf16le" { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }
            });
            if lossy {
                char::decode_utf16(units).map(|r| r.unwrap_or('\u{fffd}')).collect()
            } else {
                char::decode_utf16(units)
                    .collect::<std::result::Result<String, _>>()
                    .map_err(|e| Error::op(format!("invalid UTF-16: {e}")))?
            }
        }
        _ => {
            if lossy {
                String::from_utf8_lossy(&b).into_owned()
            } else {
                return Value::Bytes(b).coerce(Kind::Text);
            }
        }
    };
    Ok(Value::Text(s))
}

fn encode_text(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    Ok(Value::Bytes(match a.str("encoding") {
        "latin1" => s
            .chars()
            .map(|c| u8::try_from(c as u32).map_err(|_| Error::op(format!("{c:?} is not representable in latin1"))))
            .collect::<Result<_>>()?,
        "utf16le" => s.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        "utf16be" => s.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        _ => s.into_bytes(),
    }))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::op;
    use crate::Value;

    #[test]
    fn hex() {
        assert_eq!(op("to_hex", "hi", &[]), Value::from("6869"));
        assert_eq!(op("to_hex", "hi", &[("delimiter", ":".into()), ("case", "upper".into())]), Value::from("68:69"));
        assert_eq!(op("from_hex", "0x68 0x69", &[]), Value::Bytes(b"hi".to_vec()));
        assert_eq!(op("from_hex", "de:ad:BE:EF", &[]), Value::Bytes(vec![0xde, 0xad, 0xbe, 0xef]));
    }

    #[test]
    fn base64_rfc4648() {
        for (plain, enc) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(op("to_base64", plain, &[]), Value::from(enc));
            assert_eq!(op("from_base64", enc, &[]), Value::Bytes(plain.as_bytes().to_vec()));
        }
        assert_eq!(op("from_base64", "Zg", &[]), Value::Bytes(b"f".to_vec()));
        assert_eq!(op("from_base64", "-_8", &[]), Value::Bytes(vec![0xfb, 0xff]));
    }

    #[test]
    fn base32_rfc4648() {
        assert_eq!(op("to_base32", "foobar", &[]), Value::from("MZXW6YTBOI======"));
        assert_eq!(op("from_base32", "mzxw6ytboi", &[]), Value::Bytes(b"foobar".to_vec()));
    }

    #[test]
    fn misc() {
        assert_eq!(op("url_encode", "a b&c", &[]), Value::from("a%20b%26c"));
        assert_eq!(op("url_decode", "a+b%26c", &[]), Value::Bytes(b"a b&c".to_vec()));
        assert_eq!(op("to_binary", "A", &[]), Value::from("01000001"));
        assert_eq!(op("from_binary", "01000001 01000010", &[]), Value::Bytes(b"AB".to_vec()));
        assert_eq!(op("html_unescape", "&lt;a&gt; &#65;&#x42; &bogus", &[]), Value::from("<a> AB &bogus"));
        assert_eq!(op("html_escape", "<a href='x'>", &[]), Value::from("&lt;a href=&#39;x&#39;&gt;"));
    }
}
