//! Encoding detection ("magic", stage 1): guess which decoding step fits a
//! value, like CyberChef's suggestions.
//!
//! Each decoder has a cheap check of whether the value fits its rules
//! (character set, length and padding, markers like `<~`, `xn--` or `%XX`,
//! magic bytes), which gives a prior. Values that fit are decoded with the
//! real operation, and the result is judged on how plausible it looks:
//! printable UTF-8 text, JSON or a known file signature score high, random
//! looking bytes low. The score is prior × plausibility, so a value that
//! merely happens to use the base64 alphabet but decodes to noise drops out.

use crate::ast::{Node, Recipe};
use crate::registry::{Runner, registry};
use crate::value::Value;

/// A suggested decoding step.
#[derive(Debug, Clone, PartialEq)]
pub struct Guess {
    pub op: &'static str,
    /// Arguments that differ from the op's defaults.
    pub args: Vec<(&'static str, Value)>,
    /// 0 to 1: how likely this is the right step.
    pub score: f64,
    /// Why, e.g. "hex digits, even length → text \"hello\"".
    pub reason: String,
    /// The decoded value (of the sample, for big inputs).
    pub output: Value,
}

impl Guess {
    pub fn node(&self) -> Node {
        Node::op_with(self.op, self.args.iter().cloned())
    }

    /// The step in recipe syntax, e.g. `from_punycode(idn=true)`.
    pub fn step(&self) -> String {
        crate::dsl::print(&Recipe { steps: vec![self.node()] }).trim().to_string()
    }

