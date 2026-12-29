//! BSON, MongoDB's binary document format (bsonspec.org), written by hand.
//!
//! Types that have no `Value` of their own (ObjectId, dates, Decimal128,
//! regular expressions, timestamps...) decode to the wrappers of MongoDB
//! Extended JSON v2 in relaxed mode (`{"$oid": "..."}`), so `json_stringify`
//! gives Extended JSON that MongoDB tools read, and `bson_encode` turns the
//! same wrappers back into those types.

use std::collections::BTreeMap;

use data_encoding::{BASE64, HEXLOWER, HEXLOWER_PERMISSIVE};

use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "bson_decode",
        category: Category::Data,
        description: "Decode a BSON document (MongoDB's binary JSON) into a map. Doubles, 32 and 64-bit integers, \
                      strings, booleans, null, arrays and documents become the matching values, and generic binary \
                      (subtype 0) becomes bytes. Other types become MongoDB Extended JSON v2 (relaxed) wrappers: \
                      {\"$oid\": hex} for ObjectIds, {\"$date\": \"2024-05-01T12:00:00Z\"} for dates (\
                      {\"$date\": {\"$numberLong\": ms}} outside the years 1970-9999), {\"$binary\": {base64, \
                      subType}} for other binary subtypes (UUIDs are subtype 04), {\"$numberDecimal\": text}, \
                      {\"$regularExpression\": {pattern, options}}, {\"$timestamp\": {t, i}}, {\"$code\"}, \
                      {\"$symbol\"}, {\"$minKey\": 1}, {\"$maxKey\": 1}, {\"$undefined\": true} and \
                      {\"$dbPointer\"}. So `json_stringify` gives Extended JSON that mongoimport reads. Keys come \
                      out sorted, since maps are. With `sequence`, reads every document of a stream of \
                      concatenated documents (a mongodump .bson file) into a list.",
        args: &[ArgSpec::bool("sequence", false, "Read every document of a stream of documents into a list")],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(bson_decode),
    },
    OpDef {
        name: "bson_encode",
        category: Category::Data,
        description: "Encode a map as a BSON document (MongoDB's binary JSON). Integers become int32 when they \
                      fit and int64 otherwise, floats become doubles, text becomes strings, bytes become binary \
                      (subtype 0), and lists become arrays. The Extended JSON v2 wrappers that `bson_decode` \
                      writes ({\"$oid\"}, {\"$date\"} with ISO 8601 text or milliseconds, {\"$binary\"}, \
                      {\"$numberDecimal\"}, {\"$numberLong\"}, {\"$numberInt\"}, {\"$numberDouble\"}, \
                      {\"$regularExpression\"}, {\"$timestamp\"}, {\"$code\"} with optional {\"$scope\"}, \
                      {\"$symbol\"}, {\"$minKey\"}, {\"$maxKey\"}, {\"$undefined\"}, {\"$dbPointer\"}) become \
                      those types, so `json_parse | bson_encode` encodes Extended JSON. Keys are written in \
                      sorted order. A list gives a stream of concatenated documents, one per map.",
        args: &[],
        input: Kind::Any,
        output: Kind::Bytes,
        run: Runner::Sync(bson_encode),
    },
];

/// How deeply documents may nest, so hostile input can't overflow the stack.
/// MongoDB itself allows 100 levels.
const MAX_DEPTH: usize = 128;

fn wrap(key: &str, v: Value) -> Value {
    Value::Map(BTreeMap::from([(key.to_string(), v)]))
}

fn map<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

// ---------- decoding ----------

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}

