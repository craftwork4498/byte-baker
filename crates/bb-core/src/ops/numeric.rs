//! Numbers as text and as bytes: integers in any radix, Python-style
//! `struct` packing (integers, floats, booleans and byte strings), and
//! variable-length integers (LEB128, zigzag).

use super::prelude::*;

const VARINT_FORMAT: ArgSpec = ArgSpec::choice(
    "format",
    &["unsigned", "zigzag", "signed"],
    "unsigned",
    "unsigned LEB128 (protobuf), zigzag (protobuf sint32/sint64) or signed LEB128 (DWARF, WebAssembly)",
);

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "to_radix",
        category: Category::Encoding,
        description: "Write an integer in any base (radix) from 2 to 36, using the digits 0-9 then a-z: \
                      255 -> \"ff\" (radix 16), \"11111111\" (radix 2), \"73\" (radix 36). Negative numbers get a \
                      leading `-`. The input can be an integer or decimal text of any length, so numbers beyond \
                      64 bits work too (\"18446744073709551616\" -> \"10000000000000000\"). Also known as base \
                      conversion, \"To Base\" or int to hex/binary/octal; `from_radix` is the reverse. For the bytes \
                      of a value in hex or binary, use `to_hex` or `to_binary` instead.",
        args: &[
            ArgSpec::int("radix", 16, "The base, from 2 to 36"),
            ArgSpec::bool("uppercase", false, "Use A-Z rather than a-z for digits above 9"),
        ],
        input: Kind::Any,
        output: Kind::Text,
        run: Runner::Sync(to_radix),
    },
    OpDef {
        name: "from_radix",
        category: Category::Encoding,
        description: "Read an integer written in any base (radix) from 2 to 36: \"ff\" -> 255 (radix 16). Letters \
                      may be either case; spaces and `_` between digits are ignored, and so is a leading `+`. \
                      A `0x`, `0o` or `0b` prefix is allowed when it matches the radix. Radix 0 picks the base \
                      from that prefix and reads decimal without one, like Python's `int(text, 0)`. The result is \
                      an integer, or decimal text when it doesn't fit in 64 bits (signed). Also known as base \
                      conversion, \"From Base\" or hex/binary/octal to int; `to_radix` is the reverse.",
        args: &[ArgSpec::int("radix", 16, "The base, from 2 to 36, or 0 to read it from a 0x/0o/0b prefix")],
        input: Kind::Text,
        output: Kind::Any,
        run: Runner::Sync(from_radix),
    },
    OpDef {
        name: "pack",
        category: Category::Data,
        description: "Pack values into bytes by a format string, like Python's `struct.pack`: a byte order \
                      (`>` or `!` big-endian, the default, or `<` little-endian), then codes, each with an \
                      optional count. Integers: `b`/`B` (8-bit signed/unsigned), `h`/`H` (16), `i`/`I` and \
                      `l`/`L` (32), `q`/`Q` (64). Floats (IEEE 754): `e` (16-bit half), `f` (32), `d` (64). \
                      `?` is a boolean byte, `x` a zero padding byte, and `Ns` a byte string of N bytes, padded \
                      with zeros or cut to fit (`s` alone is one byte). A `*` count on the last code takes \
                      every value left, and `*s` takes the whole value however long. The input is a list with one \
                      value per code (`[1, 2.5]` for `>Hf`), or a single value when the format has one. \
                      Integers that don't fit, and finite floats too large for `e` or `f`, are errors. Python's \
                      native modes (`@`, `=`) aren't supported, since their result depends on the machine. \
                      Use it for float to bytes, int to bytes, binary headers and struct packing; `unpack` is \
                      the reverse.",
        args: &[ArgSpec::text_req("format", "Byte order and codes, such as `<HHf` or `>I*s`")],
        input: Kind::Any,
        output: Kind::Bytes,
        run: Runner::Sync(pack),
    },
    OpDef {
        name: "unpack",
        category: Category::Data,
        description: "Unpack bytes into a list of values by a format string, like Python's `struct.unpack`. The \
                      format is the same as for `pack`: `>`/`!` big-endian (the default) or `<` little-endian, \
                      then codes `b B h H i I l L q Q` (integers), `e f d` (16, 32 and 64-bit floats), `?` \
                      (boolean), `x` (skipped byte) and `Ns` (N bytes), each with an optional count. A `*` count \
                      on the last code repeats it to the end of the input (`<*f` reads every float), and `*s` \
                      takes the rest as bytes. The input must be exactly as long as the format says. Unsigned \
                      64-bit integers above 2^63 come back as decimal text. Use it for bytes to float, bytes to \
                      int, binary headers and struct unpacking; `pack` is the reverse.",
        args: &[ArgSpec::text_req("format", "Byte order and codes, such as `<HHf` or `<*d`")],
        input: Kind::Bytes,
        output: Kind::List,
        run: Runner::Sync(unpack),
    },
    OpDef {
        name: "varint_encode",
        category: Category::Encoding,
        description: "Encode an integer, or a list of integers, as variable-length integers (VarInt, LEB128): \
                      seven bits per byte, low bits first, with the top bit set on every byte but the last \
                      (300 -> ac 02). `unsigned` is the protobuf and LEB128 form, `zigzag` maps signed numbers \
                      to unsigned first (0, -1, 1, -2 -> 0, 1, 2, 3; protobuf sint32/sint64) and `signed` is \
                      signed LEB128 (DWARF, WebAssembly). Unsigned values go up to 2^64 - 1 (give larger ones \
                      as decimal text). `varint_decode` is the reverse.",
        args: &[VARINT_FORMAT],
        input: Kind::Any,
        output: Kind::Bytes,
        run: Runner::Sync(varint_encode),
    },
    OpDef {
        name: "varint_decode",
        category: Category::Encoding,
        description: "Decode bytes holding variable-length integers (VarInt, LEB128) into a list of integers, one \
                      per varint (ac 02 -> [300]). Formats as for `varint_encode`: `unsigned` (protobuf, \
                      LEB128), `zigzag` (protobuf sint) or `signed` (signed LEB128). A varint longer than ten \
                      bytes or cut off at the end is an error. Unsigned values above 2^63 come back as decimal \
                      text.",
        args: &[VARINT_FORMAT],
        input: Kind::Bytes,
        output: Kind::List,
        run: Runner::Sync(varint_decode),
    },
];

