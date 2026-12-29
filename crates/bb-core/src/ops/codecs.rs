//! More encodings: Base58/62/85/45, octal, decimal and character codes,
//! hexdumps, quoted-printable, string and Unicode escapes, Punycode, Morse and
//! endianness swaps.

use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "to_base58",
        category: Category::Encoding,
        description: "Encode bytes as Base58 (Bitcoin addresses, IPFS). Each leading zero byte becomes the alphabet's first character.",
        args: &[BASE58_ALPHABET],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(|v, a| Ok(Value::Text(encode_radix(&v.into_bytes(), base58_alphabet(a))))),
    },
    OpDef {
        name: "from_base58",
        category: Category::Encoding,
        description: "Decode Base58 to bytes. Whitespace is ignored.",
        args: &[BASE58_ALPHABET],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| decode_radix(&v.into_text()?, base58_alphabet(a), "Base58").map(Value::Bytes)),
    },
    OpDef {
        name: "to_base62",
        category: Category::Encoding,
        description: "Encode bytes as Base62 (0-9, A-Z, a-z), treating them as one big number. Each leading zero byte becomes '0'.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(|v, _| Ok(Value::Text(encode_radix(&v.into_bytes(), BASE62)))),
    },
    OpDef {
        name: "from_base62",
        category: Category::Encoding,
        description: "Decode Base62 (0-9, A-Z, a-z) to bytes. Whitespace is ignored.",
        args: &[],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| decode_radix(&v.into_text()?, BASE62, "Base62").map(Value::Bytes)),
    },
    OpDef {
        name: "to_base85",
        category: Category::Encoding,
        description: "Encode bytes as Base85: standard (Ascii85, as in PDF and PostScript), Z85 (ZeroMQ) or IPv6 (RFC 1924, as in git binary diffs).",
        args: &[BASE85_ALPHABET, ArgSpec::bool("delimiters", false, "Wrap standard output in <~ ~>")],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(to_base85),
    },
    OpDef {
        name: "from_base85",
        category: Category::Encoding,
        description: "Decode Base85. Whitespace and <~ ~> delimiters are ignored; 'z' stands for four zero bytes in the standard alphabet.",
        args: &[BASE85_ALPHABET],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(from_base85),
    },
    OpDef {
        name: "to_base45",
        category: Category::Encoding,
        description: "Encode bytes as Base45 (RFC 9285, used in QR codes such as EU COVID certificates).",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(to_base45),
    },
    OpDef {
        name: "from_base45",
        category: Category::Encoding,
        description: "Decode Base45 (RFC 9285).",
        args: &[],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(from_base45),
    },
    OpDef {
        name: "to_octal",
        category: Category::Encoding,
        description: "Write each byte as an octal number.",
        args: &[ArgSpec::text("delimiter", " ", "Separator between bytes")],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(|v, a| {
            Ok(Value::Text(join_bytes(&v.into_bytes(), a.str("delimiter"), |b| format!("{b:o}"))))
        }),
    },
    OpDef {
        name: "from_octal",
        category: Category::Encoding,
        description: "Read octal numbers (separated by spaces, commas or other punctuation) as bytes.",
        args: &[],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| parse_bytes(&v.into_text()?, 8).map(Value::Bytes)),
    },
    OpDef {
        name: "to_decimal",
        category: Category::Encoding,
        description: "Write each byte as a decimal number (0-255).",
        args: &[ArgSpec::text("delimiter", " ", "Separator between bytes")],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(|v, a| Ok(Value::Text(join_bytes(&v.into_bytes(), a.str("delimiter"), |b| b.to_string())))),
    },
    OpDef {
        name: "from_decimal",
        category: Category::Encoding,
        description: "Read decimal numbers (0-255, separated by spaces, commas or other punctuation) as bytes.",
        args: &[],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| parse_bytes(&v.into_text()?, 10).map(Value::Bytes)),
    },
    OpDef {
        name: "to_charcode",
        category: Category::Encoding,
        description: "Write each character's Unicode code point as a number in the given base (16 gives e.g. \"48 e9 1f600\").",
        args: &[
            ArgSpec::int("base", 16, "Number base, 2-36"),
            ArgSpec::text("delimiter", " ", "Separator between characters"),
        ],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(to_charcode),
    },
    OpDef {
        name: "from_charcode",
        category: Category::Encoding,
        description: "Read Unicode code points written in the given base (separated by spaces, commas or other punctuation) as text.",
        args: &[ArgSpec::int("base", 16, "Number base, 2-36")],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(from_charcode),
    },
    OpDef {
        name: "to_hexdump",
        category: Category::Encoding,
        description: "Format bytes as a hexdump: offset, hex bytes and printable characters, like `hexdump -C`.",
        args: &[ArgSpec::int("width", 16, "Bytes per line"), ArgSpec::bool("upper", false, "Upper-case hex")],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(to_hexdump),
    },
    OpDef {
        name: "from_hexdump",
        category: Category::Encoding,
        description: "Read the bytes back out of a hexdump (`hexdump -C`, `xxd` or to_hexdump output).",
        args: &[],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(from_hexdump),
    },
    OpDef {
        name: "to_quoted_printable",
        category: Category::Encoding,
        description: "Encode bytes as quoted-printable (RFC 2045, used in email): =XX escapes and lines of at most 76 characters.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(|v, _| Ok(Value::Text(to_quoted_printable(&v.into_bytes())))),
    },
    OpDef {
        name: "from_quoted_printable",
        category: Category::Encoding,
        description: "Decode quoted-printable (RFC 2045): =XX escapes and soft line breaks.",
        args: &[],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| Ok(Value::Bytes(from_quoted_printable(v.into_text()?.as_bytes())))),
    },
    OpDef {
        name: "escape_string",
        category: Category::Encoding,
        description: "Escape text for a string literal: backslash, quotes and control characters (\\n, \\t, \\xNN, ...).",
        args: &[
            ArgSpec::choice("quotes", &["double", "single", "both", "none"], "double", "Which quotes to escape"),
            ArgSpec::bool("ascii", false, "Also escape non-ASCII characters as \\u{...}"),
        ],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(escape_string),
    },
    OpDef {
        name: "unescape_string",
        category: Category::Encoding,
        description: "Interpret backslash escapes: \\n \\r \\t \\b \\f \\v \\0 \\\\ \\' \\\" \\xNN \\uXXXX (with surrogate pairs) \\u{X...} and octal \\NNN.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, _| unescape_string(&v.into_text()?).map(Value::Text)),
    },
    OpDef {
        name: "escape_unicode",
        category: Category::Encoding,
        description: "Write non-ASCII characters (or all characters) as Unicode escapes. \\u and %u use UTF-16 (surrogate pairs above U+FFFF), as JavaScript and JSON do.",
        args: &[
            ArgSpec::choice("prefix", &["\\u", "%u", "U+"], "\\u", "Escape style"),
            ArgSpec::bool("all", false, "Escape every character, not just non-ASCII ones"),
            ArgSpec::bool("upper", true, "Upper-case hex"),
        ],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(escape_unicode),
    },
    OpDef {
        name: "unescape_unicode",
        category: Category::Encoding,
        description: "Replace Unicode escapes with the characters: \\uXXXX (joining surrogate pairs), \\u{X...}, %uXXXX and U+XXXX.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, _| unescape_unicode(&v.into_text()?).map(Value::Text)),
    },
    OpDef {
        name: "to_punycode",
        category: Category::Encoding,
        description: "Encode text as Punycode (RFC 3492). With idn, convert a whole domain name instead (münchen.de -> xn--mnchen-3ya.de).",
        args: &[ArgSpec::bool("idn", false, "Convert a domain name (with xn-- prefixes)")],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(to_punycode),
    },
    OpDef {
        name: "from_punycode",
        category: Category::Encoding,
        description: "Decode Punycode (RFC 3492). With idn, convert a whole domain name (xn--mnchen-3ya.de -> münchen.de).",
        args: &[ArgSpec::bool("idn", false, "Convert a domain name (with xn-- prefixes)")],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(from_punycode),
    },
    OpDef {
        name: "to_morse",
        category: Category::Encoding,
        description: "Encode text as Morse code: letters separated by spaces, words by \" / \".",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, _| to_morse(&v.into_text()?).map(Value::Text)),
    },
    OpDef {
        name: "from_morse",
        category: Category::Encoding,
        description: "Decode Morse code: . and - (or _), letters separated by spaces, words by / or line breaks.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, _| from_morse(&v.into_text()?).map(Value::Text)),
    },
    OpDef {
        name: "swap_endianness",
        category: Category::Encoding,
        description: "Reverse the byte order of each word (e.g. 4-byte words: 01 02 03 04 -> 04 03 02 01).",
        args: &[
            ArgSpec::int("word_length", 4, "Bytes per word"),
            ArgSpec::bool("pad", true, "Pad an incomplete last word with zero bytes before swapping"),
        ],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(swap_endianness),
    },
];