type R<T> = std::result::Result<T, String>;

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let left = self.b.len() - self.pos;
        if n > left {
            return Err(format!("truncated at byte {}: needs {n} bytes, {left} left", self.pos));
        }
        let s = &self.b[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn u8(&mut self) -> R<u8> {
        Ok(self.take(1)?[0])
    }

    fn i32(&mut self) -> R<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().expect("4 bytes")))
    }

    fn i64(&mut self) -> R<i64> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().expect("8 bytes")))
    }

    fn len(&mut self, min: i32) -> R<usize> {
        let at = self.pos;
        let n = self.i32()?;
        if n < min {
            return Err(format!("bad length {n} at byte {at}"));
        }
        Ok(n as usize)
    }

    fn cstring(&mut self) -> R<String> {
        let at = self.pos;
        let rest = &self.b[self.pos..];
        let end = rest.iter().position(|&c| c == 0).ok_or(format!("unterminated name at byte {at}"))?;
        self.pos += end + 1;
        String::from_utf8(rest[..end].to_vec()).map_err(|_| format!("name at byte {at} isn't UTF-8"))
    }

    fn string(&mut self) -> R<String> {
        let at = self.pos;
        let n = self.len(1)?;
        let s = self.take(n)?;
        if s[n - 1] != 0 {
            return Err(format!("string at byte {at} doesn't end in a NUL"));
        }
        String::from_utf8(s[..n - 1].to_vec()).map_err(|_| format!("string at byte {at} isn't UTF-8"))
    }

    /// A document (or array) whose length prefix starts here, as its
    /// (name, value) pairs in order.
    fn document(&mut self, depth: usize) -> R<Vec<(String, Value)>> {
        if depth > MAX_DEPTH {
            return Err(format!("nested more than {MAX_DEPTH} deep"));
        }
        let start = self.pos;
        let n = self.len(5)?;
        let end = start
            .checked_add(n)
            .filter(|&e| e <= self.b.len())
            .ok_or(format!("document at byte {start} says {n} bytes, but only {} are left", self.b.len() - start))?;
        let mut sub = Reader { b: &self.b[..end - 1], pos: self.pos };
        let mut out = Vec::new();
        while sub.pos < sub.b.len() {
            let at = sub.pos;
            let t = sub.u8()?;
            let name = sub.cstring()?;
            let v = sub.element(t, depth).map_err(|e| format!("{e} (in {name:?}, type {t:02x} at byte {at})"))?;
            out.push((name, v));
        }
        if self.b[end - 1] != 0 {
            return Err(format!("document at byte {start} doesn't end in a NUL"));
        }
        self.pos = end;
        Ok(out)
    }

    fn element(&mut self, t: u8, depth: usize) -> R<Value> {
        Ok(match t {
            0x01 => Value::Float(f64::from_bits(self.i64()? as u64)),
            0x02 => Value::Text(self.string()?),
            0x03 => Value::Map(self.document(depth + 1)?.into_iter().collect()),
            0x04 => Value::List(self.document(depth + 1)?.into_iter().map(|(_, v)| v).collect()),
            0x05 => {
                let n = self.len(0)?;
                let sub = self.u8()?;
                let mut data = self.take(n)?;
                // The old binary subtype 02 repeats the length inside.
                if sub == 2 && data.len() >= 4 && i32::from_le_bytes(data[..4].try_into().expect("4")) as usize == n - 4
                {
                    data = &data[4..];
                }
                if sub == 0 {
                    Value::Bytes(data.to_vec())
                } else {
                    wrap(
                        "$binary",
                        map([
                            ("base64", Value::Text(BASE64.encode(data))),
                            ("subType", Value::Text(format!("{sub:02x}"))),
                        ]),
                    )
                }
            }
            0x06 => wrap("$undefined", Value::Bool(true)),
            0x07 => wrap("$oid", Value::Text(HEXLOWER.encode(self.take(12)?))),
            0x08 => match self.u8()? {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                b => return Err(format!("bad boolean {b:02x}")),
            },
            0x09 => date_value(self.i64()?),
            0x0A => Value::Null,
            0x0B => {
                let pattern = self.cstring()?;
                let options = self.cstring()?;
                wrap("$regularExpression", map([("pattern", Value::Text(pattern)), ("options", Value::Text(options))]))
            }
            0x0C => {
                let ns = self.string()?;
                let id = HEXLOWER.encode(self.take(12)?);
                wrap("$dbPointer", map([("$ref", Value::Text(ns)), ("$id", wrap("$oid", Value::Text(id)))]))
            }
            0x0D => wrap("$code", Value::Text(self.string()?)),
            0x0E => wrap("$symbol", Value::Text(self.string()?)),
            0x0F => {
                let start = self.pos;
                let n = self.len(14)?;
                let code = self.string()?;
                let scope = Value::Map(self.document(depth + 1)?.into_iter().collect());
                if self.pos - start != n {
                    return Err(format!("code with scope at byte {start} has the wrong length"));
                }
                map([("$code", Value::Text(code)), ("$scope", scope)])
            }
            0x10 => Value::Int(i64::from(self.i32()?)),
            0x11 => {
                let raw = self.i64()? as u64;
                wrap(
                    "$timestamp",
                    map([("t", Value::Int((raw >> 32) as i64)), ("i", Value::Int(i64::from(raw as u32)))]),
                )
            }
            0x12 => Value::Int(self.i64()?),
            0x13 => wrap(
                "$numberDecimal",
                Value::Text(decimal128_to_string(u128::from_le_bytes(self.take(16)?.try_into().expect("16")))),
            ),
            0xFF => wrap("$minKey", Value::Int(1)),
            0x7F => wrap("$maxKey", Value::Int(1)),
            t => return Err(format!("unknown element type {t:02x}")),
        })
    }
}