// ---------- integers in any radix ----------

/// The longest number `to_radix`/`from_radix` accept, in digits. Conversion
/// is quadratic in the length, so this bounds the work on hostile input.
const MAX_DIGITS: usize = 10_000;

fn radix_arg(a: &Args, allow_auto: bool) -> Result<u32> {
    let r = a.int("radix");
    if (2..=36).contains(&r) || (allow_auto && r == 0) {
        Ok(r as u32)
    } else {
        Err(Error::Arg(format!("radix must be from 2 to 36{}, got {r}", if allow_auto { " (or 0)" } else { "" })))
    }
}

/// A magnitude as big-endian base-2^32 limbs, with no leading zero limbs.
type Big = Vec<u32>;

/// `n = n * mul + add`.
fn mul_add(n: &mut Big, mul: u32, add: u32) {
    let mut carry = u64::from(add);
    for limb in n.iter_mut().rev() {
        let cur = u64::from(*limb) * u64::from(mul) + carry;
        *limb = cur as u32;
        carry = cur >> 32;
    }
    if carry > 0 {
        n.insert(0, carry as u32);
    }
}

/// `n /= div`, returning the remainder.
fn div_rem(n: &mut Big, div: u32) -> u32 {
    let mut rem = 0u64;
    for limb in n.iter_mut() {
        let cur = rem << 32 | u64::from(*limb);
        *limb = (cur / u64::from(div)) as u32;
        rem = cur % u64::from(div);
    }
    let zeros = n.iter().take_while(|&&l| l == 0).count();
    n.drain(..zeros);
    rem as u32
}

/// Parse digits in `radix` (spaces and `_` ignored) into a magnitude.
fn parse_big(digits: &str, radix: u32) -> Result<Big> {
    let mut n = Big::new();
    let mut any = false;
    for c in digits.chars() {
        if c == '_' || c.is_whitespace() {
            continue;
        }
        let d = c.to_digit(radix).ok_or_else(|| Error::op(format!("{c:?} is not a digit in radix {radix}")))?;
        mul_add(&mut n, radix, d);
        any = true;
    }
    if !any {
        return Err(Error::op("no digits"));
    }
    Ok(n)
}

fn format_big(mut n: Big, radix: u32, upper: bool) -> String {
    if n.is_empty() {
        return "0".into();
    }
    let mut out = Vec::new();
    while !n.is_empty() {
        let d = char::from_digit(div_rem(&mut n, radix), radix).expect("digit below radix");
        out.push(if upper { d.to_ascii_uppercase() } else { d });
    }
    out.iter().rev().collect()
}

/// A signed magnitude as a value: an integer if it fits, else decimal text.
fn big_value(neg: bool, n: Big) -> Value {
    let small = match n.len() {
        0 => Some(0u64),
        1 => Some(u64::from(n[0])),
        2 => Some(u64::from(n[0]) << 32 | u64::from(n[1])),
        _ => None,
    };
    let fits = small.and_then(|m| if neg { 0i64.checked_sub_unsigned(m) } else { i64::try_from(m).ok() });
    match fits {
        Some(i) => Value::Int(i),
        None => Value::Text(format!("{}{}", if neg { "-" } else { "" }, format_big(n, 10, false))),
    }
}

