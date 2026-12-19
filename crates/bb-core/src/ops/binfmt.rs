//! Binary data formats: CBOR (RFC 8949) and MessagePack.
//!
//! Both are written by hand: they are small, and the web app's size matters
//! more than saving a few hundred lines.

use std::collections::BTreeMap;

use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "cbor_decode",
        category: Category::Data,
        description: "Decode CBOR (RFC 8949) into values: integers, floats, text, bytes, lists, maps, booleans and null \
                      (undefined becomes null too). Map keys that aren't text become text (`1` -> \"1\"). Integers \
                      beyond 64 bits (and bignum tags 2 and 3 that don't fit) become decimal text. The self-describe \
                      tag and date tags 0 and 1 are dropped, keeping the value; other tags become {tag, value}. \
                      With `sequence`, reads a CBOR sequence (RFC 8742) into a list.",
        args: &[ArgSpec::bool("sequence", false, "Read every item of a CBOR sequence into a list")],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(cbor_decode),
    },
    OpDef {
        name: "cbor_encode",
        category: Category::Data,
        description: "Encode a value as CBOR, using the shortest form for each integer and float (RFC 8949 \
                      preferred serialization). Text stays a text string, so use `json_parse` first to encode JSON.",
        args: &[],
        input: Kind::Any,
        output: Kind::Bytes,
        run: Runner::Sync(cbor_encode),
    },
    OpDef {
        name: "msgpack_decode",
        category: Category::Data,
        description: "Decode MessagePack into values. Map keys that aren't text become text (`1` -> \"1\"); \
                      unsigned integers beyond 2^63 become decimal text. Extension types become {ext, data}, \
                      except timestamps (type -1), which become seconds since the Unix epoch.",
        args: &[ArgSpec::bool("sequence", false, "Read every object of a stream of objects into a list")],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(msgpack_decode),
    },
    OpDef {
        name: "msgpack_encode",
        category: Category::Data,
        description: "Encode a value as MessagePack, using the shortest form for each integer; floats are written as \
                      64-bit. Text stays a string (str), bytes become bin, so use `json_parse` first to encode JSON.",
        args: &[],
        input: Kind::Any,
        output: Kind::Bytes,
        run: Runner::Sync(msgpack_encode),
    },
];

/// How deeply lists and maps may nest, so hostile input can't overflow the stack.
const MAX_DEPTH: usize = 256;

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self {
        Reader { b, pos: 0, depth: 0 }
    }

    fn done(&self) -> bool {
        self.pos >= self.b.len()
    }

    fn take(&mut self, n: u64) -> Result<&'a [u8], String> {
        let left = self.b.len() - self.pos;
        if n > left as u64 {
            return Err(format!("truncated at byte {}: needs {n} more bytes, {left} left", self.pos));
        }
        let s = &self.b[self.pos..self.pos + n as usize];
        self.pos += n as usize;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn uint(&mut self, bytes: u64) -> Result<u64, String> {
        Ok(self.take(bytes)?.iter().fold(0u64, |acc, &b| acc << 8 | u64::from(b)))
    }

    /// Capacity to reserve for `n` items: never more than the bytes left,
    /// since each item takes at least one.
    fn cap(&self, n: u64) -> usize {
        n.min((self.b.len() - self.pos) as u64) as usize
    }

    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH { Err(format!("nested more than {MAX_DEPTH} deep")) } else { Ok(()) }
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }
}

/// An unsigned integer as a value: an integer when it fits, else decimal text.
fn uint_value(n: u64) -> Value {
    i64::try_from(n).map_or_else(|_| Value::Text(n.to_string()), Value::Int)
}

/// A big-endian unsigned integer of any length, in decimal.
fn big_decimal(be: &[u8]) -> String {
    let mut digits: Vec<u8> = be.iter().copied().skip_while(|&b| b == 0).collect();
    if digits.is_empty() {
        return "0".into();
    }
    let mut out = Vec::new();
    while !digits.is_empty() {
        let mut rem = 0u32;
        for d in digits.iter_mut() {
            let cur = rem << 8 | u32::from(*d);
            *d = (cur / 10) as u8;
            rem = cur % 10;
        }
        out.push(b'0' + rem as u8);
        let zeros = digits.iter().take_while(|&&b| b == 0).count();
        digits.drain(..zeros);
    }
    out.reverse();
    String::from_utf8(out).expect("digits")
}