fn date_value(ms: i64) -> Value {
    // Relaxed Extended JSON uses ISO 8601 for the years 1970 to 9999.
    let iso = (0..=253_402_300_799_999).contains(&ms).then(|| jiff::Timestamp::from_millisecond(ms).ok()).flatten();
    match iso {
        // Milliseconds always as three digits ("07.990Z"), and none when zero.
        Some(ts) => {
            let base = ts.strftime("%Y-%m-%dT%H:%M:%S");
            let frac = ms.rem_euclid(1000);
            let text = if frac == 0 { format!("{base}Z") } else { format!("{base}.{frac:03}Z") };
            wrap("$date", Value::Text(text))
        }
        None => wrap("$date", wrap("$numberLong", Value::Text(ms.to_string()))),
    }
}

fn bson_decode(v: Value, a: &Args) -> Result<Value> {
    let b = v.into_bytes();
    let mut r = Reader { b: &b, pos: 0 };
    let bad = |e: String| Error::op(format!("not BSON: {e}"));
    let mut docs = Vec::new();
    loop {
        docs.push(Value::Map(r.document(0).map_err(bad)?.into_iter().collect()));
        if r.pos == b.len() {
            break;
        }
        if !a.bool("sequence") {
            return Err(bad(format!(
                "{} bytes after the document (use sequence=true for a stream of documents)",
                b.len() - r.pos
            )));
        }
    }
    Ok(if a.bool("sequence") { Value::List(docs) } else { docs.remove(0) })
}

// ---------- Decimal128 (IEEE 754-2008, binary integer decimal) ----------

const DEC_BIAS: i32 = 6176;
const DEC_MAX_EXP: i32 = 6111;
const DEC_MIN_EXP: i32 = -6176;

fn decimal128_to_string(bits: u128) -> String {
    let high = (bits >> 64) as u64;
    let sign = if high >> 63 == 1 { "-" } else { "" };
    let combination = (high >> 58) & 0x1f;
    if combination == 0x1f {
        return "NaN".into();
    }
    if combination == 0x1e {
        return format!("{sign}Infinity");
    }
    let (exp, coef) = if (high >> 61) & 3 == 3 {
        // An implied 100 prefix makes the coefficient too large: zero.
        (((high >> 47) & 0x3fff) as i32, 0u128)
    } else {
        let c = bits & ((1u128 << 113) - 1);
        (((high >> 49) & 0x3fff) as i32, if c >= 10u128.pow(34) { 0 } else { c })
    };
    let exp = exp - DEC_BIAS;
    let digits = coef.to_string();
    let adjusted = exp + digits.len() as i32 - 1;
    let body = if exp <= 0 && adjusted >= -6 {
        let point = digits.len() as i32 + exp;
        if exp == 0 {
            digits
        } else if point > 0 {
            format!("{}.{}", &digits[..point as usize], &digits[point as usize..])
        } else {
            format!("0.{}{digits}", "0".repeat((-point) as usize))
        }
    } else {
        let (first, rest) = digits.split_at(1);
        let frac = if rest.is_empty() { String::new() } else { format!(".{rest}") };
        format!("{first}{frac}E{}{adjusted}", if adjusted >= 0 { "+" } else { "" })
    };
    format!("{sign}{body}")
}

