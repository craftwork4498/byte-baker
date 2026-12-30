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
        let mut output = String::new();
        for chunk in b.chunks(usize::MAX / 512) {
            enc.encode_append(chunk, &mut output);
        }
        return Ok(output.into());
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
    let b = v.into_bytes();
    let mut output = String::new();
    let align = enc.encode_align();
    for chunk in b.chunks(usize::MAX / 512 / align * align) {
        enc.encode_append(chunk, &mut output);
    }
    Ok(output.into())
}

fn from_base64(v: Value, a: &Args) -> Result<Value> {
    let table = match a.str("alphabet") {
        "url" => &B64_URL,
        "standard" => &B64_STANDARD,
        _ => &B64_AUTO,
    };
    let decoded = match &v {
        Value::Text(s) => decode_base64(s.as_bytes(), table),
        _ => decode_base64(v.into_text()?.as_bytes(), table),
    };
    decoded.map(Value::Bytes).map_err(|e| Error::op(format!("invalid base64: {e}")))
}

/// In the decoding tables: a byte to skip (whitespace and `=` padding).
const B64_SKIP: u8 = 64;
/// In the decoding tables: a byte that isn't base64.
const B64_BAD: u8 = 255;

const fn b64_table(plus: u8, slash: u8, minus: u8, underscore: u8) -> [u8; 256] {
    let mut t = [B64_BAD; 256];
    let mut i = 0;
    while i < 26 {
        t[b'A' as usize + i] = i as u8;
        t[b'a' as usize + i] = 26 + i as u8;
        i += 1;
    }
    let mut d = 0;
    while d < 10 {
        t[b'0' as usize + d] = 52 + d as u8;
        d += 1;
    }
    t[b'+' as usize] = plus;
    t[b'/' as usize] = slash;
    t[b'-' as usize] = minus;
    t[b'_' as usize] = underscore;
    // What `char::is_whitespace` accepts in ASCII, and padding.
    t[b' ' as usize] = B64_SKIP;
    t[b'\t' as usize] = B64_SKIP;
    t[b'\n' as usize] = B64_SKIP;
    t[b'\r' as usize] = B64_SKIP;
    t[0x0b] = B64_SKIP;
    t[0x0c] = B64_SKIP;
    t[b'=' as usize] = B64_SKIP;
    t
}

static B64_STANDARD: [u8; 256] = b64_table(62, 63, B64_BAD, B64_BAD);
static B64_URL: [u8; 256] = b64_table(B64_BAD, B64_BAD, 62, 63);
static B64_AUTO: [u8; 256] = b64_table(62, 63, 62, 63);

/// Decode base64 in one pass: whitespace and `=` anywhere are skipped and
/// padding is optional. A final group of 2 or 3 symbols must have zero
/// trailing bits, as in canonical base64.
fn decode_base64(input: &[u8], table: &[u8; 256]) -> std::result::Result<Vec<u8>, String> {
    let mut out = vec![0u8; input.len() / 4 * 3 + 3];
    let mut o = 0;
    let mut i = 0;
    // Fast path: whole groups of 4 symbols with nothing to skip.
    while i + 4 <= input.len() {
        let (a, b, c, d) = (
            table[input[i] as usize],
            table[input[i + 1] as usize],
            table[input[i + 2] as usize],
            table[input[i + 3] as usize],
        );
        if (a | b | c | d) >= 64 {
            break;
        }
        let n = u32::from(a) << 18 | u32::from(b) << 12 | u32::from(c) << 6 | u32::from(d);
        out[o..o + 3].copy_from_slice(&n.to_be_bytes()[1..]);
        o += 3;
        i += 4;
    }
    // The rest, one symbol at a time.
    let (mut acc, mut count) = (0u32, 0);
    for (pos, &byte) in input.iter().enumerate().skip(i) {
        match table[byte as usize] {
            B64_SKIP => continue,
            B64_BAD => {
                let shown =
                    if byte.is_ascii_graphic() { format!("'{}'", byte as char) } else { format!("byte 0x{byte:02x}") };
                return Err(format!("{shown} at position {pos} isn't base64"));
            }
            v => {
                acc = acc << 6 | u32::from(v);
                count += 1;
                if count == 4 {
                    out[o..o + 3].copy_from_slice(&acc.to_be_bytes()[1..]);
                    o += 3;
                    (acc, count) = (0, 0);
                }
            }
        }
    }
    match count {
        0 => {}
        1 => return Err("a lone final symbol (the length is one more than a multiple of 4)".into()),
        2 if acc & 0xf == 0 => {
            out[o] = (acc >> 4) as u8;
            o += 1;
        }
        3 if acc & 0x3 == 0 => {
            out[o..o + 2].copy_from_slice(&((acc >> 2) as u16).to_be_bytes());
            o += 2;
        }
        _ => return Err("non-zero trailing bits in the last symbol".into()),
    }
    out.truncate(o);
    Ok(out)
}