    /// `{step, op, score, reason}`, as the `detect_encoding` op returns it.
    pub fn to_value(&self) -> Value {
        Value::Map(
            [
                ("step", Value::Text(self.step())),
                ("op", Value::Text(self.op.to_string())),
                ("score", Value::Float((self.score * 100.0).round() / 100.0)),
                ("reason", Value::Text(self.reason.clone())),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        )
    }
}

/// Guesses below this score aren't reported.
const MIN_SCORE: f64 = 0.3;
const MAX_GUESSES: usize = 5;
/// Bigger text values are judged on their start.
const SAMPLE_BYTES: usize = 64 * 1024;
/// Longer text isn't tried as base58 or base62.
const MAX_BIGNUM: usize = 1024;
/// Bigger binary values aren't trial-decompressed.
const MAX_BINARY: usize = 16 << 20;

/// The most likely decoding steps for `v`, best first.
pub fn detect(v: &Value) -> Vec<Guess> {
    let mut out = Vec::new();
    match v {
        Value::Text(s) => detect_text(s, &mut out),
        Value::Bytes(b) => {
            detect_binary(b, &mut out);
            // Text in bytes (e.g. a file): `sample` picks where to cut it.
            let text = match std::str::from_utf8(b) {
                Ok(s) => Some(s),
                // Text for at least a sample's length, then something else.
                Err(e) if e.valid_up_to() > SAMPLE_BYTES => std::str::from_utf8(&b[..e.valid_up_to()]).ok(),
                Err(_) => None,
            };
            if let Some(s) = text {
                detect_text(s, &mut out);
            }
        }
        _ => {}
    }
    out.retain(|g| g.score >= MIN_SCORE);
    // Stable: on equal scores, the order below (more specific checks first) wins.
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(MAX_GUESSES);
    out
}

/// Run a sync op on `input`; `None` if it doesn't apply or fails.
fn try_op(op: &str, args: &[(&'static str, Value)], input: &Value) -> Option<Value> {
    let def = registry().get(op)?;
    let given = args.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
    let bound = def.bind(&given).ok()?;
    let Runner::Sync(f) = def.run else { return None };
    f(input.clone().coerce(def.input).ok()?, &bound).ok()
}

/// Decode with `op` and, if that works and changes something, add a guess.
fn consider(
    out: &mut Vec<Guess>,
    input: &Value,
    op: &'static str,
    args: &[(&'static str, Value)],
    prior: f64,
    why: &str,
) {
    consider_binary(out, input, op, args, prior, why, 0.0);
}

/// Like [`consider`], with at least `binary` plausibility for any result:
/// for encodings whose syntax is clear enough to suggest even when they
/// hold binary data (keys, tokens, compressed data).
fn consider_binary(
    out: &mut Vec<Guess>,
    input: &Value,
    op: &'static str,
    args: &[(&'static str, Value)],
    prior: f64,
    why: &str,
    binary: f64,
) {
    let Some(decoded) = try_op(op, args, input) else { return };
    if decoded == *input || is_empty(&decoded) {
        return;
    }
    let (plausible, what) = judge(&decoded);
    let plausible = plausible.max(binary);
    out.push(Guess {
        op,
        args: args.to_vec(),
        score: prior * plausible,
        reason: format!("{why} → {what}"),
        output: decoded,
    });
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Text(s) => s.is_empty(),
        Value::Bytes(b) => b.is_empty(),
        Value::List(l) => l.is_empty(),
        Value::Map(m) => m.is_empty(),
        _ => false,
    }
}

fn detect_binary(b: &[u8], out: &mut Vec<Guess>) {
    if b.len() > MAX_BINARY || b.len() < 2 {
        return;
    }
    let input = Value::Bytes(b.to_vec());
    if b.starts_with(&[0x1f, 0x8b]) {
        consider(out, &input, "gunzip", &[], 0.98, "gzip header (1f 8b)");
    } else if is_zlib(b) {
        consider(out, &input, "zlib_inflate", &[], 0.9, "zlib header");
    }
}

fn detect_text(s: &str, out: &mut Vec<Guess>) {
    let (t, sampled) = sample(s.trim());
    if t.is_empty() {
        return;
    }
    let note = if sampled { " (judged on the first 64 KiB)" } else { "" };
    let input = Value::Text(t.to_string());
    let compact: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    let n = compact.len();
    let only = |f: &dyn Fn(char) -> bool| compact.chars().all(f);
    let why = |s: &str| format!("{s}{note}");

    // JSON: already structured, nothing to decode further by hand.
    if (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')) {
        consider(out, &input, "json_parse", &[], 1.0, &why("JSON object or array"));
    }
    if looks_like_hexdump(t) {
        consider(out, &input, "from_hexdump", &[], 0.95, &why("hexdump layout (offset, hex bytes)"));
    }
    if n >= 8 && n.is_multiple_of(8) && only(&|c| c == '0' || c == '1') {
        consider(out, &input, "from_binary", &[], 0.95, &why("only 0 and 1, in groups of 8"));
    }
    // Hex, allowing the separators and prefixes from_hex skips.
    let hex: String = t
        .replace("0x", "")
        .replace("0X", "")
        .replace("\\x", "")
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, ':' | ',' | '-'))
        .collect();
    if hex.len() >= 2 && hex.len().is_multiple_of(2) && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        // Separated pairs (`48 69` or `48:69`) are clearly bytes; all digits
        // without separators could as well be a number.
        let pairs: Vec<&str> =
            t.split(|c: char| c.is_whitespace() || matches!(c, ':' | ',' | '-')).filter(|w| !w.is_empty()).collect();
        let byte_pairs = pairs.len() >= 2 && pairs.iter().all(|w| w.len() == 2);
        let prior = if byte_pairs || !hex.chars().all(|c| c.is_ascii_digit()) { 0.9 } else { 0.5 };
        consider(out, &input, "from_hex", &[], prior, &why("hex digits, even length"));
    }
    let numbers: Vec<&str> = t.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if numbers.len() >= 2 && numbers.iter().all(|w| w.parse::<u8>().is_ok()) {
        consider(out, &input, "from_decimal", &[], 0.8, &why("numbers 0-255"));
        let octal = numbers.iter().all(|w| w.len() <= 3 && u8::from_str_radix(w, 8).is_ok());
        if octal && numbers.iter().any(|w| w.len() == 3) {
            consider(out, &input, "from_octal", &[], 0.7, &why("octal numbers 0-377"));
        }
    }
    if t.contains(['.', '-']) && t.chars().all(|c| matches!(c, '.' | '-' | '/' | ' ' | '\n')) {
        consider(out, &input, "from_morse", &[], 0.95, &why("only dots, dashes and separators"));
    }
    if t.starts_with("<~") && t.ends_with("~>") {
        consider(out, &input, "from_base85", &[], 0.95, &why("<~ ~> delimiters (Ascii85)"));
    }
    if t.contains("xn--") {
        consider(out, &input, "from_punycode", &[("idn", Value::Bool(true))], 0.9, &why("xn-- labels"));
    }
    let percent = count_escapes(t, "%", 2, |c| c.is_ascii_hexdigit());
    if percent > 0 {
        let prior = if percent >= 2 { 0.9 } else { 0.7 };
        consider(out, &input, "url_decode", &[], prior, &why("%XX escapes"));
    }
    if has_html_entity(t) {
        consider(out, &input, "html_unescape", &[], 0.9, &why("HTML entities"));
    }
    if count_escapes(t, "\\u", 4, |c| c.is_ascii_hexdigit()) > 0 {
        consider(out, &input, "unescape_unicode", &[], 0.9, &why("\\uXXXX escapes"));
    } else if ["\\n", "\\t", "\\x", "\\r", "\\\""].iter().any(|e| t.contains(e)) {
        consider(out, &input, "unescape_string", &[], 0.7, &why("backslash escapes"));
    }
    // One `=XX` is as likely a setting (`timeout=30`) as quoted-printable.
    let qp = count_escapes(t, "=", 2, |c| c.is_ascii_digit() || (c.is_ascii_uppercase() && c.is_ascii_hexdigit()));
    let soft_breaks = t.contains("=\n") || t.contains("=\r\n");
    if qp >= 2 || soft_breaks {
        consider(out, &input, "from_quoted_printable", &[], 0.8, &why("=XX escapes (quoted-printable)"));
    } else if qp == 1 {
        consider(out, &input, "from_quoted_printable", &[], 0.3, &why("an =XX escape"));
    }

    // The base-N alphabets overlap, so their priors are lower and the
    // plausibility of the decoded result does most of the work.
    let padded = compact.trim_end_matches('=');
    let pad = n - padded.len();
    if n >= 8
        && pad <= 6
        && padded.chars().all(|c| c.is_ascii_uppercase() || ('2'..='7').contains(&c))
        && (pad == 0 || n.is_multiple_of(8))
    {
        consider(out, &input, "from_base32", &[], 0.85, &why("base32 alphabet"));
    }
    let b64_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '-' | '_');
    if n >= 4 && pad <= 2 && padded.chars().all(b64_char) && padded.len() % 4 != 1 && (pad == 0 || n.is_multiple_of(4))
    {
        let mut prior: f64 = if pad > 0 { 0.9 } else { 0.8 };
        if padded.chars().all(|c| c.is_ascii_hexdigit()) {
            prior = 0.4; // hex is the likelier reading
        } else if n < 16 && padded.chars().all(|c| c.is_ascii_alphabetic()) {
            prior = 0.4; // probably just a word
        }
        // Long, mixed-case base64 is suggested even when it holds binary data.
        let has = |f: fn(&char) -> bool| padded.chars().any(|c| f(&c));
        let strong = prior > 0.5
            && n >= 16
            && has(char::is_ascii_lowercase)
            && has(char::is_ascii_uppercase)
            && (has(char::is_ascii_digit) || has(|c| matches!(c, '+' | '/' | '-' | '_')));
        let binary = if strong { 0.5 } else { 0.0 };
        consider_binary(out, &input, "from_base64", &[], prior, &why("base64 alphabet and length"), binary);
    }
    // These decoders take time quadratic in the length; they're for short
    // things like keys, addresses and IDs anyway.
    if pad == 0 && (6..=MAX_BIGNUM).contains(&n) {
        let b58 = |c: char| c.is_ascii_alphanumeric() && !matches!(c, '0' | 'O' | 'I' | 'l');
        if compact.chars().all(b58) {
            consider(out, &input, "from_base58", &[], 0.55, &why("base58 alphabet"));
        } else if compact.chars().all(|c| c.is_ascii_alphanumeric()) {
            consider(out, &input, "from_base62", &[], 0.35, &why("base62 alphabet"));
        }
    }
    if !t.starts_with("<~")
        && n >= 5
        && compact.chars().all(|c| ('!'..='u').contains(&c))
        && compact.chars().any(|c| !b64_char(c) && c != '=')
    {
        consider(out, &input, "from_base85", &[], 0.45, &why("base85 alphabet"));
    }
    let b45 = |c: char| c.is_ascii_digit() || c.is_ascii_uppercase() || " $%*+-./:".contains(c);
    if t.len() >= 3 && t.len() % 3 != 1 && t.chars().all(b45) && t.chars().any(|c| c.is_ascii_uppercase()) {
        consider(out, &input, "from_base45", &[], 0.45, &why("base45 alphabet"));
    }
}

/// The start of a long text, cut where a decoder can still read it: at a
/// line end if there is one, else at a multiple of 8 bytes.
fn sample(s: &str) -> (&str, bool) {
    if s.len() <= SAMPLE_BYTES {
        return (s, false);
    }
    let mut cut = SAMPLE_BYTES;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    let head = &s[..cut];
    let cut = match head.rfind('\n') {
        Some(i) if i > 0 => i,
        _ => cut - cut % 8,
    };
    let mut end = cut;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].trim_end(), true)
}

/// Occurrences of `marker` followed by `len` characters matching `ok`.
fn count_escapes(s: &str, marker: &str, len: usize, ok: impl Fn(char) -> bool) -> usize {
    s.match_indices(marker)
        .filter(|(i, _)| {
            let mut rest = s[i + marker.len()..].chars();
            (0..len).all(|_| rest.next().is_some_and(&ok))
        })
        .count()
}

/// `&name;`, `&#123;` or `&#x7b;`.
fn has_html_entity(s: &str) -> bool {
    s.match_indices('&').any(|(i, _)| {
        let rest = &s[i + 1..];
        let Some(end) = rest.find(';') else { return false };
        let body = &rest[..end];
        (1..=10).contains(&body.len())
            && (body.chars().all(|c| c.is_ascii_alphanumeric())
                || body.strip_prefix('#').is_some_and(|d| {
                    d.strip_prefix(['x', 'X']).map_or(!d.is_empty() && d.chars().all(|c| c.is_ascii_digit()), |h| {
                        !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit())
                    })
                }))
    })
}