fn parse_decimal128(s: &str) -> Result<u128> {
    let bad = || Error::op(format!("{s:?} is not a Decimal128 number"));
    let (neg, t) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let sign = u128::from(neg) << 127;
    match t.to_ascii_lowercase().as_str() {
        "nan" => return Ok(0x7c00u128 << 112),
        "inf" | "infinity" => return Ok(sign | 0x7800u128 << 112),
        _ => {}
    }
    let (mantissa, exp_part) = match t.find(['e', 'E']) {
        Some(i) => (&t[..i], t[i + 1..].parse::<i32>().map_err(|_| bad())?),
        None => (t, 0),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if int.is_empty() && frac.is_empty() || !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let all = format!("{int}{frac}");
    let mut digits = all.trim_start_matches('0').to_string();
    let mut exp = exp_part.checked_sub(frac.len() as i32).ok_or_else(bad)?;
    if digits.is_empty() {
        // Zero keeps its exponent, clamped to the range.
        exp = exp.clamp(DEC_MIN_EXP, DEC_MAX_EXP);
    }
    // Drop trailing zeros while there are too many digits or the exponent is too small.
    while (digits.len() > 34 || exp < DEC_MIN_EXP) && digits.ends_with('0') {
        digits.pop();
        exp += 1;
    }
    // Pad with zeros while the exponent is too large ("clamping").
    while exp > DEC_MAX_EXP && !digits.is_empty() && digits.len() < 34 {
        digits.push('0');
        exp -= 1;
    }
    if digits.len() > 34 || !(DEC_MIN_EXP..=DEC_MAX_EXP).contains(&exp) {
        return Err(Error::op(format!("{s:?} can't be stored exactly in a Decimal128")));
    }
    let coef: u128 = if digits.is_empty() { 0 } else { digits.parse().map_err(|_| bad())? };
    Ok(sign | ((exp + DEC_BIAS) as u128) << 113 | coef)
}

// ---------- encoding ----------

fn put_cstring(out: &mut Vec<u8>, s: &str) -> Result<()> {
    if s.contains('\0') {
        return Err(Error::op(format!("{s:?} contains a NUL, which BSON names and patterns can't")));
    }
    out.extend_from_slice(s.as_bytes());
    out.push(0);
    Ok(())
}

fn put_string(out: &mut Vec<u8>, s: &str) -> Result<()> {
    out.extend_from_slice(&len32(s.len() + 1)?.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    out.push(0);
    Ok(())
}

fn len32(n: usize) -> Result<i32> {
    i32::try_from(n).map_err(|_| Error::op("too large for BSON (2 GiB)"))
}

fn text_of<'a>(v: Option<&'a Value>, what: &str) -> Result<&'a str> {
    match v {
        Some(Value::Text(s)) => Ok(s),
        _ => Err(Error::op(format!("{what} must be text"))),
    }
}

fn int_of(v: Option<&Value>, what: &str) -> Result<i64> {
    match v {
        Some(Value::Int(i)) => Ok(*i),
        Some(Value::Text(s)) => s.parse().map_err(|_| Error::op(format!("{what} must be an integer"))),
        _ => Err(Error::op(format!("{what} must be an integer"))),
    }
}

fn oid_bytes(v: Option<&Value>) -> Result<Vec<u8>> {
    let s = text_of(v, "$oid")?;
    HEXLOWER_PERMISSIVE
        .decode(s.as_bytes())
        .ok()
        .filter(|b| b.len() == 12)
        .ok_or_else(|| Error::op(format!("$oid {s:?} isn't 24 hex digits")))
}