// ---------- Base58 / Base62: the input as one big number ----------

const BASE58_ALPHABET: ArgSpec =
    ArgSpec::choice("alphabet", &["bitcoin", "ripple", "flickr"], "bitcoin", "Base58 alphabet");
const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn base58_alphabet(a: &Args) -> &'static [u8] {
    match a.str("alphabet") {
        "ripple" => b"rpshnaf39wBUDNEGHJKLM4PQRST7VWXYZ2bcdeCg65jkm8oFqi1tuvAxyz",
        "flickr" => b"123456789abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ",
        _ => b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz",
    }
}

/// Bytes as a big-endian number in base `alphabet.len()`, with each leading
/// zero byte written as the first character (the Base58 convention).
fn encode_radix(bytes: &[u8], alphabet: &[u8]) -> String {
    let base = alphabet.len() as u32;
    let zeros = bytes.iter().take_while(|&&b| b == 0).count();
    // Little-endian digits in `base`.
    let mut digits: Vec<u8> = Vec::with_capacity(bytes.len() * 138 / 100 + 1);
    for &b in &bytes[zeros..] {
        let mut carry = b as u32;
        for d in digits.iter_mut() {
            carry += (*d as u32) << 8;
            *d = (carry % base) as u8;
            carry /= base;
        }
        while carry > 0 {
            digits.push((carry % base) as u8);
            carry /= base;
        }
    }
    let mut s = String::with_capacity(zeros + digits.len());
    s.extend(std::iter::repeat_n(alphabet[0] as char, zeros));
    s.extend(digits.iter().rev().map(|&d| alphabet[d as usize] as char));
    s
}