fn to_radix(v: Value, a: &Args) -> Result<Value> {
    let radix = radix_arg(a, false)?;
    let upper = a.bool("uppercase");
    let (neg, n) = match v {
        Value::Int(i) => {
            let m = i.unsigned_abs();
            let n: Big = [(m >> 32) as u32, m as u32].into_iter().skip_while(|&l| l == 0).collect();
            (i < 0, n)
        }
        Value::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => {
            return to_radix(Value::Int(f as i64), a);
        }
        Value::Float(f) => return Err(Error::Type(format!("expected an integer, got {f}"))),
        other => {
            let s = other.into_text()?;
            let s = s.trim();
            let (neg, digits) = split_sign(s);
            if digits.len() > MAX_DIGITS {
                return Err(Error::op(format!("more than {MAX_DIGITS} digits")));
            }
            let n = parse_big(digits, 10).map_err(|e| Error::Type(format!("expected an integer: {e}")))?;
            (neg, n)
        }
    };
    let digits = format_big(n.clone(), radix, upper);
    Ok(Value::Text(if neg && !n.is_empty() { format!("-{digits}") } else { digits }))
}

fn split_sign(s: &str) -> (bool, &str) {
    match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    }
}

fn from_radix(v: Value, a: &Args) -> Result<Value> {
    let mut radix = radix_arg(a, true)?;
    let text = v.into_text()?;
    let (neg, rest) = split_sign(text.trim());
    let rest = rest.trim_start();
    let prefix = rest.get(..2).map(str::to_ascii_lowercase);
    let prefixed = match prefix.as_deref() {
        Some("0x") => Some(16),
        Some("0o") => Some(8),
        Some("0b") => Some(2),
        _ => None,
    };
    let digits = match (radix, prefixed) {
        (0, Some(r)) => {
            radix = r;
            &rest[2..]
        }
        (0, None) => {
            radix = 10;
            rest
        }
        // "0b1" in radix 16 is a number, not a prefix.
        (r, Some(p)) if r == p => &rest[2..],
        _ => rest,
    };
    if digits.len() > MAX_DIGITS {
        return Err(Error::op(format!("more than {MAX_DIGITS} digits")));
    }
    Ok(big_value(neg, parse_big(digits, radix)?))
}

// ---------- pack / unpack ----------

#[derive(Clone, Copy, PartialEq)]
enum Count {
    N(usize),
    Rest,
}

#[derive(Clone, Copy)]
struct Code {
    code: u8,
    count: Count,
}

impl Code {
    /// Size in bytes of one item (for `s`, of the whole string).
    fn size(self) -> usize {
        match self.code {
            b'x' | b'b' | b'B' | b'?' | b's' => 1,
            b'h' | b'H' | b'e' => 2,
            b'i' | b'I' | b'l' | b'L' | b'f' => 4,
            _ => 8,
        }
    }
}

/// The longest fixed size a format may describe, so `pack("1000000000x")`
/// can't ask for gigabytes.
const MAX_PACKED: usize = 64 << 20;

/// Parse a format into its byte order (true = little-endian) and codes.
fn parse_format(f: &str) -> Result<(bool, Vec<Code>)> {
    let bad = |m: String| Error::Arg(format!("format {f:?}: {m}"));
    let f2 = f.trim();
    let (little, body) = match f2.as_bytes().first() {
        Some(b'<') => (true, &f2[1..]),
        Some(b'>' | b'!') => (false, &f2[1..]),
        Some(b'@' | b'=') => {
            return Err(bad("native byte order (`@`, `=`) isn't supported; use `<` or `>`".into()));
        }
        _ => (false, f2),
    };
    let mut codes = Vec::new();
    let mut total = 0usize;
    let mut chars = body.bytes().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_whitespace() {
            continue;
        }
        let count = if c == b'*' {
            Count::Rest
        } else if c.is_ascii_digit() {
            let mut n = usize::from(c - b'0');
            while let Some(d) = chars.peek().copied().filter(u8::is_ascii_digit) {
                chars.next();
                n = n
                    .checked_mul(10)
                    .and_then(|n| n.checked_add(usize::from(d - b'0')))
                    .ok_or_else(|| bad("count too large".into()))?;
            }
            Count::N(n)
        } else {
            Count::N(1)
        };
        let code = if c == b'*' || c.is_ascii_digit() {
            chars.next().ok_or_else(|| bad("a count must be followed by a code".into()))?
        } else {
            c
        };
        if !b"xbBhHiIlLqQefd?s".contains(&code) {
            return Err(bad(format!("unknown code {:?}", char::from(code))));
        }
        let code = Code { code, count };
        if let Count::N(n) = count {
            total = n.checked_mul(code.size()).and_then(|s| total.checked_add(s)).unwrap_or(usize::MAX);
            if total > MAX_PACKED {
                return Err(bad(format!("describes more than {} MB", MAX_PACKED >> 20)));
            }
        } else if chars.clone().any(|c| !c.is_ascii_whitespace()) {
            return Err(bad("`*` is only allowed on the last code".into()));
        }
        codes.push(code);
    }
    Ok((little, codes))
}