fn put_document(out: &mut Vec<u8>, pairs: &mut dyn Iterator<Item = (&str, &Value)>, depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(Error::op(format!("nested more than {MAX_DEPTH} deep")));
    }
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    for (name, v) in pairs {
        let at = out.len();
        out.push(0);
        put_cstring(out, name)?;
        out[at] = put_value(out, v, depth)?;
    }
    out.push(0);
    let n = len32(out.len() - start)?;
    out[start..start + 4].copy_from_slice(&n.to_le_bytes());
    Ok(())
}

/// Write a value's bytes and return its element type.
fn put_value(out: &mut Vec<u8>, v: &Value, depth: usize) -> Result<u8> {
    Ok(match v {
        Value::Null => 0x0A,
        Value::Bool(b) => {
            out.push(u8::from(*b));
            0x08
        }
        Value::Int(i) => match i32::try_from(*i) {
            Ok(small) => {
                out.extend_from_slice(&small.to_le_bytes());
                0x10
            }
            Err(_) => {
                out.extend_from_slice(&i.to_le_bytes());
                0x12
            }
        },
        Value::Float(f) => {
            out.extend_from_slice(&f.to_le_bytes());
            0x01
        }
        Value::Text(s) => {
            put_string(out, s)?;
            0x02
        }
        Value::Bytes(b) => {
            out.extend_from_slice(&len32(b.len())?.to_le_bytes());
            out.push(0);
            out.extend_from_slice(b);
            0x05
        }
        Value::List(l) => {
            let names: Vec<String> = (0..l.len()).map(|i| i.to_string()).collect();
            put_document(out, &mut names.iter().map(String::as_str).zip(l.iter()), depth + 1)?;
            0x04
        }
        Value::Map(m) => match put_wrapper(out, m, depth)? {
            Some(t) => t,
            None => {
                put_document(out, &mut m.iter().map(|(k, v)| (k.as_str(), v)), depth + 1)?;
                0x03
            }
        },
    })
}