fn decode_radix(s: &str, alphabet: &[u8], name: &str) -> Result<Vec<u8>> {
    let base = alphabet.len() as u32;
    let mut lookup = [u8::MAX; 256];
    for (i, &c) in alphabet.iter().enumerate() {
        lookup[c as usize] = i as u8;
    }
    let chars: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    let zeros = chars.iter().take_while(|&&c| c == alphabet[0] as char).count();
    // Little-endian bytes.
    let mut bytes: Vec<u8> = Vec::with_capacity(chars.len());
    for (pos, &c) in chars.iter().enumerate().skip(zeros) {
        let digit = if c.is_ascii() { lookup[c as usize] } else { u8::MAX };
        if digit == u8::MAX {
            return Err(Error::op(format!("invalid {name} character {c:?} at position {pos}")));
        }
        let mut carry = digit as u32;
        for b in bytes.iter_mut() {
            carry += (*b as u32) * base;
            *b = carry as u8;
            carry >>= 8;
        }
        while carry > 0 {
            bytes.push(carry as u8);
            carry >>= 8;
        }
    }
    let mut out = vec![0u8; zeros];
    out.extend(bytes.iter().rev());
    Ok(out)
}

// ---------- Base85 ----------

const BASE85_ALPHABET: ArgSpec =
    ArgSpec::choice("alphabet", &["standard", "z85", "ipv6"], "standard", "Ascii85, Z85 (ZeroMQ) or RFC 1924");
