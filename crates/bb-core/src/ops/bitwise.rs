//! Byte-level arithmetic and logic: XOR and friends with a repeating key, bit
//! shifts and rotations, and XOR key brute-forcing.

use super::prelude::*;

const KEY_FORMAT: ArgSpec = ArgSpec::choice("key_format", &["text", "hex"], "text", "How the key is written");
const DIRECTION: ArgSpec = ArgSpec::choice("direction", &["left", "right"], "left", "Shift direction");

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "xor",
        category: Category::Bitwise,
        description: "XOR bytes with a repeating key.",
        args: &[ArgSpec::text_req("key", "Key"), KEY_FORMAT],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| with_key(v, a, |x, k| x ^ k)),
    },
    OpDef {
        name: "bitwise",
        category: Category::Bitwise,
        description: "Combine each byte with a repeating key: and, or, xor, add or sub (wrapping at 256).",
        args: &[
            ArgSpec::choice("op", &["and", "or", "xor", "add", "sub"], "xor", "Operation"),
            ArgSpec::text_req("key", "Key"),
            ArgSpec::choice("key_format", &["text", "hex"], "hex", "How the key is written"),
        ],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| {
            let f: fn(u8, u8) -> u8 = match a.str("op") {
                "and" => |x, k| x & k,
                "or" => |x, k| x | k,
                "add" => u8::wrapping_add,
                "sub" => u8::wrapping_sub,
                _ => |x, k| x ^ k,
            };
            with_key(v, a, f)
        }),
    },
    OpDef {
        name: "invert_bits",
        category: Category::Bitwise,
        description: "Flip every bit (bitwise NOT).",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| Ok(Value::Bytes(v.into_bytes().into_iter().map(|b| !b).collect()))),
    },
    OpDef {
        name: "bit_shift",
        category: Category::Bitwise,
        description: "Shift the bits of each byte, filling with zeros (right shifts are logical).",
        args: &[DIRECTION, ArgSpec::int("amount", 1, "Bits to shift, 0-8")],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| {
            let n = bits(a)?;
            let left = a.str("direction") == "left";
            Ok(Value::Bytes(
                v.into_bytes()
                    .into_iter()
                    .map(|b| match (left, n) {
                        (_, 8) => 0,
                        (true, n) => b << n,
                        (false, n) => b >> n,
                    })
                    .collect(),
            ))
        }),
    },
    OpDef {
        name: "rotate_bits",
        category: Category::Bitwise,
        description: "Rotate bits. By default each byte rotates on its own; with carry_through the data rotates as one long bit string.",
        args: &[
            DIRECTION,
            ArgSpec::int("amount", 1, "Bits to rotate"),
            ArgSpec::bool("carry_through", false, "Carry bits between bytes"),
        ],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(rotate_bits),
    },
    OpDef {
        name: "xor_brute_force",
        category: Category::Bitwise,
        description: "Try every 1- or 2-byte XOR key and list the results as {key, text}, best guesses first. Use crib to keep only results containing known text.",
        args: &[
            ArgSpec::int("key_length", 1, "Key length in bytes (1 or 2)"),
            ArgSpec::text("crib", "", "Known text the result must contain"),
            ArgSpec::bool("printable_only", true, "Keep only results that are printable text"),
            ArgSpec::int("sample_length", 0, "Only try the first N bytes (0: all)"),
            ArgSpec::int("limit", 20, "Most results to return (0: all)"),
        ],
        input: Kind::Bytes,
        output: Kind::List,
        run: Runner::Sync(xor_brute_force),
    },
];

fn key(a: &Args) -> Result<Vec<u8>> {
    let key = match a.str("key_format") {
        "hex" => data_encoding::HEXLOWER_PERMISSIVE
            .decode(a.str("key").replace([' ', ':'], "").as_bytes())
            .map_err(|e| Error::Arg(format!("invalid hex key: {e}")))?,
        _ => a.str("key").as_bytes().to_vec(),
    };
    if key.is_empty() {
        return Err(Error::Arg("key must not be empty".into()));
    }
    Ok(key)
}