/// An Extended JSON wrapper such as {"$oid": "..."}; `None` for a plain map.
fn put_wrapper(out: &mut Vec<u8>, m: &BTreeMap<String, Value>, depth: usize) -> Result<Option<u8>> {
    let mut keys = m.keys().map(String::as_str);
    let (Some(first), second) = (keys.next(), keys.next()) else { return Ok(None) };
    if !first.starts_with('$') || keys.next().is_some() {
        return Ok(None);
    }
    let get = |k: &str| m.get(k);
    let sub = |k: &str, field: &str| match m.get(k) {
        Some(Value::Map(inner)) => inner.get(field),
        _ => None,
    };
    Ok(Some(match (first, second) {
        ("$oid", None) => {
            out.extend(oid_bytes(get("$oid"))?);
            0x07
        }
        ("$date", None) => {
            let ms = match get("$date") {
                Some(Value::Text(s)) => {
                    s.parse::<jiff::Timestamp>().map_err(|e| Error::op(format!("$date {s:?}: {e}")))?.as_millisecond()
                }
                Some(Value::Int(i)) => *i,
                Some(Value::Map(inner)) => int_of(inner.get("$numberLong"), "$date.$numberLong")?,
                _ => return Err(Error::op("$date must be ISO 8601 text, milliseconds or {\"$numberLong\"}")),
            };
            out.extend_from_slice(&ms.to_le_bytes());
            0x09
        }
        ("$binary", None) => {
            let b64 = text_of(sub("$binary", "base64"), "$binary.base64")?;
            let data = BASE64.decode(b64.as_bytes()).map_err(|_| Error::op("$binary.base64 isn't base64"))?;
            let st = text_of(sub("$binary", "subType"), "$binary.subType")?;
            let st = u8::from_str_radix(st, 16).map_err(|_| Error::op("$binary.subType must be 1-2 hex digits"))?;
            out.extend_from_slice(&len32(data.len())?.to_le_bytes());
            out.push(st);
            out.extend(data);
            0x05
        }
        ("$numberDecimal", None) => {
            out.extend_from_slice(&parse_decimal128(text_of(get("$numberDecimal"), "$numberDecimal")?)?.to_le_bytes());
            0x13
        }
        ("$numberLong", None) => {
            out.extend_from_slice(&int_of(get("$numberLong"), "$numberLong")?.to_le_bytes());
            0x12
        }
        ("$numberInt", None) => {
            let i = int_of(get("$numberInt"), "$numberInt")?;
            let i = i32::try_from(i).map_err(|_| Error::op(format!("$numberInt {i} doesn't fit in 32 bits")))?;
            out.extend_from_slice(&i.to_le_bytes());
            0x10
        }
        ("$numberDouble", None) => {
            let f = match get("$numberDouble") {
                Some(Value::Text(s)) => match s.as_str() {
                    "Infinity" => f64::INFINITY,
                    "-Infinity" => f64::NEG_INFINITY,
                    "NaN" => f64::NAN,
                    s => s.parse().map_err(|_| Error::op(format!("$numberDouble {s:?} isn't a number")))?,
                },
                Some(other) => other.as_f64()?,
                None => unreachable!(),
            };
            out.extend_from_slice(&f.to_le_bytes());
            0x01
        }
        ("$regularExpression", None) => {
            put_cstring(out, text_of(sub("$regularExpression", "pattern"), "$regularExpression.pattern")?)?;
            put_cstring(out, text_of(sub("$regularExpression", "options"), "$regularExpression.options")?)?;
            0x0B
        }
        ("$timestamp", None) => {
            let t = int_of(sub("$timestamp", "t"), "$timestamp.t")?;
            let i = int_of(sub("$timestamp", "i"), "$timestamp.i")?;
            let (t, i) = u32::try_from(t)
                .ok()
                .zip(u32::try_from(i).ok())
                .ok_or_else(|| Error::op("$timestamp t and i must be from 0 to 2^32 - 1"))?;
            out.extend_from_slice(&(u64::from(t) << 32 | u64::from(i)).to_le_bytes());
            0x11
        }
        ("$code", None) => {
            put_string(out, text_of(get("$code"), "$code")?)?;
            0x0D
        }
        ("$code", Some("$scope")) => {
            let start = out.len();
            out.extend_from_slice(&[0; 4]);
            put_string(out, text_of(get("$code"), "$code")?)?;
            match get("$scope") {
                Some(Value::Map(scope)) => {
                    put_document(out, &mut scope.iter().map(|(k, v)| (k.as_str(), v)), depth + 1)?
                }
                _ => return Err(Error::op("$scope must be a map")),
            }
            let n = len32(out.len() - start)?;
            out[start..start + 4].copy_from_slice(&n.to_le_bytes());
            0x0F
        }
        ("$symbol", None) => {
            put_string(out, text_of(get("$symbol"), "$symbol")?)?;
            0x0E
        }
        ("$dbPointer", None) => {
            put_string(out, text_of(sub("$dbPointer", "$ref"), "$dbPointer.$ref")?)?;
            let id = match sub("$dbPointer", "$id") {
                Some(Value::Map(inner)) => inner.get("$oid"),
                _ => None,
            };
            out.extend(oid_bytes(id)?);
            0x0C
        }
        ("$minKey", None) => 0xFF,
        ("$maxKey", None) => 0x7F,
        ("$undefined", None) => 0x06,
        _ => return Ok(None),
    }))
}