fn looks_like_hexdump(t: &str) -> bool {
    let Some(first) = t.lines().next() else { return false };
    let mut words = first.split_whitespace();
    let Some(offset) = words.next() else { return false };
    let offset = offset.trim_end_matches(':');
    let bytes = words.take_while(|w| w.len() <= 4 && w.chars().all(|c| c.is_ascii_hexdigit())).count();
    offset.len() >= 6 && offset.chars().all(|c| c.is_ascii_hexdigit()) && bytes >= 2
}

/// How plausible a decoded value is (0 to 1), and a short description.
fn judge(v: &Value) -> (f64, String) {
    match v {
        Value::Text(s) => text_quality(s),
        Value::Bytes(b) => {
            if let Some(kind) = file_signature(b) {
                return (0.95, kind.to_string());
            }
            match std::str::from_utf8(b) {
                Ok(s) => text_quality(s),
                // Near the most entropy possible for this length.
                Err(_) if b.len() >= 16 && entropy(b) > 0.9 * (b.len().min(256) as f64).log2() => {
                    (0.35, format!("{} of high-entropy data (compressed or encrypted?)", v.type_label()))
                }
                Err(_) => (0.15, format!("{} of binary data", v.type_label())),
            }
        }
        Value::List(_) | Value::Map(_) => (0.95, v.type_label()),
        other => (0.5, other.type_label()),
    }
}