/// An integer argument for an integer code, as i128 so every 64-bit value fits.
fn int_of(v: &Value) -> Result<i128> {
    match v {
        Value::Int(i) => Ok(i128::from(*i)),
        Value::Bool(b) => Ok(i128::from(*b)),
        Value::Text(s) => s.trim().parse().map_err(|_| Error::Type(format!("expected an integer, got {s:?}"))),
        other => other.as_i64().map(i128::from),
    }
}

fn int_range(code: u8) -> (i128, i128, usize) {
    match code {
        b'b' => (i8::MIN.into(), i8::MAX.into(), 1),
        b'B' => (0, u8::MAX.into(), 1),
        b'h' => (i16::MIN.into(), i16::MAX.into(), 2),
        b'H' => (0, u16::MAX.into(), 2),
        b'i' | b'l' => (i32::MIN.into(), i32::MAX.into(), 4),
        b'I' | b'L' => (0, u32::MAX.into(), 4),
        b'q' => (i64::MIN.into(), i64::MAX.into(), 8),
        _ => (0, u64::MAX.into(), 8),
    }
}

/// An f64 as IEEE 754 half precision, rounding to nearest even, as Python's
/// `struct.pack('e')` does. `None` if a finite value is too large.
fn f64_to_half(x: f64) -> Option<u16> {
    let sign = if x.is_sign_negative() { 0x8000u16 } else { 0 };
    if x.is_nan() {
        return Some(sign | 0x7e00);
    }
    let a = x.abs();
    if a.is_infinite() {
        return Some(sign | 0x7c00);
    }
    if a < 2f64.powi(-14) {
        // Subnormal (or zero): units of 2^-24. Rounding up to 1024 gives the
        // smallest normal number, whose bits are the same.
        return Some(sign | (a * 2f64.powi(24)).round_ties_even() as u16);
    }
    let mut e = a.log2().floor() as i32;
    // log2 can be off by one near powers of two.
    if 2f64.powi(e) > a {
        e -= 1;
    } else if 2f64.powi(e + 1) <= a {
        e += 1;
    }
    let mut m = (a / 2f64.powi(e) * 1024.0).round_ties_even() as u32;
    if m == 2048 {
        m = 1024;
        e += 1;
    }
    if e > 15 {
        return None;
    }
    Some(sign | ((e + 15) as u16) << 10 | (m - 1024) as u16)
}

fn half_to_f64(h: u16) -> f64 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from(h >> 10 & 0x1f);
    let mant = f64::from(h & 0x3ff);
    sign * match exp {
        0 => mant * 2f64.powi(-24),
        31 if mant == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        _ => (1.0 + mant / 1024.0) * 2f64.powi(exp - 15),
    }
}

fn put(out: &mut Vec<u8>, little: bool, be: &[u8]) {
    if little {
        out.extend(be.iter().rev());
    } else {
        out.extend_from_slice(be);
    }
}

fn pack_one(out: &mut Vec<u8>, little: bool, code: u8, v: &Value) -> Result<()> {
    match code {
        b'?' => out.push(u8::from(v.truthy())),
        b'e' => {
            let x = v.as_f64()?;
            let h = f64_to_half(x).ok_or_else(|| Error::op(format!("{x} is too large for a 16-bit float")))?;
            put(out, little, &h.to_be_bytes());
        }
        b'f' => {
            let x = v.as_f64()?;
            let f = x as f32;
            if x.is_finite() && f.is_infinite() {
                return Err(Error::op(format!("{x} is too large for a 32-bit float")));
            }
            put(out, little, &f.to_be_bytes());
        }
        b'd' => put(out, little, &v.as_f64()?.to_be_bytes()),
        _ => {
            let n = int_of(v)?;
            let (min, max, size) = int_range(code);
            if n < min || n > max {
                return Err(Error::op(format!("{n} doesn't fit format code {:?} ({min} to {max})", char::from(code))));
            }
            put(out, little, &n.to_be_bytes()[16 - size..]);
        }
    }
    Ok(())
}