fn bson_encode(v: Value, _: &Args) -> Result<Value> {
    let mut out = Vec::new();
    let docs = match v {
        Value::List(l) => l,
        other => vec![other],
    };
    for d in &docs {
        match d {
            Value::Map(m) => put_document(&mut out, &mut m.iter().map(|(k, v)| (k.as_str(), v)), 0)?,
            other => {
                return Err(Error::Type(format!(
                    "a BSON document must be a map, got {} (use json_parse first for JSON)",
                    other.kind()
                )));
            }
        }
    }
    Ok(Value::Bytes(out))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use super::*;

    fn hex(s: &str) -> Value {
        Value::Bytes(HEXLOWER.decode(s.replace(' ', "").as_bytes()).unwrap())
    }

    fn json(v: &Value) -> String {
        v.to_json().to_string()
    }

    // Each case: Extended JSON, and the BSON for it from pymongo 4.4
    // (`bson.encode(json_util.loads(text)).hex()`).
    const CASES: &[(&str, &str)] = &[
        (r#"{"a":1}"#, "0c0000001061000100000000"),
        (r#"{"a":-2147483649}"#, "10000000126100ffffff7fffffffff00"),
        (r#"{"a":1.5}"#, "10000000016100000000000000f83f00"),
        (r#"{"a":"héllo"}"#, "130000000261000700000068c3a96c6c6f0000"),
        (r#"{"a":true,"b":false,"c":null}"#, "1000000008610001086200000a630000"),
        (r#"{"a":[1,"x"]}"#, "1d00000004610015000000103000010000000231000200000078000000"),
        (r#"{"a":{"b":{}}}"#, "150000000361000d00000003620005000000000000"),
        (r#"{"_id":{"$oid":"507f1f77bcf86cd799439011"}}"#, "16000000075f696400507f1f77bcf86cd79943901100"),
        (r#"{"d":{"$date":"2012-12-24T12:15:30.501Z"}}"#, "10000000096400c5d8d6cc3b01000000"),
        (r#"{"d":{"$date":"1970-01-01T00:00:00Z"}}"#, "10000000096400000000000000000000"),
        (r#"{"d":{"$date":{"$numberLong":"-1"}}}"#, "10000000096400ffffffffffffffff00"),
        (
            r#"{"u":{"$binary":{"base64":"c//SZESzTGmQ6OfR38A11A==","subType":"04"}}}"#,
            "1d000000057500100000000473ffd26444b34c6990e8e7d1dfc035d400",
        ),
        (r#"{"r":{"$regularExpression":{"options":"i","pattern":"^a"}}}"#, "0d0000000b72005e6100690000"),
        (r#"{"t":{"$timestamp":{"i":2,"t":1}}}"#, "10000000117400020000000100000000"),
        (r#"{"n":{"$numberDecimal":"1.23E+3"}}"#, "18000000136e007b00000000000000000000000000423000"),
        (r#"{"n":{"$numberDecimal":"-0.000001234"}}"#, "18000000136e00d2040000000000000000000000002eb000"),
        (r#"{"c":{"$code":"x()"}}"#, "100000000d6300040000007828290000"),
        (r#"{"c":{"$code":"x","$scope":{"x":1}}}"#, "1e0000000f6300160000000200000078000c000000107800010000000000"),
    ];

    // Types pymongo converts to others on decoding: symbol (as a string),
    // undefined (as null) and DBPointer (as a DBRef). Hand-made from the
    // spec, and DBPointer from the BSON corpus (dbpointer.json).
    const OLD_TYPES: &[(&str, &str)] = &[
        (r#"{"s":{"$symbol":"x"}}"#, "0e0000000e73000200000078 0000"),
        (r#"{"a":{"$minKey":1},"b":{"$maxKey":1},"c":{"$undefined":true}}"#, "0e000000ff61007f6200066300 00"),
        (
            r#"{"a":{"$dbPointer":{"$id":{"$oid":"56e1fc72e0c917e9c4714161"},"$ref":"b"}}}"#,
            "1a0000000c610002000000620056e1fc72e0c917e9c471416100",
        ),
    ];

    #[test]
    fn matches_pymongo() {
        for (ext, bson) in CASES.iter().chain(OLD_TYPES) {
            let bytes = hex(bson);
            assert_eq!(json(&op("bson_decode", bytes.clone(), &[])), *ext, "decode {bson}");
            let v = op("json_parse", *ext, &[]);
            assert_eq!(op("bson_encode", v, &[]), bytes, "encode {ext}");
        }
        // Generic binary is bytes both ways.
        let b = op("bson_encode", Value::Map(BTreeMap::from([("b".into(), Value::Bytes(vec![1, 2]))])), &[]);
        assert_eq!(b, hex("0f000000 056200 02000000 00 0102 00"));
        assert_eq!(op("bson_decode", b, &[]).into_map().unwrap()["b"], Value::Bytes(vec![1, 2]));
    }

    #[test]
    fn sequences_and_errors() {
        let one = "0c0000001061000100000000";
        let two = hex(&format!("{one}{one}"));
        let seq = op("bson_decode", two.clone(), &[("sequence", Value::Bool(true))]);
        assert_eq!(json(&seq), r#"[{"a":1},{"a":1}]"#);
        assert_eq!(op("bson_encode", seq, &[]), two);
        assert!(try_op("bson_decode", two, &[]).is_err(), "trailing document without sequence");
        for bad in [
            "",
            "0c00000010610001000000",     // truncated
            "0c0000001061000100000001",   // no final NUL
            "0d000000106100010000000000", // length too long for its content
            "0c000000206100010000 0000",  // unknown type 20
            "0d00000002610005000000616263",
            "0900000008610002 00", // bad boolean
        ] {
            assert!(try_op("bson_decode", hex(bad), &[]).is_err(), "{bad}");
        }
        let mut deep = Value::Int(1);
        for _ in 0..200 {
            deep = wrap("a", deep);
        }
        assert!(try_op("bson_encode", deep, &[]).is_err());
        assert!(try_op("bson_encode", Value::Int(1), &[]).is_err());
        let nul = Value::Map(BTreeMap::from([("a\0b".into(), Value::Null)]));
        assert!(try_op("bson_encode", nul, &[]).is_err());
    }

    // Vectors from pymongo's Decimal128 (`Decimal128(text).bid.hex()`),
    // which match the BSON corpus (decimal128-1.json).
    #[test]
    fn decimal128() {
        for (bits, s) in [
            ("00000000000000000000000000004030", "0"),
            ("000000000000000000000000000040b0", "-0"),
            ("01000000000000000000000000004030", "1"),
            ("01000000000000000000000000003430", "0.000001"),
            ("0a000000000000000000000000003030", "1.0E-7"),
            ("00000000000000000000000000000000", "0E-6176"),
            ("ffffffff638e8d37c087adbe09edff5f", "9.999999999999999999999999999999999E+6144"),
            ("01000000000000000000000000000000", "1E-6176"),
            ("0000000000000000000000000000007c", "NaN"),
            ("00000000000000000000000000000078", "Infinity"),
            ("000000000000000000000000000000f8", "-Infinity"),
            ("01000000000000000000000000004630", "1E+3"),
            ("7b000000000000000000000000004230", "1.23E+3"),
            ("d2040000000000000000000000002eb0", "-0.000001234"),
        ] {
            let n = u128::from_le_bytes(HEXLOWER.decode(bits.as_bytes()).unwrap().try_into().unwrap());
            assert_eq!(decimal128_to_string(n), s, "{bits}");
            assert_eq!(parse_decimal128(s).unwrap(), n, "{s}");
        }
        // A coefficient over 10^34 - 1 (with the implied 100 prefix) reads as zero.
        let n = u128::from_le_bytes(HEXLOWER.decode(b"ffffffffffffffffffffffffffffff6f").unwrap().try_into().unwrap());
        assert_eq!(decimal128_to_string(n), "0E+2015");
        assert_eq!(
            decimal128_to_string(parse_decimal128("12345678901234567890123456789012340000").unwrap()),
            "1.234567890123456789012345678901234E+37"
        );
        assert_eq!(decimal128_to_string(parse_decimal128("1E+6111").unwrap()), "1E+6111");
        assert_eq!(decimal128_to_string(parse_decimal128("1E+6112").unwrap()), "1.0E+6112");
        assert!(parse_decimal128("1E+6200").is_err());
        assert!(parse_decimal128("1.2345678901234567890123456789012345").is_err(), "35 significant digits");
        assert!(parse_decimal128("1E-6177").is_err());
        assert!(parse_decimal128("abc").is_err());
        assert!(parse_decimal128(".").is_err());
    }
}