fn with_key(v: Value, a: &Args, f: impl Fn(u8, u8) -> u8) -> Result<Value> {
    let key = key(a)?;
    let mut b = v.into_bytes();
    for (x, k) in b.iter_mut().zip(key.iter().cycle()) {
        *x = f(*x, *k);
    }
    Ok(Value::Bytes(b))
}

fn bits(a: &Args) -> Result<u32> {
    match a.int("amount") {
        n @ 0..=8 => Ok(n as u32),
        n => Err(Error::Arg(format!("amount must be between 0 and 8, not {n}"))),
    }
}

fn rotate_bits(v: Value, a: &Args) -> Result<Value> {
    let mut b = v.into_bytes();
    let left = a.str("direction") == "left";
    let amount = a.int("amount");
    if amount < 0 {
        return Err(Error::Arg(format!("amount must not be negative, not {amount}")));
    }
    if !a.bool("carry_through") {
        let n = (amount % 8) as u32;
        b.iter_mut().for_each(|x| *x = if left { x.rotate_left(n) } else { x.rotate_right(n) });
        return Ok(Value::Bytes(b));
    }
    if b.is_empty() {
        return Ok(Value::Bytes(b));
    }
    let total = b.len() as u64 * 8;
    let n = (amount as u64 % total) as usize;
    // Rotating right by n is rotating left by total - n.
    let n = if left { n } else { (total as usize - n) % total as usize };
    // Whole bytes first, then the remaining bits.
    b.rotate_left(n / 8);
    let r = (n % 8) as u32;
    if r > 0 {
        let first = b[0];
        let len = b.len();
        for i in 0..len {
            let next = if i + 1 < len { b[i + 1] } else { first };
            b[i] = (b[i] << r) | (next >> (8 - r));
        }
    }
    Ok(Value::Bytes(b))
}

/// How much `text` looks like English: letters and spaces score, controls cost.
fn score(text: &[u8]) -> i64 {
    text.iter()
        .map(|&b| match b {
            b' ' => 3,
            b'e' | b't' | b'a' | b'o' | b'i' | b'n' | b's' | b'h' | b'r' => 3,
            b'a'..=b'z' => 2,
            b'A'..=b'Z' | b'0'..=b'9' => 1,
            b'\n' | b'\r' | b'\t' | 0x21..=0x7e => 0,
            _ => -5,
        })
        .sum()
}

fn printable(text: &[u8]) -> bool {
    text.iter().all(|&b| matches!(b, 0x20..=0x7e | b'\n' | b'\r' | b'\t'))
}