fn text_quality(s: &str) -> (f64, String) {
    let total = s.chars().count();
    if total == 0 {
        return (0.0, "empty text".into());
    }
    let printable = s.chars().filter(|&c| !c.is_control() || matches!(c, '\n' | '\r' | '\t')).count();
    let ratio = printable as f64 / total as f64;
    let score = if ratio >= 0.98 {
        0.9
    } else if ratio >= 0.9 {
        0.6
    } else {
        0.1
    };
    let mut preview: String = s.chars().take(24).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if total > 24 {
        preview.push('…');
    }
    (score, format!("text {preview:?}"))
}

/// Well-known file types, by their first bytes.
fn file_signature(b: &[u8]) -> Option<&'static str> {
    if is_zlib(b) {
        return Some("zlib data");
    }
    const SIGS: &[(&[u8], &str)] = &[
        (&[0x1f, 0x8b], "gzip data"),
        (b"\x89PNG\r\n\x1a\n", "a PNG image"),
        (&[0xff, 0xd8, 0xff], "a JPEG image"),
        (b"GIF8", "a GIF image"),
        (b"%PDF-", "a PDF document"),
        (b"PK\x03\x04", "a ZIP archive"),
        (b"\x7fELF", "an ELF executable"),
        (b"BZh", "bzip2 data"),
        (&[0xfd, b'7', b'z', b'X', b'Z', 0x00], "xz data"),
        (&[0x28, 0xb5, 0x2f, 0xfd], "zstd data"),
        (b"7z\xbc\xaf\x27\x1c", "a 7z archive"),
    ];
    SIGS.iter().find(|(sig, _)| b.starts_with(sig)).map(|(_, name)| *name)
}