fn pack(v: Value, a: &Args) -> Result<Value> {
    let (little, codes) = parse_format(a.str("format"))?;
    let wanted = codes
        .iter()
        .filter(|c| c.code != b'x')
        .map(|c| {
            if c.code == b's' {
                1
            } else {
                match c.count {
                    Count::N(n) => n,
                    Count::Rest => 0,
                }
            }
        })
        .sum::<usize>();
    let rest = codes.last().is_some_and(|c| c.count == Count::Rest && c.code != b's');
    let values = match v {
        Value::List(l) => l,
        other if wanted == 1 || rest || codes.last().is_some_and(|c| c.code == b's') => vec![other],
        other => {
            return Err(Error::Type(format!("the format packs {wanted} values; got one {}", other.kind())));
        }
    };
    if (!rest && values.len() != wanted) || (rest && values.len() < wanted) {
        return Err(Error::op(format!(
            "the format packs {}{wanted} values; got {}",
            if rest { "at least " } else { "" },
            values.len()
        )));
    }
    let mut out = Vec::new();
    let mut it = values.into_iter();
    for c in codes {
        match (c.code, c.count) {
            (b'x', Count::N(n)) => out.resize(out.len() + n, 0),
            (b'x', Count::Rest) => {}
            (b's', count) => {
                let b = it.next().expect("counted").into_bytes();
                match count {
                    Count::N(n) => {
                        let start = out.len();
                        out.extend_from_slice(&b[..b.len().min(n)]);
                        out.resize(start + n, 0);
                    }
                    Count::Rest => out.extend_from_slice(&b),
                }
            }
            (code, Count::N(n)) => {
                for v in it.by_ref().take(n) {
                    pack_one(&mut out, little, code, &v)?;
                }
            }
            (code, Count::Rest) => {
                for v in it.by_ref() {
                    pack_one(&mut out, little, code, &v)?;
                }
            }
        }
    }
    Ok(Value::Bytes(out))
}

fn unpack_one(b: &[u8], little: bool, code: u8) -> Value {
    let mut be = [0u8; 8];
    let n = b.len();
    if little {
        for (i, x) in b.iter().rev().enumerate() {
            be[8 - n + i] = *x;
        }
    } else {
        be[8 - n..].copy_from_slice(b);
    }
    let u = u64::from_be_bytes(be);
    match code {
        b'?' => Value::Bool(u != 0),
        b'e' => Value::Float(half_to_f64(u as u16)),
        b'f' => Value::Float(f64::from(f32::from_bits(u as u32))),
        b'd' => Value::Float(f64::from_bits(u)),
        b'b' => Value::Int(i64::from(u as u8 as i8)),
        b'h' => Value::Int(i64::from(u as u16 as i16)),
        b'i' | b'l' => Value::Int(i64::from(u as u32 as i32)),
        b'q' => Value::Int(u as i64),
        _ => i64::try_from(u).map_or_else(|_| Value::Text(u.to_string()), Value::Int),
    }
}

fn unpack(v: Value, a: &Args) -> Result<Value> {
    let (little, codes) = parse_format(a.str("format"))?;
    let b = v.into_bytes();
    let fixed: usize = codes
        .iter()
        .map(|c| match c.count {
            Count::N(n) => n * c.size(),
            Count::Rest => 0,
        })
        .sum();
    let rest = codes.last().is_some_and(|c| c.count == Count::Rest);
    let short =
        || Error::op(format!("the format needs {}{fixed} bytes; got {}", if rest { "at least " } else { "" }, b.len()));
    if b.len() < fixed || (!rest && b.len() != fixed) {
        return Err(short());
    }
    let mut out = Vec::new();
    let mut pos = 0;
    for c in codes {
        let (n, size) = match (c.code, c.count) {
            (b's', Count::N(n)) => (1, n),
            (b's', Count::Rest) => (1, b.len() - pos),
            (_, Count::N(n)) => (n, c.size()),
            (_, Count::Rest) => {
                let left = b.len() - pos;
                if !left.is_multiple_of(c.size()) {
                    return Err(Error::op(format!(
                        "{left} bytes left, which isn't a whole number of {}-byte items",
                        c.size()
                    )));
                }
                (left / c.size(), c.size())
            }
        };
        for _ in 0..n {
            let item = &b[pos..pos + size];
            pos += size;
            match c.code {
                b'x' => {}
                b's' => out.push(Value::Bytes(item.to_vec())),
                code => out.push(unpack_one(item, little, code)),
            }
        }
    }
    Ok(Value::List(out))
}

// ---------- varints ----------

fn varint_encode(v: Value, a: &Args) -> Result<Value> {
    let items = match v {
        Value::List(l) => l,
        other => vec![other],
    };
    let format = a.str("format");
    let mut out = Vec::new();
    for item in &items {
        let n = int_of(item)?;
        match format {
            "signed" => {
                let mut x = i64::try_from(n).map_err(|_| Error::op(format!("{n} doesn't fit in 64 bits")))?;
                loop {
                    let byte = (x & 0x7f) as u8;
                    x >>= 7;
                    let done = (x == 0 && byte & 0x40 == 0) || (x == -1 && byte & 0x40 != 0);
                    out.push(if done { byte } else { byte | 0x80 });
                    if done {
                        break;
                    }
                }
            }
            _ => {
                let mut x = if format == "zigzag" {
                    let i = i64::try_from(n).map_err(|_| Error::op(format!("{n} doesn't fit in 64 bits")))?;
                    ((i << 1) ^ (i >> 63)) as u64
                } else {
                    u64::try_from(n).map_err(|_| Error::op(format!("{n} isn't from 0 to 2^64 - 1")))?
                };
                while x >= 0x80 {
                    out.push(x as u8 | 0x80);
                    x >>= 7;
                }
                out.push(x as u8);
            }
        }
    }
    Ok(Value::Bytes(out))
}