fn xor_brute_force(v: Value, a: &Args) -> Result<Value> {
    let key_len = match a.int("key_length") {
        n @ 1..=2 => n as u32,
        n => return Err(Error::Arg(format!("key_length must be 1 or 2, not {n}"))),
    };
    let mut data = v.into_bytes();
    let sample = a.int("sample_length");
    if sample > 0 && (sample as usize) < data.len() {
        data.truncate(sample as usize);
    }
    let crib = a.str("crib").as_bytes();
    let printable_only = a.bool("printable_only");
    let mut found: Vec<(i64, Vec<u8>, Vec<u8>)> = Vec::new();
    let mut out = vec![0u8; data.len()];
    for k in 0..(1u32 << (8 * key_len)) {
        let key: Vec<u8> = if key_len == 1 { vec![k as u8] } else { (k as u16).to_be_bytes().to_vec() };
        for (o, (x, kb)) in out.iter_mut().zip(data.iter().zip(key.iter().cycle())) {
            *o = x ^ kb;
        }
        if printable_only && !printable(&out) {
            continue;
        }
        if !crib.is_empty() && !out.windows(crib.len()).any(|w| w == crib) {
            continue;
        }
        found.push((score(&out), key, out.clone()));
    }
    // Best score first; ties keep key order.
    found.sort_by_key(|x| std::cmp::Reverse(x.0));
    let limit = a.int("limit");
    if limit > 0 {
        found.truncate(limit as usize);
    }
    Ok(Value::List(
        found
            .into_iter()
            .map(|(_, key, text)| {
                Value::Map(
                    [
                        ("key".to_string(), Value::Text(data_encoding::HEXLOWER.encode(&key))),
                        ("text".to_string(), Value::Text(String::from_utf8_lossy(&text).into_owned())),
                    ]
                    .into(),
                )
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use crate::Value;

    fn bytes(b: &[u8]) -> Value {
        Value::Bytes(b.to_vec())
    }

    fn hit(key: &str, text: &str) -> Value {
        Value::Map([("key".to_string(), Value::from(key)), ("text".to_string(), Value::from(text))].into())
    }

    #[test]
    fn keyed() {
        assert_eq!(op("xor", "AB", &[("key", "20".into()), ("key_format", "hex".into())]), bytes(b"ab"));
        assert_eq!(op("xor", "ab", &[("key", " ".into())]), bytes(b"AB"));
        let x = bytes(&[0xf0, 0x0f, 0xff]);
        let run = |name: &str| op("bitwise", x.clone(), &[("op", name.into()), ("key", "3c 01".into())]);
        assert_eq!(run("and"), bytes(&[0x30, 0x01, 0x3c]));
        assert_eq!(run("or"), bytes(&[0xfc, 0x0f, 0xff]));
        assert_eq!(run("xor"), bytes(&[0xcc, 0x0e, 0xc3]));
        assert_eq!(run("add"), bytes(&[0x2c, 0x10, 0x3b]));
        assert_eq!(run("sub"), bytes(&[0xb4, 0x0e, 0xc3]));
        assert!(try_op("bitwise", "x", &[("key", "zz".into())]).is_err());
    }

    #[test]
    fn shifts() {
        assert_eq!(op("invert_bits", bytes(&[0x0f, 0xa5]), &[]), bytes(&[0xf0, 0x5a]));
        assert_eq!(op("bit_shift", bytes(&[0x81]), &[("amount", 1i64.into())]), bytes(&[0x02]));
        assert_eq!(op("bit_shift", bytes(&[0x81]), &[("direction", "right".into())]), bytes(&[0x40]));
        assert_eq!(op("rotate_bits", bytes(&[0x81, 0x01]), &[]), bytes(&[0x03, 0x02]));
        assert_eq!(
            op("rotate_bits", bytes(&[0x81]), &[("direction", "right".into()), ("amount", 9i64.into())]),
            bytes(&[0xc0])
        );
        let carry = |dir: &str, n: i64| {
            op(
                "rotate_bits",
                bytes(&[0x81, 0x01]),
                &[("direction", dir.into()), ("amount", n.into()), ("carry_through", true.into())],
            )
        };
        // 10000001 00000001 as one 16-bit string.
        assert_eq!(carry("left", 1), bytes(&[0x02, 0x03]));
        assert_eq!(carry("right", 1), bytes(&[0xc0, 0x80]));
        assert_eq!(carry("left", 12), bytes(&[0x18, 0x10]));
        assert_eq!(carry("left", 16), bytes(&[0x81, 0x01]));
        assert_eq!(carry("right", 12), carry("left", 4));
    }

    #[test]
    fn brute_force() {
        let secret = op("xor", "attack at dawn", &[("key", "5a".into()), ("key_format", "hex".into())]);
        let Value::List(found) = op("xor_brute_force", secret.clone(), &[]) else { panic!() };
        assert_eq!(found[0], hit("5a", "attack at dawn"));
        let Value::List(found) = op("xor_brute_force", secret, &[("crib", "dawn".into()), ("limit", 0i64.into())])
        else {
            panic!()
        };
        assert_eq!(found.len(), 1);
        let two = op("xor", "hello there", &[("key", "1234".into()), ("key_format", "hex".into())]);
        let Value::List(found) = op("xor_brute_force", two, &[("key_length", 2i64.into()), ("crib", "hello".into())])
        else {
            panic!()
        };
        assert!(found.iter().any(|m| m == &hit("1234", "hello there")));
    }
}