/// `-1 - n` for a big-endian `n`, in decimal.
fn big_negative_decimal(be: &[u8]) -> String {
    // -1 - n = -(n + 1)
    let mut n = be.to_vec();
    let mut carry = true;
    for b in n.iter_mut().rev() {
        if !carry {
            break;
        }
        let (v, c) = b.overflowing_add(1);
        *b = v;
        carry = c;
    }
    if carry {
        n.insert(0, 1);
    }
    format!("-{}", big_decimal(&n))
}

/// A map key as text: text as it is, integers in decimal, anything else as JSON.
fn key_text(k: Value) -> String {
    match k {
        Value::Text(s) => s,
        Value::Int(i) => i.to_string(),
        other => other.to_json().to_string(),
    }
}

fn half_to_f64(h: u16) -> f64 {
    let exp = (h >> 10) & 0x1f;
    let mant = f64::from(h & 0x3ff);
    let v = match exp {
        0 => mant * 2f64.powi(-24),
        31 if mant == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        e => (1024.0 + mant) * 2f64.powi(i32::from(e) - 25),
    };
    if h & 0x8000 != 0 { -v } else { v }
}

/// `x` as a half-precision float, if that's exact.
fn f64_to_half(x: f64) -> Option<u16> {
    if x.is_nan() {
        return Some(0x7e00);
    }
    let sign: u16 = if x.is_sign_negative() { 0x8000 } else { 0 };
    let a = x.abs();
    if a == 0.0 {
        return Some(sign);
    }
    if a.is_infinite() {
        return Some(sign | 0x7c00);
    }
    // Try every encoding of the right magnitude: subnormals, then normals.
    let e = a.log2().floor() as i32;
    let h = if e < -14 {
        let m = a / 2f64.powi(-24);
        if m.fract() != 0.0 || m >= 1024.0 {
            return None;
        }
        m as u16
    } else if e <= 15 {
        let m = a / 2f64.powi(e - 10) - 1024.0;
        if m.fract() != 0.0 || !(0.0..1024.0).contains(&m) {
            return None;
        }
        ((e + 15) as u16) << 10 | m as u16
    } else {
        return None;
    };
    (half_to_f64(h) == a).then_some(sign | h)
}

// ---- CBOR ----