fn varint_decode(v: Value, a: &Args) -> Result<Value> {
    let b = v.into_bytes();
    let format = a.str("format");
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < b.len() {
        let start = pos;
        let mut x = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = *b.get(pos).ok_or_else(|| Error::op(format!("the varint at byte {start} is cut off")))?;
            pos += 1;
            if shift == 63 && byte > 1 && !(format == "signed" && byte == 0x7f) {
                return Err(Error::op(format!("the varint at byte {start} doesn't fit in 64 bits")));
            }
            if shift > 63 {
                return Err(Error::op(format!("the varint at byte {start} is longer than ten bytes")));
            }
            x |= u64::from(byte & 0x7f) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                if format == "signed" && shift < 64 && byte & 0x40 != 0 {
                    x |= u64::MAX << shift;
                }
                break;
            }
        }
        out.push(match format {
            "signed" => Value::Int(x as i64),
            "zigzag" => Value::Int((x >> 1) as i64 ^ -((x & 1) as i64)),
            _ => i64::try_from(x).map_or_else(|_| Value::Text(x.to_string()), Value::Int),
        });
    }
    Ok(Value::List(out))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use super::*;

    fn hex(s: &str) -> Value {
        Value::Bytes(data_encoding::HEXLOWER.decode(s.as_bytes()).unwrap())
    }

    fn fmt(f: &str) -> Vec<(&'static str, Value)> {
        vec![("format", Value::Text(f.into()))]
    }

    fn radix(r: i64) -> Vec<(&'static str, Value)> {
        vec![("radix", Value::Int(r))]
    }

    #[test]
    fn radix_conversion() {
        assert_eq!(op("to_radix", Value::Int(255), &radix(16)), Value::Text("ff".into()));
        assert_eq!(op("to_radix", Value::Int(255), &radix(2)), Value::Text("11111111".into()));
        assert_eq!(op("to_radix", Value::Int(-255), &radix(36)), Value::Text("-73".into()));
        assert_eq!(op("to_radix", Value::Int(0), &radix(7)), Value::Text("0".into()));
        assert_eq!(op("to_radix", Value::Int(i64::MIN), &radix(16)), Value::Text("-8000000000000000".into()));
        let up = [("radix", Value::Int(16)), ("uppercase", Value::Bool(true))];
        assert_eq!(op("to_radix", Value::Int(48879), &up), Value::Text("BEEF".into()));
        // Beyond 64 bits, from decimal text (checked with Python's hex()).
        assert_eq!(op("to_radix", "18446744073709551616", &radix(16)), Value::Text("10000000000000000".into()));
        assert_eq!(
            op("to_radix", "-340282366920938463463374607431768211455", &radix(16)),
            Value::Text("-ffffffffffffffffffffffffffffffff".into())
        );
        assert!(try_op("to_radix", Value::Int(1), &radix(37)).is_err());
        assert!(try_op("to_radix", Value::Float(1.5), &radix(2)).is_err());
        assert!(try_op("to_radix", "12a", &radix(2)).is_err());

        assert_eq!(op("from_radix", "ff", &radix(16)), Value::Int(255));
        assert_eq!(op("from_radix", "0xFF", &radix(16)), Value::Int(255));
        assert_eq!(op("from_radix", " -1010_1010 ", &radix(2)), Value::Int(-170));
        assert_eq!(op("from_radix", "0b101", &radix(16)), Value::Int(0xb101));
        assert_eq!(op("from_radix", "zz", &radix(36)), Value::Int(1295));
        assert_eq!(op("from_radix", "0o777", &radix(0)), Value::Int(511));
        assert_eq!(op("from_radix", "0x10", &radix(0)), Value::Int(16));
        assert_eq!(op("from_radix", "123", &radix(0)), Value::Int(123));
        assert_eq!(op("from_radix", "7fffffffffffffff", &radix(16)), Value::Int(i64::MAX));
        assert_eq!(op("from_radix", "-8000000000000000", &radix(16)), Value::Int(i64::MIN));
        assert_eq!(op("from_radix", "8000000000000000", &radix(16)), Value::Text("9223372036854775808".into()));
        // int('ff'*32, 16) in Python.
        assert_eq!(
            op("from_radix", "ff".repeat(32), &radix(16)),
            Value::Text("115792089237316195423570985008687907853269984665640564039457584007913129639935".into())
        );
        assert!(try_op("from_radix", "fg", &radix(16)).is_err());
        assert!(try_op("from_radix", "", &radix(16)).is_err());
        assert!(try_op("from_radix", "0x", &radix(0)).is_err());
        assert!(try_op("from_radix", "1".repeat(MAX_DIGITS + 1), &radix(2)).is_err());
        // Round trip in every radix.
        for r in 2..=36 {
            let t = op("to_radix", Value::Int(-123_456_789_012), &radix(r));
            assert_eq!(op("from_radix", t, &radix(r)), Value::Int(-123_456_789_012), "radix {r}");
        }
    }

    // Expected bytes from Python 3's struct.pack with the same format.
    #[test]
    fn pack_matches_python() {
        let list = |vs: Vec<Value>| Value::List(vs);
        let cases: Vec<(&str, Value, &str)> = vec![
            (">HHf", list(vec![Value::Int(1), Value::Int(2), Value::Float(2.5)]), "0001000240200000"),
            ("<HHf", list(vec![Value::Int(1), Value::Int(2), Value::Float(2.5)]), "0100020000002040"),
            ("<d", Value::Float(1.1), "9a9999999999f13f"),
            (">e", Value::Float(1.0 / 3.0), "3555"),
            ("<3e", list(vec![Value::Float(65504.0), Value::Float(6e-8), Value::Float(-0.0)]), "ff7b01000080"),
            ("<e", Value::Float(65519.0), "ff7b"),
            (">e", Value::Float(f64::INFINITY), "7c00"),
            (">e", Value::Float(1e-5), "00a8"),
            (">e", Value::Float(6.1e-5), "03ff"),
            (
                ">bBhHiIqQ",
                list(vec![
                    Value::Int(-1),
                    Value::Int(255),
                    Value::Int(-2),
                    Value::Int(65535),
                    Value::Int(-3),
                    Value::Int(4_294_967_295),
                    Value::Int(-4),
                    Value::Text("18446744073709551615".into()),
                ]),
                "ffff fffe ffff fffffffd ffffffff fffffffffffffffc ffffffffffffffff",
            ),
            ("!lL", list(vec![Value::Int(-5), Value::Int(5)]), "fffffffb00000005"),
            ("?x?", list(vec![Value::Bool(true), Value::Int(0)]), "010000"),
            ("4s", Value::Text("ab".into()), "61620000"),
            ("2s", Value::Text("abc".into()), "6162"),
            ("s", Value::Text("abc".into()), "61"),
            (">H*s", list(vec![Value::Int(3), Value::Text("xyz".into())]), "0003 78797a"),
            ("<*f", list(vec![Value::Float(1.0), Value::Float(-2.0)]), "0000803f000000c0"),
            ("<*f", Value::Float(1.0), "0000803f"),
            ("> h 2x h", list(vec![Value::Int(1), Value::Int(2)]), "000100000002"),
        ];
        for (f, input, want) in cases {
            assert_eq!(op("pack", input, &fmt(f)), hex(&want.replace(' ', "")), "pack({f:?})");
        }
        assert!(try_op("pack", Value::Int(256), &fmt("B")).is_err());
        assert!(try_op("pack", Value::Int(-1), &fmt("Q")).is_err());
        assert!(try_op("pack", Value::Float(65520.0), &fmt("e")).is_err());
        assert!(try_op("pack", Value::Float(1e39), &fmt("f")).is_err());
        assert!(try_op("pack", Value::List(vec![Value::Int(1)]), &fmt("HH")).is_err());
        assert!(try_op("pack", Value::Int(1), &fmt("HH")).is_err());
        assert!(try_op("pack", Value::Int(1), &fmt("=H")).is_err());
        assert!(try_op("pack", Value::Int(1), &fmt("*HH")).is_err());
        assert!(try_op("pack", Value::Int(1), &fmt("Z")).is_err());
        assert!(try_op("pack", Value::Int(1), &fmt("999999999999x")).is_err());
    }

    #[test]
    fn unpack_matches_python() {
        let l = |vs: Vec<Value>| Value::List(vs);
        assert_eq!(
            op("unpack", hex("0001000240200000"), &fmt(">HHf")),
            l(vec![Value::Int(1), Value::Int(2), Value::Float(2.5)])
        );
        assert_eq!(op("unpack", hex("9a9999999999f13f"), &fmt("<d")), l(vec![Value::Float(1.1)]));
        assert_eq!(
            op("unpack", hex("ff7b01000080"), &fmt("<3e")),
            l(vec![Value::Float(65504.0), Value::Float(5.960464477539063e-08), Value::Float(-0.0)])
        );
        assert_eq!(op("unpack", hex("3555"), &fmt(">e")), l(vec![Value::Float(0.333251953125)]));
        assert_eq!(op("unpack", hex("cdcc8c3f"), &fmt("<f")), l(vec![Value::Float(1.100000023841858)]));
        assert_eq!(
            op(
                "unpack",
                hex("ffff fffe ffff fffffffd ffffffff fffffffffffffffc ffffffffffffffff".replace(' ', "").as_str()),
                &fmt(">bBhHiIqQ")
            ),
            l(vec![
                Value::Int(-1),
                Value::Int(255),
                Value::Int(-2),
                Value::Int(65535),
                Value::Int(-3),
                Value::Int(4_294_967_295),
                Value::Int(-4),
                Value::Text("18446744073709551615".into()),
            ])
        );
        assert_eq!(
            op("unpack", hex("0003 78797a".replace(' ', "").as_str()), &fmt(">H*s")),
            l(vec![Value::Int(3), Value::Bytes(b"xyz".to_vec())])
        );
        assert_eq!(op("unpack", hex("0000803f000000c0"), &fmt("<*f")), l(vec![Value::Float(1.0), Value::Float(-2.0)]));
        assert_eq!(op("unpack", hex("010200"), &fmt("?x?")), l(vec![Value::Bool(true), Value::Bool(false)]));
        assert_eq!(op("unpack", hex(""), &fmt("<*f")), l(vec![]));
        let nan = op("unpack", hex("7e00"), &fmt(">e"));
        assert!(matches!(nan, Value::List(ref v) if matches!(v[0], Value::Float(f) if f.is_nan())));
        assert!(try_op("unpack", hex("0001"), &fmt(">I")).is_err());
        assert!(try_op("unpack", hex("0001000000"), &fmt(">I")).is_err());
        assert!(try_op("unpack", hex("00010000"), &fmt("<*d")).is_err());
    }

    #[test]
    fn half_floats_round_trip() {
        // Every finite half value survives unpack then pack.
        for h in 0u16..=0xffff {
            if h & 0x7c00 == 0x7c00 {
                continue;
            }
            assert_eq!(f64_to_half(half_to_f64(h)), Some(h), "{h:04x}");
        }
    }

    // Vectors from the protobuf encoding guide, LEB128 on Wikipedia and
    // DWARF 5 section 7.6.
    #[test]
    fn varints() {
        let f = |s: &str| vec![("format", Value::Text(s.into()))];
        let ints = |v: &[i64]| Value::List(v.iter().map(|&i| Value::Int(i)).collect());
        assert_eq!(op("varint_encode", Value::Int(300), &f("unsigned")), hex("ac02"));
        assert_eq!(op("varint_encode", Value::Int(624_485), &f("unsigned")), hex("e58e26"));
        assert_eq!(op("varint_encode", "18446744073709551615", &f("unsigned")), hex("ffffffffffffffffff01"));
        assert_eq!(
            op("varint_encode", ints(&[0, -1, 1, -2, 2_147_483_647, -2_147_483_648]), &f("zigzag")),
            hex("00010203feffffff0fffffffff0f")
        );
        assert_eq!(
            op("varint_encode", ints(&[2, -2, 127, -127, 128, -128, 129, -129, -123_456]), &f("signed")),
            hex("027eff00817f8001807f8101ff7ec0bb78")
        );
        assert!(try_op("varint_encode", Value::Int(-1), &f("unsigned")).is_err());

        assert_eq!(op("varint_decode", hex("ac02e58e26"), &f("unsigned")), ints(&[300, 624_485]));
        assert_eq!(
            op("varint_decode", hex("ffffffffffffffffff01"), &f("unsigned")),
            Value::List(vec![Value::Text("18446744073709551615".into())])
        );
        assert_eq!(
            op("varint_decode", hex("00010203feffffff0fffffffff0f"), &f("zigzag")),
            ints(&[0, -1, 1, -2, 2_147_483_647, -2_147_483_648])
        );
        assert_eq!(
            op("varint_decode", hex("027eff00817f8001807f8101ff7ec0bb78"), &f("signed")),
            ints(&[2, -2, 127, -127, 128, -128, 129, -129, -123_456])
        );
        for x in [i64::MIN, i64::MAX, -1, 0] {
            for format in ["signed", "zigzag"] {
                let e = op("varint_encode", Value::Int(x), &f(format));
                assert_eq!(op("varint_decode", e, &f(format)), ints(&[x]), "{format} {x}");
            }
        }
        assert!(try_op("varint_decode", hex("ac"), &f("unsigned")).is_err());
        assert!(try_op("varint_decode", hex("ffffffffffffffffff02"), &f("unsigned")).is_err());
        assert!(try_op("varint_decode", hex("ffffffffffffffffffff01"), &f("unsigned")).is_err());
    }
}