const Z85: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?&<>()[]{}@%$#";
const RFC1924: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_`{|}~";

/// The 85 characters of an alphabet (`None` for standard Ascii85: '!'..='u').
fn base85_chars(name: &str) -> Option<&'static [u8]> {
    match name {
        "z85" => Some(Z85),
        "ipv6" => Some(RFC1924),
        _ => None,
    }
}

fn to_base85(v: Value, a: &Args) -> Result<Value> {
    let bytes = v.into_bytes();
    let alphabet = base85_chars(a.str("alphabet"));
    let standard = alphabet.is_none();
    let digit = |d: u32| match alphabet {
        Some(al) => al[d as usize] as char,
        None => (b'!' + d as u8) as char,
    };
    let mut out = String::with_capacity(bytes.len() * 5 / 4 + 6);
    for chunk in bytes.chunks(4) {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        let mut n = u32::from_be_bytes(word);
        if standard && n == 0 && chunk.len() == 4 {
            out.push('z');
            continue;
        }
        let mut group = [' '; 5];
        for slot in group.iter_mut().rev() {
            *slot = digit(n % 85);
            n /= 85;
        }
        // A partial final group of k bytes needs only k + 1 characters.
        out.extend(&group[..chunk.len() + 1]);
    }
    if standard && a.bool("delimiters") {
        out = format!("<~{out}~>");
    }
    Ok(Value::Text(out))
}

fn from_base85(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let alphabet = base85_chars(a.str("alphabet"));
    let mut lookup = [u8::MAX; 256];
    match alphabet {
        Some(al) => al.iter().enumerate().for_each(|(i, &c)| lookup[c as usize] = i as u8),
        None => (0..85u8).for_each(|i| lookup[(b'!' + i) as usize] = i),
    }
    let mut body: &str = s.trim();
    if alphabet.is_none() {
        body = body.strip_prefix("<~").unwrap_or(body);
        body = body.strip_suffix("~>").unwrap_or(body);
    }
    let mut out = Vec::with_capacity(body.len() * 4 / 5);
    let mut group: Vec<u32> = Vec::with_capacity(5);
    let flush = |group: &[u32], out: &mut Vec<u8>| -> Result<()> {
        let mut n: u64 = 0;
        for i in 0..5 {
            n = n * 85 + *group.get(i).unwrap_or(&84) as u64;
        }
        let n = u32::try_from(n).map_err(|_| Error::op("invalid Base85: a group is larger than 32 bits"))?;
        out.extend(&n.to_be_bytes()[..group.len() - 1]);
        Ok(())
    };
    for (pos, c) in body.chars().enumerate() {
        if c.is_whitespace() {
            continue;
        }
        if c == 'z' && alphabet.is_none() {
            if !group.is_empty() {
                return Err(Error::op(format!("invalid Base85: 'z' inside a group at position {pos}")));
            }
            out.extend([0; 4]);
            continue;
        }
        let d = if c.is_ascii() { lookup[c as usize] } else { u8::MAX };
        if d == u8::MAX {
            return Err(Error::op(format!("invalid Base85 character {c:?} at position {pos}")));
        }
        group.push(d as u32);
        if group.len() == 5 {
            flush(&group, &mut out)?;
            group.clear();
        }
    }
    match group.len() {
        0 => {}
        1 => return Err(Error::op("invalid Base85: the last group has only one character")),
        _ => flush(&group, &mut out)?,
    }
    Ok(Value::Bytes(out))
}

// ---------- Base45 (RFC 9285) ----------

const BASE45: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

fn to_base45(v: Value, _: &Args) -> Result<Value> {
    let bytes = v.into_bytes();
    let mut out = String::with_capacity(bytes.len() * 3 / 2 + 2);
    for chunk in bytes.chunks(2) {
        let (mut n, len) = match chunk {
            [a, b] => ((*a as u32) << 8 | *b as u32, 3),
            [a] => (*a as u32, 2),
            _ => unreachable!(),
        };
        for _ in 0..len {
            out.push(BASE45[(n % 45) as usize] as char);
            n /= 45;
        }
    }
    Ok(Value::Text(out))
}

fn from_base45(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let digits = s
        .trim_end_matches(['\n', '\r'])
        .chars()
        .enumerate()
        .map(|(pos, c)| {
            BASE45
                .iter()
                .position(|&b| b as char == c)
                .map(|d| d as u32)
                .ok_or_else(|| Error::op(format!("invalid Base45 character {c:?} at position {pos}")))
        })
        .collect::<Result<Vec<_>>>()?;
    if digits.len() % 3 == 1 {
        return Err(Error::op("invalid Base45: length leaves a single character"));
    }
    let mut out = Vec::with_capacity(digits.len() * 2 / 3);
    for group in digits.chunks(3) {
        let n = group.iter().rev().fold(0u32, |acc, d| acc * 45 + d);
        if group.len() == 3 {
            let n = u16::try_from(n).map_err(|_| Error::op("invalid Base45: a group is larger than 16 bits"))?;
            out.extend(n.to_be_bytes());
        } else {
            out.push(u8::try_from(n).map_err(|_| Error::op("invalid Base45: the last group is larger than a byte"))?);
        }
    }
    Ok(Value::Bytes(out))
}

// ---------- numbers ----------

fn join_bytes(bytes: &[u8], sep: &str, f: impl Fn(u8) -> String) -> String {
    bytes.iter().map(|&b| f(b)).collect::<Vec<_>>().join(sep)
}

/// Numbers in `radix`, separated by anything that isn't a digit of that radix.
fn numbers(s: &str, radix: u32) -> impl Iterator<Item = (usize, &str)> {
    s.split(move |c: char| !c.is_digit(radix)).filter(|t| !t.is_empty()).map(move |t| {
        let pos = t.as_ptr() as usize - s.as_ptr() as usize;
        (pos, t)
    })
}

fn parse_bytes(s: &str, radix: u32) -> Result<Vec<u8>> {
    numbers(s, radix)
        .map(|(pos, t)| {
            u8::from_str_radix(t, radix)
                .map_err(|_| Error::op(format!("{t} (at offset {pos}) is not a byte value (0-255)")))
        })
        .collect()
}

fn radix(a: &Args) -> Result<u32> {
    match a.int("base") {
        b @ 2..=36 => Ok(b as u32),
        b => Err(Error::Arg(format!("base must be between 2 and 36, not {b}"))),
    }
}

fn to_charcode(v: Value, a: &Args) -> Result<Value> {
    let base = radix(a)?;
    let codes: Vec<String> = v
        .into_text()?
        .chars()
        .map(|c| {
            let mut n = c as u32;
            let mut digits = Vec::new();
            loop {
                digits.push(std::char::from_digit(n % base, base).unwrap());
                n /= base;
                if n == 0 {
                    break;
                }
            }
            digits.iter().rev().collect()
        })
        .collect();
    Ok(Value::Text(codes.join(a.str("delimiter"))))
}

fn from_charcode(v: Value, a: &Args) -> Result<Value> {
    let base = radix(a)?;
    let s = v.into_text()?;
    numbers(&s, base)
        .map(|(pos, t)| {
            u32::from_str_radix(t, base)
                .ok()
                .and_then(char::from_u32)
                .ok_or_else(|| Error::op(format!("{t} (at offset {pos}) is not a Unicode code point")))
        })
        .collect::<Result<String>>()
        .map(Value::Text)
}

// ---------- hexdump ----------

fn to_hexdump(v: Value, a: &Args) -> Result<Value> {
    let width = match a.int("width") {
        w @ 1..=256 => w as usize,
        w => return Err(Error::Arg(format!("width must be between 1 and 256, not {w}"))),
    };
    let bytes = v.into_bytes();
    let hex = |b: u8| if a.bool("upper") { format!("{b:02X}") } else { format!("{b:02x}") };
    let mut out = String::with_capacity(bytes.len() * 5);
    for (i, line) in bytes.chunks(width).enumerate() {
        out.push_str(&format!("{:08x}  ", i * width));
        for j in 0..width {
            match line.get(j) {
                Some(&b) => out.push_str(&hex(b)),
                None => out.push_str("  "),
            }
            out.push(' ');
            // An extra space after every 8 bytes, as hexdump -C does.
            if j % 8 == 7 && j + 1 < width {
                out.push(' ');
            }
        }
        out.push(' ');
        out.push('|');
        out.extend(line.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }));
        out.push_str("|\n");
    }
    Ok(Value::Text(out))
}

fn from_hexdump(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let mut out = Vec::new();
    for (n, line) in s.lines().enumerate() {
        let line = line.trim_end();
        if line.trim() == "*" {
            return Err(Error::op(format!(
                "line {}: '*' marks repeated lines that hexdump left out; make the dump with hexdump -v",
                n + 1
            )));
        }
        // Drop the offset ("00000010" or "00000010:").
        let rest = line.trim_start();
        let Some(offset_end) = rest.find(|c: char| c == ':' || c.is_whitespace()) else {
            continue; // only an offset: the final line of hexdump -C
        };
        if !rest[..offset_end].chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(Error::op(format!("line {}: expected an offset at the start", n + 1)));
        }
        let rest = &rest[offset_end..];
        // xxd ("offset: hex  text") ends the hex at two spaces; hexdump -C
        // ("offset  hex  hex  |text|") puts two spaces between its 8-byte
        // halves, so its hex ends at the first '|' instead.
        let hex = match rest.strip_prefix(':') {
            Some(body) => {
                let body = body.trim_start();
                body.find("  ").map_or(body, |i| &body[..i])
            }
            None => rest.find('|').map_or(rest, |i| &rest[..i]),
        };
        let digits: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        if digits.len() % 2 == 1 || !digits.iter().all(u8::is_ascii_hexdigit) {
            return Err(Error::op(format!("line {}: invalid hex bytes {:?}", n + 1, hex.trim())));
        }
        for pair in digits.chunks(2) {
            out.push(u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap());
        }
    }
    Ok(Value::Bytes(out))
}

// ---------- quoted-printable ----------

fn to_quoted_printable(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3 / 2);
    let mut line_len = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            out.push('\n');
            line_len = 0;
            i += 1;
            continue;
        }
        let at_line_end = matches!(bytes.get(i + 1), None | Some(b'\n'));
        let literal = matches!(b, b'!'..=b'~') && b != b'=' || (matches!(b, b' ' | b'\t') && !at_line_end);
        let piece = if literal { (b as char).to_string() } else { format!("={b:02X}") };
        // Keep room for the '=' of a soft line break. As in Python's
        // binascii.b2a_qp, an escape must end by column 75, while a literal
        // may reach 76 just before a newline or the end of the data.
        let fits = if literal {
            line_len + 1 < 76 || matches!(bytes.get(i + 1), None | Some(b'\n'))
        } else {
            line_len + 3 < 76
        };
        if !fits {
            out.push_str("=\n");
            line_len = 0;
        }
        out.push_str(&piece);
        line_len += piece.len();
        i += 1;
    }
    out
}

/// Decode quoted-printable (RFC 2045); also used for MIME bodies, which may
/// hold bytes that aren't UTF-8.
pub(super) fn from_quoted_printable(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'=' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        // Soft line break: '=' then optional whitespace then a newline.
        let mut j = i + 1;
        while j < b.len() && matches!(b[j], b' ' | b'\t') {
            j += 1;
        }
        if b.get(j) == Some(&b'\n') {
            i = j + 1;
            continue;
        }
        if b.get(j) == Some(&b'\r') && b.get(j + 1) == Some(&b'\n') {
            i = j + 2;
            continue;
        }
        if let (Some(&h), Some(&l)) = (b.get(i + 1), b.get(i + 2))
            && h.is_ascii_hexdigit()
            && l.is_ascii_hexdigit()
        {
            out.push((hex_digit(h) << 4) | hex_digit(l));
            i += 3;
            continue;
        }
        // Not a valid escape: keep it as is, like most decoders.
        out.push(b'=');
        i += 1;
    }
    out
}

fn hex_digit(c: u8) -> u8 {
    (c as char).to_digit(16).expect("checked hex digit") as u8
}

// ---------- string escapes ----------

fn escape_string(v: Value, a: &Args) -> Result<Value> {
    let quotes = a.str("quotes");
    let ascii = a.bool("ascii");
    let mut out = String::new();
    for c in v.into_text()?.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' if matches!(quotes, "double" | "both") => out.push_str("\\\""),
            '\'' if matches!(quotes, "single" | "both") => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\u{b}' => out.push_str("\\v"),
            '\0' => out.push_str("\\0"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if ascii && !c.is_ascii() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    Ok(Value::Text(out))
}

fn hex_digits(chars: &[char], i: usize, n: usize) -> Option<u32> {
    let s: String = chars.get(i..i + n)?.iter().collect();
    if s.chars().all(|c| c.is_ascii_hexdigit()) { u32::from_str_radix(&s, 16).ok() } else { None }
}

/// `\u{...}` starting at `i` (just after the `u`): the code point and the index after `}`.
fn braced(chars: &[char], i: usize) -> Option<(u32, usize)> {
    if chars.get(i) != Some(&'{') {
        return None;
    }
    let end = (i + 1..chars.len().min(i + 9)).find(|&j| chars[j] == '}')?;
    hex_digits(chars, i + 1, end - i - 1).map(|n| (n, end + 1))
}

/// A `\uXXXX` code unit at `i` (just after the `u`), joined with a following
/// `\uXXXX` low surrogate. Returns the character and the index after it.
fn utf16_escape(chars: &[char], i: usize, prefix: &[char]) -> Option<(char, usize)> {
    let hi = hex_digits(chars, i, 4)?;
    if (0xD800..0xDC00).contains(&hi) {
        let j = i + 4;
        if chars.get(j..j + prefix.len()) == Some(prefix)
            && let Some(lo) = hex_digits(chars, j + prefix.len(), 4)
            && (0xDC00..0xE000).contains(&lo)
        {
            let c = char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00))?;
            return Some((c, j + prefix.len() + 4));
        }
    }
    char::from_u32(hi).map(|c| (c, i + 4))
}

fn unescape_string(s: &str) -> Result<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '\\' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let Some(&e) = chars.get(i + 1) else {
            return Err(Error::op("trailing backslash"));
        };
        i += 2;
        let bad = |what: &str| Error::op(format!("invalid {what} escape at offset {}", i - 2));
        match e {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'v' => out.push('\u{b}'),
            'x' => {
                let n = hex_digits(&chars, i, 2).ok_or_else(|| bad("\\x"))?;
                out.push(char::from_u32(n).unwrap());
                i += 2;
            }
            'u' => {
                if let Some((n, next)) = braced(&chars, i) {
                    out.push(char::from_u32(n).ok_or_else(|| bad("\\u{}"))?);
                    i = next;
                } else {
                    let (c, next) = utf16_escape(&chars, i, &['\\', 'u']).ok_or_else(|| bad("\\u"))?;
                    out.push(c);
                    i = next;
                }
            }
            '0'..='7' => {
                // Up to three octal digits (\0 alone is NUL).
                let mut n = e.to_digit(8).unwrap();
                let mut len = 1;
                while len < 3
                    && let Some(d) = chars.get(i).and_then(|c| c.to_digit(8))
                {
                    n = n * 8 + d;
                    i += 1;
                    len += 1;
                }
                out.push(char::from_u32(n).unwrap());
            }
            // \\ \' \" \` \/ and any other character stand for themselves.
            c => out.push(c),
        }
    }
    Ok(out)
}

fn escape_unicode(v: Value, a: &Args) -> Result<Value> {
    let prefix = a.str("prefix");
    let all = a.bool("all");
    let upper = a.bool("upper");
    let hex = |n: u32, width: usize| {
        if upper { format!("{n:0width$X}") } else { format!("{n:0width$x}") }
    };
    let mut out = String::new();
    for c in v.into_text()?.chars() {
        if c.is_ascii() && !all {
            out.push(c);
        } else if prefix == "U+" {
            out.push_str(&format!("U+{}", hex(c as u32, 4)));
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(prefix);
                out.push_str(&hex(*unit as u32, 4));
            }
        }
    }
    Ok(Value::Text(out))
}

fn unescape_unicode(s: &str) -> Result<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let decoded = match (c, next) {
            ('\\', Some('u')) => braced(&chars, i + 2)
                .and_then(|(n, end)| char::from_u32(n).map(|c| (c, end)))
                .or_else(|| utf16_escape(&chars, i + 2, &['\\', 'u'])),
            ('%', Some('u')) => utf16_escape(&chars, i + 2, &['%', 'u']),
            ('U', Some('+')) => {
                // U+ followed by 4 to 6 hex digits.
                let len = (0..6).take_while(|&k| chars.get(i + 2 + k).is_some_and(char::is_ascii_hexdigit)).count();
                if len >= 4 {
                    hex_digits(&chars, i + 2, len).and_then(char::from_u32).map(|c| (c, i + 2 + len))
                } else {
                    None
                }
            }
            _ => None,
        };
        match decoded {
            Some((c, end)) => {
                out.push(c);
                i = end;
            }
            None => {
                out.push(c);
                i += 1;
            }
        }
    }
    Ok(out)
}

// ---------- Punycode ----------

fn to_punycode(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    if a.bool("idn") {
        return idna::domain_to_ascii(&s)
            .map(Value::Text)
            .map_err(|e| Error::op(format!("not a valid domain name: {e:?}")));
    }
    idna::punycode::encode_str(&s).map(Value::Text).ok_or_else(|| Error::op("text is too long for Punycode"))
}

fn from_punycode(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    if a.bool("idn") {
        let (out, res) = idna::domain_to_unicode(&s);
        return res.map(|()| Value::Text(out)).map_err(|e| Error::op(format!("not a valid domain name: {e:?}")));
    }
    idna::punycode::decode_to_string(&s).map(Value::Text).ok_or_else(|| Error::op("invalid Punycode"))
}

// ---------- Morse ----------

const MORSE: &[(char, &str)] = &[
    ('A', ".-"),
    ('B', "-..."),
    ('C', "-.-."),
    ('D', "-.."),
    ('E', "."),
    ('F', "..-."),
    ('G', "--."),
    ('H', "...."),
    ('I', ".."),
    ('J', ".---"),
    ('K', "-.-"),
    ('L', ".-.."),
    ('M', "--"),
    ('N', "-."),
    ('O', "---"),
    ('P', ".--."),
    ('Q', "--.-"),
    ('R', ".-."),
    ('S', "..."),
    ('T', "-"),
    ('U', "..-"),
    ('V', "...-"),
    ('W', ".--"),
    ('X', "-..-"),
    ('Y', "-.--"),
    ('Z', "--.."),
    ('0', "-----"),
    ('1', ".----"),
    ('2', "..---"),
    ('3', "...--"),
    ('4', "....-"),
    ('5', "....."),
    ('6', "-...."),
    ('7', "--..."),
    ('8', "---.."),
    ('9', "----."),
    ('.', ".-.-.-"),
    (',', "--..--"),
    ('?', "..--.."),
    ('\'', ".----."),
    ('!', "-.-.--"),
    ('/', "-..-."),
    ('(', "-.--."),
    (')', "-.--.-"),
    ('&', ".-..."),
    (':', "---..."),
    (';', "-.-.-."),
    ('=', "-...-"),
    ('+', ".-.-."),
    ('-', "-....-"),
    ('_', "..--.-"),
    ('"', ".-..-."),
    ('$', "...-..-"),
    ('@', ".--.-."),
];

fn to_morse(s: &str) -> Result<String> {
    let words = s
        .split_whitespace()
        .map(|word| {
            word.chars()
                .map(|c| {
                    let up = c.to_ascii_uppercase();
                    MORSE
                        .iter()
                        .find(|(m, _)| *m == up)
                        .map(|(_, code)| *code)
                        .ok_or_else(|| Error::op(format!("{c:?} has no Morse code")))
                })
                .collect::<Result<Vec<_>>>()
                .map(|codes| codes.join(" "))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(words.join(" / "))
}

fn from_morse(s: &str) -> Result<String> {
    let normalized: String = s
        .chars()
        .map(|c| {
            if matches!(c, '_' | '−' | '–') {
                '-'
            } else if c == '·' {
                '.'
            } else {
                c
            }
        })
        .collect();
    let words = normalized
        .split(['/', '\n', '|'])
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(|word| {
            word.split_whitespace()
                .map(|code| {
                    MORSE
                        .iter()
                        .find(|(_, m)| *m == code)
                        .map(|(c, _)| *c)
                        .ok_or_else(|| Error::op(format!("{code:?} is not a Morse letter")))
                })
                .collect::<Result<String>>()
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(words.join(" "))
}

// ---------- endianness ----------

fn swap_endianness(v: Value, a: &Args) -> Result<Value> {
    let n = match a.int("word_length") {
        n @ 1..=1024 => n as usize,
        n => return Err(Error::Arg(format!("word_length must be between 1 and 1024, not {n}"))),
    };
    let mut bytes = v.into_bytes();
    if a.bool("pad") && !bytes.len().is_multiple_of(n) {
        bytes.resize(bytes.len().div_ceil(n) * n, 0);
    }
    bytes.chunks_mut(n).for_each(<[u8]>::reverse);
    Ok(Value::Bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use crate::Value;

    fn bytes(b: &[u8]) -> Value {
        Value::Bytes(b.to_vec())
    }

    fn arg(name: &'static str, v: &str) -> (&'static str, Value) {
        (name, Value::from(v))
    }

    /// Encode with `to`, check the expected text, and decode it back.
    #[track_caller]
    fn round_trip(to: &str, from: &str, input: &[u8], encoded: &str, args: &[(&'static str, Value)]) {
        assert_eq!(op(to, bytes(input), args), Value::from(encoded), "{to}");
        assert_eq!(op(from, encoded, args), bytes(input), "{from}");
    }

    #[test]
    fn base58() {
        round_trip("to_base58", "from_base58", b"Hello World!", "2NEpo7TZRRrLZSi2U", &[]);
        round_trip("to_base58", "from_base58", b"\0\0\x01", "112", &[]);
        round_trip("to_base58", "from_base58", b"", "", &[]);
        round_trip("to_base58", "from_base58", b"Hello World!", "p4NFofTZRRiLZS5p7", &[arg("alphabet", "ripple")]);
        assert!(try_op("from_base58", "0OIl", &[]).unwrap_err().to_string().contains("invalid Base58 character '0'"));
    }

    #[test]
    fn base62() {
        // 0x48656c6c6f = 310939249775
        round_trip("to_base62", "from_base62", b"Hello", "5TP3P3v", &[]);
        round_trip("to_base62", "from_base62", b"\0\xff", "047", &[]);
    }

    #[test]
    fn base85() {
        // Python: base64.a85encode / b85encode; Z85 from the ZeroMQ spec.
        round_trip("to_base85", "from_base85", b"Hello, World!", "87cURD_*#4DfTZ)+T", &[]);
        round_trip("to_base85", "from_base85", b"\0\0\0\0abc", "z@:E^", &[]);
        assert_eq!(op("to_base85", "hi", &[("delimiters", true.into())]), Value::from("<~BP@~>"));
        assert_eq!(op("from_base85", "<~ BP\n@ ~>", &[]), bytes(b"hi"));
        round_trip(
            "to_base85",
            "from_base85",
            &[0x86, 0x4F, 0xD2, 0x6F, 0xB5, 0x59, 0xF7, 0x5B],
            "HelloWorld",
            &[arg("alphabet", "z85")],
        );
        round_trip("to_base85", "from_base85", b"Hello, World!", "NM&qnZ!92JZ*pv8Ap", &[arg("alphabet", "ipv6")]);
        assert!(try_op("from_base85", "s8W-\"", &[]).unwrap_err().to_string().contains("larger than 32 bits"));
    }

    #[test]
    fn base45() {
        // RFC 9285 section 4.
        round_trip("to_base45", "from_base45", b"AB", "BB8", &[]);
        round_trip("to_base45", "from_base45", b"Hello!!", "%69 VD92EX0", &[]);
        round_trip("to_base45", "from_base45", b"base-45", "UJCLQE7W581", &[]);
        assert_eq!(op("from_base45", "QED8WEX0", &[]), bytes(b"ietf!"));
        assert!(try_op("from_base45", "GGW", &[]).is_err()); // 65536 doesn't fit
    }

    #[test]
    fn numbers() {
        round_trip("to_octal", "from_octal", b"Hi\n", "110 151 12", &[]);
        round_trip("to_decimal", "from_decimal", b"Hi\n", "72 105 10", &[]);
        assert_eq!(op("to_decimal", "Hi", &[arg("delimiter", ",")]), Value::from("72,105"));
        assert_eq!(op("from_decimal", "[72, 105]", &[]), bytes(b"Hi"));
        assert!(try_op("from_decimal", "72 256", &[]).unwrap_err().to_string().contains("256 (at offset 3)"));
        assert_eq!(op("to_charcode", "Hé😀", &[]), Value::from("48 e9 1f600"));
        assert_eq!(op("to_charcode", "Hé", &[("base", 10i64.into())]), Value::from("72 233"));
        assert_eq!(op("from_charcode", "48 e9 1f600", &[]), Value::from("Hé😀"));
        assert_eq!(op("from_charcode", "72,233", &[("base", 10i64.into())]), Value::from("Hé"));
        assert!(try_op("to_charcode", "x", &[("base", 37i64.into())]).is_err());
    }

    #[test]
    fn hexdump() {
        // Same layout as `hexdump -C` (without its final offset-only line).
        let data = b"Hello, hexdump!\nline two\x00\xff";
        let dump = "00000000  48 65 6c 6c 6f 2c 20 68  65 78 64 75 6d 70 21 0a  |Hello, hexdump!.|\n\
                    00000010  6c 69 6e 65 20 74 77 6f  00 ff                    |line two..|\n";
        assert_eq!(op("to_hexdump", bytes(data), &[]), Value::from(dump));
        assert_eq!(op("from_hexdump", dump, &[]), bytes(data));
        // hexdump -C's last line is just the length.
        assert_eq!(op("from_hexdump", format!("{dump}0000001a\n"), &[]), bytes(data));
        // xxd's format.
        let xxd = "00000000: 4865 6c6c 6f2c 2068 6578 6475 6d70 210a  Hello, hexdump!.\n\
                   00000010: 6c69 6e65 2074 776f 00ff                 line two..\n";
        // A '|' or a double space in xxd's text column isn't part of the hex.
        assert_eq!(op("from_hexdump", "00000000: 7c41 2020 42  |A  B\n", &[]), bytes(b"|A  B"));
        assert_eq!(op("from_hexdump", xxd, &[]), bytes(data));
        assert!(try_op("from_hexdump", "00000000  00 00\n*\n", &[]).unwrap_err().to_string().contains("hexdump -v"));
        assert_eq!(
            op("to_hexdump", "abc", &[("width", 4i64.into()), ("upper", true.into())]),
            Value::from("00000000  61 62 63     |abc|\n")
        );
    }

    #[test]
    fn quoted_printable() {
        // Expected values from Python's quopri.encodestring.
        round_trip("to_quoted_printable", "from_quoted_printable", b"caf\xc3\xa9 = 5\n", "caf=C3=A9 =3D 5\n", &[]);
        round_trip("to_quoted_printable", "from_quoted_printable", b"trailing \nx\t", "trailing=20\nx=09", &[]);
        let long = vec![b'a'; 100];
        let enc = format!("{}=\n{}", "a".repeat(75), "a".repeat(25));
        round_trip("to_quoted_printable", "from_quoted_printable", &long, &enc, &[]);
        assert_eq!(op("from_quoted_printable", "a=\r\nb=3d=ZZ", &[]), bytes(b"ab==ZZ"));
    }

    #[test]
    fn string_escapes() {
        let raw = "say \"hi\"\n\ttab\\ é\u{1}";
        let esc = r#"say \"hi\"\n\ttab\\ é\x01"#;
        assert_eq!(op("escape_string", raw, &[]), Value::from(esc));
        assert_eq!(op("unescape_string", esc, &[]), Value::from(raw));
        assert_eq!(
            op("escape_string", "it's \"x\" é", &[arg("quotes", "single"), ("ascii", true.into())]),
            Value::from(r#"it\'s "x" \u{e9}"#)
        );
        assert_eq!(op("unescape_string", r"\u{1F600}\ud83d\ude00\x41\101\0\q", &[]), Value::from("😀😀AA\0q"));
        assert!(try_op("unescape_string", r"\xZZ", &[]).is_err());
    }

    #[test]
    fn unicode_escapes() {
        assert_eq!(op("escape_unicode", "aé😀", &[]), Value::from(r"a\u00E9\uD83D\uDE00"));
        assert_eq!(op("escape_unicode", "aé😀", &[arg("prefix", "U+")]), Value::from("aU+00E9U+1F600"));
        assert_eq!(
            op("escape_unicode", "a", &[arg("prefix", "%u"), ("all", true.into()), ("upper", false.into())]),
            Value::from("%u0061")
        );
        assert_eq!(
            op("unescape_unicode", r"a\u00E9\uD83D\uDE00 %u00e9 U+1F600 \u{1F600} \u12", &[]),
            Value::from(r"aé😀 é 😀 😀 \u12")
        );
    }

    #[test]
    fn punycode() {
        // The classic bücher example, and a whole domain name.
        assert_eq!(op("to_punycode", "bücher", &[]), Value::from("bcher-kva"));
        assert_eq!(op("from_punycode", "bcher-kva", &[]), Value::from("bücher"));
        assert_eq!(op("to_punycode", "münchen.de", &[("idn", true.into())]), Value::from("xn--mnchen-3ya.de"));
        assert_eq!(op("from_punycode", "xn--mnchen-3ya.de", &[("idn", true.into())]), Value::from("münchen.de"));
    }

    #[test]
    fn morse() {
        assert_eq!(op("to_morse", "SOS Hi!", &[]), Value::from("... --- ... / .... .. -.-.--"));
        assert_eq!(op("from_morse", "... --- ... / .... .. -.-.--", &[]), Value::from("SOS HI!"));
        assert_eq!(op("from_morse", "._ _...\n-.-.", &[]), Value::from("AB C"));
        assert!(try_op("to_morse", "é", &[]).unwrap_err().to_string().contains("no Morse code"));
    }

    #[test]
    fn endianness() {
        assert_eq!(op("swap_endianness", bytes(&[1, 2, 3, 4, 5, 6]), &[]), bytes(&[4, 3, 2, 1, 0, 0, 6, 5]));
        assert_eq!(
            op("swap_endianness", bytes(&[1, 2, 3, 4, 5]), &[("word_length", 2i64.into()), ("pad", false.into())]),
            bytes(&[2, 1, 4, 3, 5])
        );
    }
}