fn cbor_item(r: &mut Reader) -> Result<Value, String> {
    let start = r.pos;
    let ib = r.u8()?;
    let (major, ai) = (ib >> 5, ib & 0x1f);
    let arg = match ai {
        0..=23 => Some(u64::from(ai)),
        24 => Some(r.uint(1)?),
        25 => Some(r.uint(2)?),
        26 => Some(r.uint(4)?),
        27 => Some(r.uint(8)?),
        31 if matches!(major, 2..=5) => None,
        31 if major == 7 => return Err(format!("unexpected break at byte {start}")),
        _ => return Err(format!("invalid initial byte {ib:#04x} at byte {start}")),
    };
    Ok(match (major, arg) {
        (0, Some(n)) => uint_value(n),
        (1, Some(n)) => {
            i64::try_from(n).map_or_else(|_| Value::Text(format!("-{}", u128::from(n) + 1)), |n| Value::Int(-1 - n))
        }
        (2, Some(n)) => Value::Bytes(r.take(n)?.to_vec()),
        (3, Some(n)) => Value::Text(utf8(r.take(n)?, start)?),
        (2 | 3, None) => {
            let mut buf = Vec::new();
            loop {
                let at = r.pos;
                let b = r.u8()?;
                if b == 0xff {
                    break;
                }
                if b >> 5 != major || b & 0x1f == 31 {
                    return Err(format!("bad chunk in an indefinite-length string at byte {at}"));
                }
                r.pos = at;
                match cbor_item(r)? {
                    Value::Bytes(b) => buf.extend(b),
                    Value::Text(t) => buf.extend(t.into_bytes()),
                    _ => unreachable!("a chunk of the same major type"),
                }
            }
            if major == 2 { Value::Bytes(buf) } else { Value::Text(utf8(&buf, start)?) }
        }
        (4, n) => {
            r.enter()?;
            let mut items = Vec::with_capacity(n.map_or(0, |n| r.cap(n)));
            match n {
                Some(n) => {
                    for _ in 0..n {
                        items.push(cbor_item(r)?);
                    }
                }
                None => {
                    while r.b.get(r.pos) != Some(&0xff) {
                        items.push(cbor_item(r)?);
                    }
                    r.pos += 1;
                }
            }
            r.leave();
            Value::List(items)
        }
        (5, n) => {
            r.enter()?;
            let mut m = BTreeMap::new();
            let mut i = 0;
            while n.map_or_else(|| r.b.get(r.pos) != Some(&0xff), |n| i < n) {
                let k = key_text(cbor_item(r)?);
                m.insert(k, cbor_item(r)?);
                i += 1;
            }
            if n.is_none() {
                r.pos += 1;
            }
            r.leave();
            Value::Map(m)
        }
        (6, Some(tag)) => {
            r.enter()?;
            let inner = cbor_item(r)?;
            r.leave();
            match (tag, inner) {
                (0 | 1 | 55799, v) => v,
                (2, Value::Bytes(b)) => match u64::try_from(b.len()) {
                    Ok(len) if len <= 8 => uint_value(b.iter().fold(0, |a, &x| a << 8 | u64::from(x))),
                    _ => Value::Text(big_decimal(&b)),
                },
                (3, Value::Bytes(b)) => {
                    let small = (b.len() <= 8).then(|| b.iter().fold(0u64, |a, &x| a << 8 | u64::from(x)));
                    match small.and_then(|n| i64::try_from(n).ok()) {
                        Some(n) => Value::Int(-1 - n),
                        None => Value::Text(big_negative_decimal(&b)),
                    }
                }
                (tag, v) => Value::Map(BTreeMap::from([("tag".into(), uint_value(tag)), ("value".into(), v)])),
            }
        }
        (7, Some(n)) => match (ai, n) {
            (25, h) => Value::Float(half_to_f64(h as u16)),
            (26, f) => Value::Float(f64::from(f32::from_bits(f as u32))),
            (27, f) => Value::Float(f64::from_bits(f)),
            (_, 20) => Value::Bool(false),
            (_, 21) => Value::Bool(true),
            (_, 22 | 23) => Value::Null,
            (_, n) => Value::Map(BTreeMap::from([("simple".into(), Value::Int(n as i64))])),
        },
        _ => unreachable!("every major type is handled"),
    })
}

fn utf8(b: &[u8], at: usize) -> Result<String, String> {
    String::from_utf8(b.to_vec()).map_err(|_| format!("text string at byte {at} isn't valid UTF-8"))
}

fn decode_all(v: Value, sequence: bool, format: &str, item: fn(&mut Reader) -> Result<Value, String>) -> Result<Value> {
    let bytes = v.into_bytes();
    let mut r = Reader::new(&bytes);
    let fail = |e: String| Error::op(format!("invalid {format}: {e}"));
    if sequence {
        let mut items = Vec::new();
        while !r.done() {
            items.push(item(&mut r).map_err(fail)?);
        }
        return Ok(Value::List(items));
    }
    if r.done() {
        return Err(Error::op(format!("invalid {format}: empty input")));
    }
    let out = item(&mut r).map_err(fail)?;
    if !r.done() {
        return Err(Error::op(format!(
            "invalid {format}: {} bytes left after the first item (use sequence=true to read them all)",
            bytes.len() - r.pos
        )));
    }
    Ok(out)
}

fn cbor_decode(v: Value, a: &Args) -> Result<Value> {
    decode_all(v, a.bool("sequence"), "CBOR", cbor_item)
}