fn to_base32(v: Value, a: &Args) -> Result<Value> {
    let enc = if a.bool("padding") { &BASE32 } else { &BASE32_NOPAD };
    let b = v.into_bytes();
    let mut output = String::new();
    let align = enc.encode_align();
    for chunk in b.chunks(usize::MAX / 512 / align * align) {
        enc.encode_append(chunk, &mut output);
    }
    Ok(output.into())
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
    use super::{B64_AUTO, B64_STANDARD, B64_URL, decode_base64};
    use crate::{Ctx, Node, Recipe, Value, run};
    use data_encoding::{BASE64, BASE64_NOPAD, BASE64URL_NOPAD};
    use futures::FutureExt;
    // Run these tests on wasm32 as well (`mise run test:wasm`).
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    #[test]
    fn hex() {
        assert_eq!(op("to_hex", "hi", &[]), Value::from("6869"));
        assert_eq!(op("to_hex", "hi", &[("delimiter", ":".into()), ("case", "upper".into())]), Value::from("68:69"));
        assert_eq!(op("from_hex", "0x68 0x69", &[]), Value::Bytes(b"hi".to_vec()));
        assert_eq!(op("from_hex", "de:ad:BE:EF", &[]), Value::Bytes(vec![0xde, 0xad, 0xbe, 0xef]));
    }

    /// More than data_encoding takes in one call on wasm32 (`usize::MAX / 512`,
    /// 8,388,607 bytes), and a multiple of 3 and 5 so nothing is padded.
    const LARGE: usize = 15 * 600_000;

    /// Encodes `LARGE` bytes of "a" and checks for `unit` repeated `count` times.
    /// It polls the recipe itself rather than using `op`: a wasm panic doesn't
    /// unwind, so one inside `block_on` makes every later `block_on` fail too.
    #[track_caller]
    fn check_large(name: &str, unit: &str, count: usize) {
        let recipe = Recipe { steps: vec![Node::op_with(name, std::iter::empty::<(&'static str, Value)>())] };
        let out = run(&recipe, "a".repeat(LARGE).into(), &Ctx::new(false)).now_or_never().expect("op should not wait");
        let got = out.unwrap().unwrap().into_text().unwrap();
        // Not assert_eq!, which would print megabytes.
        assert!(got == unit.repeat(count), "wrong {name} output ({} bytes, want {})", got.len(), unit.len() * count);
    }

    #[test]
    fn hex_large_input() {
        check_large("to_hex", "61", LARGE);
    }

    #[test]
    fn base64_large_input() {
        check_large("to_base64", "YWFh", LARGE / 3);
    }

    #[test]
    fn base32_large_input() {
        check_large("to_base32", "MFQWCYLB", LARGE / 5);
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

    /// The table decoder against data_encoding (the previous implementation)
    /// on random input: valid base64 in either alphabet, with whitespace and
    /// padding scattered in, truncated, or with a stray character.
    #[test]
    fn base64_matches_data_encoding() {
        fn reference(s: &[u8], alphabet: &str) -> Option<Vec<u8>> {
            let mut clean: String =
                String::from_utf8_lossy(s).chars().filter(|c| !c.is_whitespace() && *c != '=').collect();
            let url = match alphabet {
                "url" => true,
                "standard" => false,
                _ => {
                    clean = clean.replace('-', "+").replace('_', "/");
                    false
                }
            };
            let enc = if url { &BASE64URL_NOPAD } else { &BASE64_NOPAD };
            enc.decode(clean.as_bytes()).ok()
        }
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut rnd = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..20_000 {
            let plain: Vec<u8> = (0..rnd(40)).map(|_| rnd(256) as u8).collect();
            let mut enc = if rnd(2) == 0 { BASE64.encode(&plain) } else { BASE64URL_NOPAD.encode(&plain) }.into_bytes();
            match rnd(6) {
                0 => {
                    let at = rnd(enc.len() + 1);
                    enc.insert(at, b" \n\t\r="[rnd(5)]);
                }
                1 if !enc.is_empty() => {
                    enc.truncate(rnd(enc.len()));
                }
                2 => {
                    let at = rnd(enc.len() + 1);
                    enc.insert(at, b"!.*~\x00\xff"[rnd(6)]);
                }
                3 if !enc.is_empty() => {
                    let at = rnd(enc.len());
                    enc[at] = b"+/-_AZaz09"[rnd(10)];
                }
                _ => {}
            }
            for alphabet in ["auto", "standard", "url"] {
                let table = match alphabet {
                    "url" => &B64_URL,
                    "standard" => &B64_STANDARD,
                    _ => &B64_AUTO,
                };
                let ours = decode_base64(&enc, table).ok();
                assert_eq!(ours, reference(&enc, alphabet), "{:?} ({alphabet})", String::from_utf8_lossy(&enc));
            }
        }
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