/// A zlib header: deflate with a 32 KiB window (0x78) and a valid check.
fn is_zlib(b: &[u8]) -> bool {
    b.len() >= 2 && b[0] == 0x78 && (u16::from(b[0]) << 8 | u16::from(b[1])).is_multiple_of(31)
}

fn entropy(b: &[u8]) -> f64 {
    let mut counts = [0usize; 256];
    for &x in b {
        counts[x as usize] += 1;
    }
    let n = b.len() as f64;
    counts.iter().filter(|&&c| c > 0).map(|&c| c as f64 / n).map(|p| -p * p.log2()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn top(input: impl Into<Value>) -> Option<&'static str> {
        detect(&input.into()).first().map(|g| g.op)
    }

    fn ops(input: impl Into<Value>) -> Vec<&'static str> {
        detect(&input.into()).iter().map(|g| g.op).collect()
    }

    #[test]
    fn finds_common_encodings() {
        assert_eq!(top("aGVsbG8gd29ybGQ="), Some("from_base64"));
        assert_eq!(top("aGVsbG8gd29ybGQ"), Some("from_base64"));
        assert_eq!(top("68656c6c6f20776f726c64"), Some("from_hex"));
        assert_eq!(top("68:65:6c:6c:6f"), Some("from_hex"));
        assert_eq!(top("NBSWY3DPEB3W64TMMQ======"), Some("from_base32"));
        assert_eq!(top("0110100001101001"), Some("from_binary"));
        assert_eq!(top("104 101 108 108 111"), Some("from_decimal"));
        assert_eq!(top(".... . .-.. .-.. ---"), Some("from_morse"));
        assert_eq!(top("hello%20world%21"), Some("url_decode"));
        assert_eq!(top("a &lt;b&gt; &#65;"), Some("html_unescape"));
        assert_eq!(top("caf\\u00e9"), Some("unescape_unicode"));
        assert_eq!(top("xn--mnchen-3ya.de"), Some("from_punycode"));
        assert_eq!(top("<~BOu!rDZ~>"), Some("from_base85"));
        assert_eq!(top(r#"{"a": [1, 2]}"#), Some("json_parse"));
        assert_eq!(top("00000000: 6865 6c6c 6f0a                           hello."), Some("from_hexdump"));
        assert_eq!(top("Caf=C3=A9 au lait"), Some("from_quoted_printable"));
    }

    #[test]
    fn finds_compressed_data() {
        let gz = Value::Bytes(vec![
            0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00, 0x86,
            0xa6, 0x10, 0x36, 0x05, 0x00, 0x00, 0x00,
        ]);
        let g = &detect(&gz)[0];
        assert_eq!((g.op, &g.output), ("gunzip", &Value::Bytes(b"hello".to_vec())));
        // base64 of gzip: the decoded bytes are recognised by their signature.
        let g = &detect(&Value::from("H4sIAAAAAAAAA8tIzcnJBwCGphA2BQAAAA=="))[0];
        assert_eq!(g.op, "from_base64");
        assert!(g.reason.contains("gzip"), "{}", g.reason);
    }

    #[test]
    fn base64_of_binary_and_hex_pairs() {
        // zlib("inflate me please") in base64: recognised by its header.
        let g = &detect(&Value::from("eJzLzEvLSSxJVchNVSjISU0sTgUAOlsGcA=="))[0];
        assert_eq!(g.op, "from_base64");
        assert!(g.reason.contains("zlib"), "{}", g.reason);
        // A random 32-byte key, and a URL-safe token: binary, but clearly base64.
        assert_eq!(top("BwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMkJSY="), Some("from_base64"));
        assert_eq!(top("-_8gdXNlcjphbGljZT94PTE"), Some("from_base64"));
        // All-digit pairs are still hex bytes.
        let g = &detect(&Value::from("48 69 20 74 68 65 72 65"))[0];
        assert_eq!((g.op, g.score > 0.7), ("from_hex", true));
    }

    #[test]
    fn plain_text_gets_no_confident_guess() {
        for s in [
            "hello world",
            "The quick brown fox jumps over the lazy dog.",
            "error: file not found",
            "12345",
            "abcd",
            "password",
            "getUserById",
            "192.168.1.10",
            "2026-12-17",
            "1234567890",
            "/usr/local/bin/bb",
            "someone@example.com",
            "timeout=30",
            "Meet me at the usual place at 10pm",
            r#"127.0.0.1 - - [16/Dec/2026:00:00:00] "GET /index.html HTTP/1.1" 200 512"#,
            "deadbeef",
        ] {
            assert_eq!(ops(s), Vec::<&str>::new(), "{s}");
        }
    }

    #[test]
    fn guesses_are_ranked_and_explained() {
        let gs = detect(&Value::from("SGVsbG8sIFdvcmxkIQ=="));
        assert!(gs.windows(2).all(|w| w[0].score >= w[1].score));
        let g = &gs[0];
        assert_eq!(g.output, Value::Bytes(b"Hello, World!".to_vec()));
        assert!(g.reason.contains("Hello, World!"), "{}", g.reason);
        assert_eq!(g.step(), "from_base64");
        let v = detect(&Value::from("xn--mnchen-3ya.de"))[0].to_value();
        assert!(v.render_json(false).contains(r#""step":"from_punycode(idn=true)""#), "{}", v.render_json(false));
    }

    #[test]
    fn big_values_are_sampled() {
        // A wrapped base64 stream of about 200 KB, like `base64` prints it.
        let Some(Value::Text(b64)) = try_op("to_base64", &[], &Value::from("Hello, World! ".repeat(11_000))) else {
            panic!("to_base64 failed")
        };
        let wrapped: Vec<String> = b64.as_bytes().chunks(76).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
        let text = wrapped.join("\n");
        for v in [Value::Bytes(text.clone().into_bytes()), Value::from(text)] {
            let g = &detect(&v)[0];
            assert_eq!(g.op, "from_base64");
            assert!(g.reason.contains("first 64 KiB"));
        }
    }
}