fn cbor_head(out: &mut Vec<u8>, major: u8, n: u64) {
    let m = major << 5;
    match n {
        0..=23 => out.push(m | n as u8),
        24..=0xff => out.extend([m | 24, n as u8]),
        0x100..=0xffff => {
            out.push(m | 25);
            out.extend((n as u16).to_be_bytes());
        }
        0x1_0000..=0xffff_ffff => {
            out.push(m | 26);
            out.extend((n as u32).to_be_bytes());
        }
        _ => {
            out.push(m | 27);
            out.extend(n.to_be_bytes());
        }
    }
}

fn cbor_write(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Null => out.push(0xf6),
        Value::Bool(b) => out.push(if *b { 0xf5 } else { 0xf4 }),
        Value::Int(i) if *i >= 0 => cbor_head(out, 0, *i as u64),
        Value::Int(i) => cbor_head(out, 1, !(*i as u64)),
        Value::Float(f) => {
            if let Some(h) = f64_to_half(*f) {
                out.push(0xf9);
                out.extend(h.to_be_bytes());
            } else if f64::from(*f as f32) == *f {
                out.push(0xfa);
                out.extend((*f as f32).to_be_bytes());
            } else {
                out.push(0xfb);
                out.extend(f.to_be_bytes());
            }
        }
        Value::Text(s) => {
            cbor_head(out, 3, s.len() as u64);
            out.extend(s.as_bytes());
        }
        Value::Bytes(b) => {
            cbor_head(out, 2, b.len() as u64);
            out.extend(b);
        }
        Value::List(items) => {
            cbor_head(out, 4, items.len() as u64);
            items.iter().for_each(|i| cbor_write(i, out));
        }
        Value::Map(m) => {
            cbor_head(out, 5, m.len() as u64);
            for (k, v) in m {
                cbor_head(out, 3, k.len() as u64);
                out.extend(k.as_bytes());
                cbor_write(v, out);
            }
        }
    }
}

fn cbor_encode(v: Value, _: &Args) -> Result<Value> {
    let mut out = Vec::new();
    cbor_write(&v, &mut out);
    Ok(Value::Bytes(out))
}

// ---- MessagePack ----

fn msgpack_item(r: &mut Reader) -> Result<Value, String> {
    let start = r.pos;
    let b = r.u8()?;
    let int = |n: i64| Value::Int(n);
    Ok(match b {
        0x00..=0x7f => int(i64::from(b)),
        0x80..=0x8f => msgpack_map(r, u64::from(b & 0x0f))?,
        0x90..=0x9f => msgpack_list(r, u64::from(b & 0x0f))?,
        0xa0..=0xbf => Value::Text(utf8(r.take(u64::from(b & 0x1f))?, start)?),
        0xc0 => Value::Null,
        0xc2 => Value::Bool(false),
        0xc3 => Value::Bool(true),
        0xc4..=0xc6 => {
            let n = r.uint(1 << (b - 0xc4))?;
            Value::Bytes(r.take(n)?.to_vec())
        }
        0xc7..=0xc9 => {
            let n = r.uint(1 << (b - 0xc7))?;
            msgpack_ext(r, n)?
        }
        0xca => Value::Float(f64::from(f32::from_bits(r.uint(4)? as u32))),
        0xcb => Value::Float(f64::from_bits(r.uint(8)?)),
        0xcc..=0xcf => uint_value(r.uint(1 << (b - 0xcc))?),
        0xd0 => int(i64::from(r.u8()? as i8)),
        0xd1 => int(i64::from(r.uint(2)? as u16 as i16)),
        0xd2 => int(i64::from(r.uint(4)? as u32 as i32)),
        0xd3 => int(r.uint(8)? as i64),
        0xd4..=0xd8 => msgpack_ext(r, 1 << (b - 0xd4))?,
        0xd9..=0xdb => {
            let n = r.uint(1 << (b - 0xd9))?;
            Value::Text(utf8(r.take(n)?, start)?)
        }
        0xdc | 0xdd => {
            let n = r.uint(if b == 0xdc { 2 } else { 4 })?;
            msgpack_list(r, n)?
        }
        0xde | 0xdf => {
            let n = r.uint(if b == 0xde { 2 } else { 4 })?;
            msgpack_map(r, n)?
        }
        0xe0..=0xff => int(i64::from(b as i8)),
        0xc1 => return Err(format!("invalid byte 0xc1 at byte {start}")),
    })
}

fn msgpack_list(r: &mut Reader, n: u64) -> Result<Value, String> {
    r.enter()?;
    let mut items = Vec::with_capacity(r.cap(n));
    for _ in 0..n {
        items.push(msgpack_item(r)?);
    }
    r.leave();
    Ok(Value::List(items))
}

fn msgpack_map(r: &mut Reader, n: u64) -> Result<Value, String> {
    r.enter()?;
    let mut m = BTreeMap::new();
    for _ in 0..n {
        let k = key_text(msgpack_item(r)?);
        m.insert(k, msgpack_item(r)?);
    }
    r.leave();
    Ok(Value::Map(m))
}

/// An extension value of `n` data bytes (after its type byte).
fn msgpack_ext(r: &mut Reader, n: u64) -> Result<Value, String> {
    let ty = r.u8()? as i8;
    let data = r.take(n)?;
    let seconds = |secs: i64, nanos: u32| {
        if nanos == 0 { Value::Int(secs) } else { Value::Float(secs as f64 + f64::from(nanos) / 1e9) }
    };
    Ok(match (ty, data.len()) {
        (-1, 4) => seconds(i64::from(u32::from_be_bytes(data.try_into().expect("4 bytes"))), 0),
        (-1, 8) => {
            let x = u64::from_be_bytes(data.try_into().expect("8 bytes"));
            seconds((x & 0x3_ffff_ffff) as i64, (x >> 34) as u32)
        }
        (-1, 12) => {
            let nanos = u32::from_be_bytes(data[..4].try_into().expect("4 bytes"));
            seconds(i64::from_be_bytes(data[4..].try_into().expect("8 bytes")), nanos)
        }
        _ => Value::Map(BTreeMap::from([
            ("ext".into(), Value::Int(i64::from(ty))),
            ("data".into(), Value::Bytes(data.to_vec())),
        ])),
    })
}

fn msgpack_decode(v: Value, a: &Args) -> Result<Value> {
    decode_all(v, a.bool("sequence"), "MessagePack", msgpack_item)
}

/// A str, bin, array or map header: the fix form when `fix` allows it, then
/// 8- (not for arrays and maps), 16- and 32-bit lengths.
fn msgpack_len(out: &mut Vec<u8>, n: usize, fix: Option<(u8, usize)>, wide: [Option<u8>; 3]) -> Result<()> {
    match (fix, wide) {
        (Some((base, max)), _) if n <= max => out.push(base | n as u8),
        (_, [Some(t), _, _]) if n <= 0xff => out.extend([t, n as u8]),
        (_, [_, Some(t), _]) if n <= 0xffff => {
            out.push(t);
            out.extend((n as u16).to_be_bytes());
        }
        (_, [_, _, Some(t)]) if u32::try_from(n).is_ok() => {
            out.push(t);
            out.extend((n as u32).to_be_bytes());
        }
        _ => return Err(Error::op(format!("too long for MessagePack: {n} items or bytes"))),
    }
    Ok(())
}

fn msgpack_write(v: &Value, out: &mut Vec<u8>) -> Result<()> {
    match v {
        Value::Null => out.push(0xc0),
        Value::Bool(b) => out.push(if *b { 0xc3 } else { 0xc2 }),
        Value::Int(i) => {
            let i = *i;
            match i {
                0..=0x7f => out.push(i as u8),
                -32..=-1 => out.push(i as i8 as u8),
                0x80..=0xff => out.extend([0xcc, i as u8]),
                0x100..=0xffff => {
                    out.push(0xcd);
                    out.extend((i as u16).to_be_bytes());
                }
                0x1_0000..=0xffff_ffff => {
                    out.push(0xce);
                    out.extend((i as u32).to_be_bytes());
                }
                0x1_0000_0000.. => {
                    out.push(0xcf);
                    out.extend((i as u64).to_be_bytes());
                }
                -0x80..=-33 => out.extend([0xd0, i as i8 as u8]),
                -0x8000..=-0x81 => {
                    out.push(0xd1);
                    out.extend((i as i16).to_be_bytes());
                }
                -0x8000_0000..=-0x8001 => {
                    out.push(0xd2);
                    out.extend((i as i32).to_be_bytes());
                }
                _ => {
                    out.push(0xd3);
                    out.extend(i.to_be_bytes());
                }
            }
        }
        Value::Float(f) => {
            out.push(0xcb);
            out.extend(f.to_be_bytes());
        }
        Value::Text(s) => {
            msgpack_len(out, s.len(), Some((0xa0, 31)), [Some(0xd9), Some(0xda), Some(0xdb)])?;
            out.extend(s.as_bytes());
        }
        Value::Bytes(b) => {
            msgpack_len(out, b.len(), None, [Some(0xc4), Some(0xc5), Some(0xc6)])?;
            out.extend(b);
        }
        Value::List(items) => {
            msgpack_len(out, items.len(), Some((0x90, 15)), [None, Some(0xdc), Some(0xdd)])?;
            for i in items {
                msgpack_write(i, out)?;
            }
        }
        Value::Map(m) => {
            msgpack_len(out, m.len(), Some((0x80, 15)), [None, Some(0xde), Some(0xdf)])?;
            for (k, v) in m {
                msgpack_write(&Value::Text(k.clone()), out)?;
                msgpack_write(v, out)?;
            }
        }
    }
    Ok(())
}

fn msgpack_encode(v: Value, _: &Args) -> Result<Value> {
    let mut out = Vec::new();
    msgpack_write(&v, &mut out)?;
    Ok(Value::Bytes(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::test_util::{op, try_op};

    fn hex(s: &str) -> Value {
        Value::Bytes(data_encoding::HEXLOWER_PERMISSIVE.decode(s.as_bytes()).unwrap())
    }

    fn to_hex(v: &Value) -> String {
        match v {
            Value::Bytes(b) => data_encoding::HEXLOWER.encode(b),
            other => panic!("expected bytes, got {other:?}"),
        }
    }

    fn json(v: &Value) -> String {
        v.to_json().to_string()
    }

    /// Examples from RFC 8949 appendix A: (hex, decoded as JSON).
    const RFC8949: &[(&str, &str)] = &[
        ("00", "0"),
        ("17", "23"),
        ("1818", "24"),
        ("1903e8", "1000"),
        ("1b000000e8d4a51000", "1000000000000"),
        ("1bffffffffffffffff", "\"18446744073709551615\""),
        ("c249010000000000000000", "\"18446744073709551616\""),
        ("3bffffffffffffffff", "\"-18446744073709551616\""),
        ("c349010000000000000000", "\"-18446744073709551617\""),
        ("20", "-1"),
        ("3863", "-100"),
        ("f90000", "0.0"),
        ("f93c00", "1.0"),
        ("f93e00", "1.5"),
        ("f97bff", "65504.0"),
        ("fa47c35000", "100000.0"),
        ("fb7e37e43c8800759c", "1e+300"),
        ("f90001", "5.960464477539063e-8"),
        ("f9c400", "-4.0"),
        ("f4", "false"),
        ("f6", "null"),
        ("f7", "null"),
        ("f0", r#"{"simple":16}"#),
        ("c074323031332d30332d32315432303a30343a30305a", "\"2013-03-21T20:04:00Z\""),
        ("c11a514b67b0", "1363896240"),
        ("d744ff020304", r#"{"tag":23,"value":{"bytes":"/wIDBA=="}}"#),
        ("6449455446", "\"IETF\""),
        ("62c3bc", "\"ü\""),
        ("83010203", "[1,2,3]"),
        ("8301820203820405", "[1,[2,3],[4,5]]"),
        ("a201020304", r#"{"1":2,"3":4}"#),
        ("a26161016162820203", r#"{"a":1,"b":[2,3]}"#),
        ("5f42ff0243030405ff", r#"{"bytes":"/wIDBAU="}"#),
        ("7f657374726561646d696e67ff", "\"streaming\""),
        ("9f018202039f0405ffff", "[1,[2,3],[4,5]]"),
        ("bf61610161629f0203ffff", r#"{"a":1,"b":[2,3]}"#),
        ("d9d9f7820102", "[1,2]"),
    ];

    #[test]
    fn cbor_decodes_rfc_examples() {
        for (h, want) in RFC8949 {
            assert_eq!(json(&op("cbor_decode", hex(h), &[])), *want, "{h}");
        }
        let nan = op("cbor_decode", hex("f97e00"), &[]);
        assert!(matches!(nan, Value::Float(f) if f.is_nan()));
        assert_eq!(op("cbor_decode", hex("f97c00"), &[]), Value::Float(f64::INFINITY));
    }

    #[test]
    fn cbor_encodes_preferred_forms() {
        let cases: &[(Value, &str)] = &[
            (Value::Int(0), "00"),
            (Value::Int(24), "1818"),
            (Value::Int(1000000000000), "1b000000e8d4a51000"),
            (Value::Int(-1000), "3903e7"),
            (Value::Int(i64::MIN), "3b7fffffffffffffff"),
            (Value::Float(1.5), "f93e00"),
            (Value::Float(-4.0), "f9c400"),
            (Value::Float(65504.0), "f97bff"),
            (Value::Float(5.960464477539063e-8), "f90001"),
            (Value::Float(100000.0), "fa47c35000"),
            (Value::Float(3.4028234663852886e38), "fa7f7fffff"),
            (Value::Float(1.1), "fb3ff199999999999a"),
            (Value::Float(1e300), "fb7e37e43c8800759c"),
            (Value::Float(f64::NEG_INFINITY), "f9fc00"),
            (Value::Text("ü".into()), "62c3bc"),
            (Value::Bytes(vec![1, 2, 3, 4]), "4401020304"),
            (Value::Null, "f6"),
        ];
        for (v, want) in cases {
            assert_eq!(to_hex(&op("cbor_encode", v.clone(), &[])), *want, "{v:?}");
        }
        let doc = Value::parse_json(r#"{"a":1,"b":[2,3],"c":{"d":null,"e":true}}"#).unwrap();
        let enc = op("cbor_encode", doc.clone(), &[]);
        assert_eq!(to_hex(&enc), "a361610161628202036163a26164f66165f5");
        assert_eq!(op("cbor_decode", enc, &[]), doc);
    }

    #[test]
    fn cbor_errors_and_sequences() {
        for bad in ["", "18", "62c3", "1c", "ff", "62ffff", "5f01ff", "9f01"] {
            assert!(try_op("cbor_decode", hex(bad), &[]).is_err(), "{bad}");
        }
        let err = try_op("cbor_decode", hex("0102"), &[]).unwrap_err().to_string();
        assert!(err.contains("sequence=true"), "{err}");
        assert_eq!(json(&op("cbor_decode", hex("0102"), &[("sequence", Value::Bool(true))])), "[1,2]");
        // A length far beyond the input must fail cleanly, not allocate.
        assert!(try_op("cbor_decode", hex("9bffffffffffffffff"), &[]).is_err());
        assert!(try_op("cbor_decode", hex(&"81".repeat(1000)), &[]).unwrap_err().to_string().contains("deep"));
    }

    #[test]
    fn half_floats_round_trip() {
        for h in 0..=0xffffu16 {
            let f = half_to_f64(h);
            if f.is_nan() {
                continue;
            }
            assert_eq!(f64_to_half(f), Some(h), "{h:#06x} = {f}");
        }
        assert_eq!(f64_to_half(1.0 / 3.0), None);
        assert_eq!(f64_to_half(65520.0), None);
    }

    #[test]
    fn msgpack_round_trips_every_width() {
        let ints = [
            0,
            127,
            128,
            255,
            256,
            65535,
            65536,
            4294967295,
            4294967296,
            i64::MAX,
            -1,
            -32,
            -33,
            -128,
            -129,
            -32768,
            -32769,
            -2147483648,
            -2147483649,
            i64::MIN,
        ];
        let want = [
            "00",
            "7f",
            "cc80",
            "ccff",
            "cd0100",
            "cdffff",
            "ce00010000",
            "ceffffffff",
            "cf0000000100000000",
            "cf7fffffffffffffff",
            "ff",
            "e0",
            "d0df",
            "d080",
            "d1ff7f",
            "d18000",
            "d2ffff7fff",
            "d280000000",
            "d3ffffffff7fffffff",
            "d38000000000000000",
        ];
        for (i, w) in ints.iter().zip(want) {
            let enc = op("msgpack_encode", Value::Int(*i), &[]);
            assert_eq!(to_hex(&enc), w, "{i}");
            assert_eq!(op("msgpack_decode", enc, &[]), Value::Int(*i));
        }
        for (v, w) in [
            (Value::Text("a".repeat(31)), format!("bf{}", "61".repeat(31))),
            (Value::Text("a".repeat(32)), format!("d920{}", "61".repeat(32))),
            (Value::Text("a".repeat(256)), format!("da0100{}", "61".repeat(256))),
            (Value::Bytes(vec![7; 3]), "c403070707".into()),
            (
                Value::List((0..16).map(Value::Int).collect()),
                format!("dc0010{}", (0..16).map(|i| format!("{i:02x}")).collect::<String>()),
            ),
            (Value::Float(1.5), "cb3ff8000000000000".into()),
            (Value::Null, "c0".into()),
            (Value::Bool(true), "c3".into()),
        ] {
            let enc = op("msgpack_encode", v.clone(), &[]);
            assert_eq!(to_hex(&enc), w);
            assert_eq!(op("msgpack_decode", enc, &[]), v);
        }
        let doc = Value::parse_json(r#"{"compact":true,"schema":0}"#).unwrap();
        // The example from msgpack.org.
        assert_eq!(to_hex(&op("msgpack_encode", doc.clone(), &[])), "82a7636f6d70616374c3a6736368656d6100");
        assert_eq!(op("msgpack_decode", hex("82a7636f6d70616374c3a6736368656d6100"), &[]), doc);
    }

    #[test]
    fn msgpack_decodes_other_forms() {
        let cases = [
            ("ca3fc00000", "1.5"),
            ("cfffffffffffffffff", "\"18446744073709551615\""),
            ("d401ff", r#"{"data":{"bytes":"/w=="},"ext":1}"#),
            ("c70305ff0203", r#"{"data":{"bytes":"/wID"},"ext":5}"#),
            ("d6ff5a4ec5a0", "1515111840"),
            ("d7ff000000005a4ec5a0", "1515111840"),
            ("d7ff773594005a4ec5a0", "1515111840.5"),
            ("c70cff1dcd6500000000005a4ec5a0", "1515111840.5"),
            ("de00010162", r#"{"1":98}"#),
        ];
        for (h, want) in cases {
            assert_eq!(json(&op("msgpack_decode", hex(h), &[])), want, "{h}");
        }
        for bad in ["", "c1", "a2", "dc0001", "d901"] {
            assert!(try_op("msgpack_decode", hex(bad), &[]).is_err(), "{bad}");
        }
        assert_eq!(json(&op("msgpack_decode", hex("01c0"), &[("sequence", Value::Bool(true))])), "[1,null]");
    }

    #[test]
    fn big_numbers_in_decimal() {
        assert_eq!(big_decimal(&[0, 0]), "0");
        assert_eq!(big_decimal(&[1, 0]), "256");
        assert_eq!(big_negative_decimal(&[0xff]), "-256");
        assert_eq!(big_decimal(&[0xff; 16]), u128::MAX.to_string());
    }
}
