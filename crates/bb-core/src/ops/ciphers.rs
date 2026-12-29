//! Stream ciphers and wrappers: RC4, Salsa20/XSalsa20, AES key wrap and Fernet.
//!
//! RC4 and Salsa20 are written out here (a few dozen lines each; the salsa20
//! crate takes 32-byte keys only), AES key wrap uses `aes-kw`, and Fernet is
//! AES-128-CBC with HMAC-SHA256 over the `aes`/`cbc`/`hmac` crates.

use super::keys::{KEY_FORMATS, key_bytes};
use super::prelude::*;
use crate::registry::{ArgKind, Dflt};
use data_encoding::BASE64URL;
use std::collections::BTreeMap;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "rc4",
        category: Category::Crypto,
        description: "Encrypt or decrypt with RC4 (ARC4, ARCFOUR); the same operation does both. The key is 1 to \
                      256 bytes. drop=N throws away the first N keystream bytes (RC4-dropN; 768 or 3072 are common), \
                      which hides RC4's weak early output. RC4 is broken: use it only to read old data such as \
                      malware configs, old PDFs or WEP.",
        args: &[
            ArgSpec::text_req("key", "Key: 1 to 256 bytes"),
            ArgSpec::choice("key_format", KEY_FORMATS, "text", "How the key is written"),
            ArgSpec::int("drop", 0, "Keystream bytes to discard first"),
        ],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(rc4),
    },
    OpDef {
        name: "salsa20",
        category: Category::Crypto,
        description: "Encrypt or decrypt with Salsa20 or XSalsa20; the same operation does both. An 8-byte nonce \
                      gives Salsa20 (a 16- or 32-byte key), a 24-byte nonce gives XSalsa20 (a 32-byte key; NaCl's \
                      secretbox stream). counter is the 64-bit block counter to start at (each block is 64 bytes). \
                      rounds picks Salsa20/20 (the default), Salsa20/12 or Salsa20/8. There is no authentication: \
                      for that use chacha20_poly1305_encrypt.",
        args: &[
            ArgSpec::text_req("key", "Key: 32 bytes, or 16 for Salsa20"),
            ArgSpec::choice("key_format", KEY_FORMATS, "hex", "How the key is written"),
            ArgSpec::text_req("nonce", "Nonce: 8 bytes (Salsa20) or 24 (XSalsa20)"),
            ArgSpec::choice("nonce_format", KEY_FORMATS, "hex", "How the nonce is written"),
            ArgSpec::int("counter", 0, "First block counter"),
            ArgSpec::choice("rounds", &["20", "12", "8"], "20", "Rounds"),
        ],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(salsa20),
    },
    OpDef {
        name: "aes_key_wrap",
        category: Category::Crypto,
        description: "Wrap a key (the input) under a key-encryption key with AES Key Wrap: RFC 3394 (NIST KW, \
                      OpenSSL's id-aes*-wrap) by default, for keys of 16 bytes or more in multiples of 8; or with \
                      padding=rfc5649 (KWP, id-aes*-wrap-pad) for any length from 1 byte. key is the 16-, 24- or \
                      32-byte key-encryption key. The output is 8 bytes longer than the input (rounded up to 8 \
                      for KWP). Used in JWE (A128KW...), CMS, PKCS#11 and cloud key managers.",
        args: KW_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| key_wrap(v, a, true)),
    },
    OpDef {
        name: "aes_key_unwrap",
        category: Category::Crypto,
        description: "Unwrap a key wrapped with AES Key Wrap (see aes_key_wrap). Fails if the integrity check \
                      doesn't pass, which means the wrong key-encryption key, the wrong padding setting or altered \
                      data.",
        args: KW_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| key_wrap(v, a, false)),
    },
    OpDef {
        name: "fernet_encrypt",
        category: Category::Crypto,
        description: "Encrypt into a Fernet token, as Python's cryptography.fernet makes: AES-128-CBC with \
                      HMAC-SHA256, written as URL-safe base64. key is the 32-byte Fernet key (URL-safe base64 by \
                      default, as Fernet.generate_key() prints it). iv is random unless given (16 bytes); timestamp \
                      is the Unix time recorded in the token, the current time unless given. Fixing both gives the \
                      same token every time, for tests.",
        args: &[
            ArgSpec::text_req("key", "Fernet key: 32 bytes"),
            ArgSpec::choice("key_format", KEY_FORMATS, "base64", "How the key is written"),
            ArgSpec::text("iv", "", "IV: 16 bytes; random when empty"),
            ArgSpec::choice("iv_format", KEY_FORMATS, "hex", "How the IV is written"),
            ArgSpec {
                name: "timestamp",
                kind: ArgKind::Int,
                default: Dflt::Null,
                help: "Unix time to record; now when empty",
            },
        ],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(fernet_encrypt),
    },
    OpDef {
        name: "fernet_decrypt",
        category: Category::Crypto,
        description: "Decrypt a Fernet token (see fernet_encrypt). The HMAC is checked in constant time before \
                      anything is decrypted. ttl=N refuses tokens older than N seconds (or more than 60 seconds in \
                      the future), as Fernet.decrypt(token, ttl) does; by default age isn't checked. \
                      output=map gives {plaintext, timestamp, iv} instead of the plaintext alone.",
        args: &[
            ArgSpec::text_req("key", "Fernet key: 32 bytes"),
            ArgSpec::choice("key_format", KEY_FORMATS, "base64", "How the key is written"),
            ArgSpec { name: "ttl", kind: ArgKind::Int, default: Dflt::Null, help: "Maximum age in seconds" },
            ArgSpec::choice("output", &["plaintext", "map"], "plaintext", "What to return"),
        ],
        input: Kind::Text,
        output: Kind::Any,
        run: Runner::Sync(fernet_decrypt),
    },
];

const KW_ARGS: &[ArgSpec] = &[
    ArgSpec::text_req("key", "Key-encryption key: 16, 24 or 32 bytes"),
    ArgSpec::choice("key_format", KEY_FORMATS, "hex", "How the key-encryption key is written"),
    ArgSpec::choice("padding", &["none", "rfc5649"], "none", "RFC 3394 (none) or RFC 5649 (KWP)"),
];

fn rc4(v: Value, a: &Args) -> Result<Value> {
    let key = key_bytes(a, "key", "key_format")?;
    if key.is_empty() || key.len() > 256 {
        return Err(Error::Arg(format!("RC4 needs a 1- to 256-byte key, got {} bytes", key.len())));
    }
    let drop = a.int("drop");
    if !(0..=1 << 24).contains(&drop) {
        return Err(Error::Arg("drop must be between 0 and 16777216".into()));
    }
    let mut s: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
        s.swap(i, j as usize);
    }
    let (mut i, mut j) = (0u8, 0u8);
    let mut next = || {
        i = i.wrapping_add(1);
        j = j.wrapping_add(s[i as usize]);
        s.swap(i as usize, j as usize);
        s[s[i as usize].wrapping_add(s[j as usize]) as usize]
    };
    for _ in 0..drop {
        next();
    }
    let mut data = v.into_bytes();
    for b in &mut data {
        *b ^= next();
    }
    Ok(Value::Bytes(data))
}

/// The Salsa20 double rounds over `x`, without the final addition.
fn salsa_rounds(x: &mut [u32; 16], rounds: usize) {
    fn qr(x: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
        x[b] ^= x[a].wrapping_add(x[d]).rotate_left(7);
        x[c] ^= x[b].wrapping_add(x[a]).rotate_left(9);
        x[d] ^= x[c].wrapping_add(x[b]).rotate_left(13);
        x[a] ^= x[d].wrapping_add(x[c]).rotate_left(18);
    }
    for _ in 0..rounds / 2 {
        qr(x, 0, 4, 8, 12);
        qr(x, 5, 9, 13, 1);
        qr(x, 10, 14, 2, 6);
        qr(x, 15, 3, 7, 11);
        qr(x, 0, 1, 2, 3);
        qr(x, 5, 6, 7, 4);
        qr(x, 10, 11, 8, 9);
        qr(x, 15, 12, 13, 14);
    }
}

fn le_words<const N: usize>(b: &[u8]) -> [u32; N] {
    std::array::from_fn(|i| u32::from_le_bytes(b[4 * i..4 * i + 4].try_into().expect("4 bytes")))
}

/// The initial Salsa20 state: constants, key (16 bytes repeated, or 32) and
/// the 16 bytes at positions 6..10 (nonce and counter, or HSalsa20's input).
fn salsa_state(key: &[u8], middle: &[u8; 16]) -> [u32; 16] {
    let (k1, k2, c): (&[u8], &[u8], &[u8; 16]) =
        if key.len() == 16 { (key, key, b"expand 16-byte k") } else { (&key[..16], &key[16..], b"expand 32-byte k") };
    let (c, k1, k2, m) = (le_words::<4>(c), le_words::<4>(k1), le_words::<4>(k2), le_words::<4>(middle));
    [c[0], k1[0], k1[1], k1[2], k1[3], c[1], m[0], m[1], m[2], m[3], c[2], k2[0], k2[1], k2[2], k2[3], c[3]]
}

fn salsa20(v: Value, a: &Args) -> Result<Value> {
    let key = key_bytes(a, "key", "key_format")?;
    let nonce = key_bytes(a, "nonce", "nonce_format")?;
    let rounds: usize = a.str("rounds").parse().map_err(|_| Error::Arg("rounds must be 20, 12 or 8".into()))?;
    let counter = a.int("counter");
    let counter = u64::try_from(counter).map_err(|_| Error::Arg("counter must not be negative".into()))?;
    let (key, nonce8) = match nonce.len() {
        8 => {
            if key.len() != 16 && key.len() != 32 {
                return Err(Error::Arg(format!("Salsa20 needs a 16- or 32-byte key, got {} bytes", key.len())));
            }
            (key, nonce)
        }
        24 => {
            if key.len() != 32 {
                return Err(Error::Arg(format!("XSalsa20 needs a 32-byte key, got {} bytes", key.len())));
            }
            // HSalsa20: a subkey from the key and the first 16 nonce bytes.
            let mut x = salsa_state(&key, nonce[..16].try_into().expect("16 bytes"));
            salsa_rounds(&mut x, rounds);
            let sub: Vec<u8> = [0, 5, 10, 15, 6, 7, 8, 9].iter().flat_map(|&i| x[i].to_le_bytes()).collect();
            (sub, nonce[16..].to_vec())
        }
        n => return Err(Error::Arg(format!("salsa20 needs an 8-byte (Salsa20) or 24-byte (XSalsa20) nonce, got {n}"))),
    };
    let mut data = v.into_bytes();
    for (i, chunk) in data.chunks_mut(64).enumerate() {
        let mut middle = [0u8; 16];
        middle[..8].copy_from_slice(&nonce8);
        middle[8..].copy_from_slice(&counter.wrapping_add(i as u64).to_le_bytes());
        let init = salsa_state(&key, &middle);
        let mut x = init;
        salsa_rounds(&mut x, rounds);
        let stream: Vec<u8> = x.iter().zip(&init).flat_map(|(a, b)| a.wrapping_add(*b).to_le_bytes()).collect();
        for (b, k) in chunk.iter_mut().zip(stream) {
            *b ^= k;
        }
    }
    Ok(Value::Bytes(data))
}

fn key_wrap(v: Value, a: &Args, wrap: bool) -> Result<Value> {
    use aes::{Aes128, Aes192, Aes256};
    use aes_kw::{AesKw, AesKwp};
    use cipher::KeyInit;
    let kek = key_bytes(a, "key", "key_format")?;
    if ![16, 24, 32].contains(&kek.len()) {
        return Err(Error::Arg(format!("AES key wrap needs a 16-, 24- or 32-byte key, got {} bytes", kek.len())));
    }
    let data = v.into_bytes();
    let pad = a.str("padding") == "rfc5649";
    if wrap && !pad && (data.len() < 16 || !data.len().is_multiple_of(8)) {
        return Err(Error::op(format!(
            "RFC 3394 key wrap needs at least 16 bytes in multiples of 8, got {}; use padding=rfc5649 for other lengths",
            data.len()
        )));
    }
    if wrap && data.is_empty() {
        return Err(Error::op("there is no key to wrap"));
    }
    let failed = || {
        Error::op(
            "AES key unwrap failed: the integrity check doesn't match (wrong key or padding setting, or altered data)",
        )
    };
    if !wrap && (data.len() < 16 || !data.len().is_multiple_of(8)) {
        return Err(Error::op(format!("a wrapped key is at least 16 bytes in multiples of 8, got {}", data.len())));
    }
    let mut buf = vec![0u8; if wrap { data.len().div_ceil(8) * 8 + 8 } else { data.len() - 8 }];
    macro_rules! go {
        ($c:ty) => {
            if pad {
                let kw = AesKwp::<$c>::new_from_slice(&kek).expect("length checked");
                if wrap {
                    kw.wrap_key(&data, &mut buf).map(<[u8]>::len)
                } else {
                    kw.unwrap_key(&data, &mut buf).map(<[u8]>::len)
                }
            } else {
                let kw = AesKw::<$c>::new_from_slice(&kek).expect("length checked");
                if wrap {
                    kw.wrap_key(&data, &mut buf).map(<[u8]>::len)
                } else {
                    kw.unwrap_key(&data, &mut buf).map(<[u8]>::len)
                }
            }
        };
    }
    let n = match kek.len() {
        16 => go!(Aes128),
        24 => go!(Aes192),
        _ => go!(Aes256),
    };
    let n = n.map_err(|_| if wrap { Error::op("AES key wrap failed") } else { failed() })?;
    buf.truncate(n);
    Ok(Value::Bytes(buf))
}

fn fernet_key(a: &Args) -> Result<Vec<u8>> {
    let key = key_bytes(a, "key", "key_format")?;
    if key.len() != 32 {
        return Err(Error::Arg(format!(
            "a Fernet key is 32 bytes (44 characters of URL-safe base64), got {} bytes",
            key.len()
        )));
    }
    Ok(key)
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

fn fernet_encrypt(v: Value, a: &Args) -> Result<Value> {
    use cipher::block_padding::Pkcs7;
    use cipher::{BlockModeEncrypt, KeyIvInit};
    let key = fernet_key(a)?;
    let mut iv = key_bytes(a, "iv", "iv_format")?;
    if iv.is_empty() {
        iv = vec![0; 16];
        getrandom::fill(&mut iv).map_err(|e| Error::op(format!("no randomness for the IV: {e}")))?;
    } else if iv.len() != 16 {
        return Err(Error::Arg(format!("Fernet needs a 16-byte IV, got {} bytes", iv.len())));
    }
    let ts = match a.get("timestamp") {
        Value::Int(t) => *t,
        _ => now(),
    };
    let ts = u64::try_from(ts).map_err(|_| Error::Arg("timestamp must not be negative".into()))?;
    let ct = cbc::Encryptor::<aes::Aes128>::new_from_slices(&key[16..], &iv)
        .expect("lengths checked")
        .encrypt_padded_vec::<Pkcs7>(&v.into_bytes());
    let mut token = Vec::with_capacity(25 + ct.len() + 32);
    token.push(0x80);
    token.extend_from_slice(&ts.to_be_bytes());
    token.extend_from_slice(&iv);
    token.extend_from_slice(&ct);
    let mac = super::digests::hmac("sha256", &key[..16], &token)?;
    token.extend_from_slice(&mac);
    Ok(Value::Text(BASE64URL.encode(&token)))
}

fn fernet_decrypt(v: Value, a: &Args) -> Result<Value> {
    use cipher::block_padding::Pkcs7;
    use cipher::{BlockModeDecrypt, KeyIvInit};
    use subtle::ConstantTimeEq;
    let key = fernet_key(a)?;
    let text = v.into_text()?;
    let t: String = text.chars().filter(|c| !c.is_whitespace() && *c != '=').collect();
    let t = t.replace('+', "-").replace('/', "_");
    let padded = format!("{t}{}", "=".repeat((4 - t.len() % 4) % 4));
    let token = BASE64URL.decode(padded.as_bytes()).map_err(|_| Error::op("not a Fernet token: bad base64"))?;
    if token.len() < 1 + 8 + 16 + 16 + 32 || !(token.len() - 57).is_multiple_of(16) {
        return Err(Error::op(format!("not a Fernet token: {} bytes is the wrong length", token.len())));
    }
    if token[0] != 0x80 {
        return Err(Error::op(format!("not a Fernet token: version byte {:#04x}, expected 0x80", token[0])));
    }
    let (body, mac) = token.split_at(token.len() - 32);
    let want = super::digests::hmac("sha256", &key[..16], body)?;
    if !bool::from(want.ct_eq(mac)) {
        return Err(Error::op("Fernet token is invalid: the HMAC doesn't match (wrong key or altered token)"));
    }
    let ts = i64::from_be_bytes(body[1..9].try_into().expect("8 bytes"));
    let iv = &body[9..25];
    if let Value::Int(ttl) = a.get("ttl") {
        let now = now();
        if ts.saturating_add(*ttl) < now {
            return Err(Error::op(format!("Fernet token has expired: it is {} seconds old, ttl={ttl}", now - ts)));
        }
        if ts > now.saturating_add(60) {
            return Err(Error::op("Fernet token is from the future (more than 60 seconds ahead of the clock)"));
        }
    }
    let plain = cbc::Decryptor::<aes::Aes128>::new_from_slices(&key[16..], iv)
        .expect("lengths checked")
        .decrypt_padded_vec::<Pkcs7>(&body[25..])
        .map_err(|_| Error::op("Fernet token is invalid: bad padding"))?;
    Ok(if a.str("output") == "map" {
        Value::Map(BTreeMap::from([
            ("plaintext".into(), Value::Bytes(plain)),
            ("timestamp".into(), Value::Int(ts)),
            ("iv".into(), Value::Bytes(iv.to_vec())),
        ]))
    } else {
        Value::Bytes(plain)
    })
}

#[cfg(test)]
mod tests {
    use crate::ops::test_util::{op, try_op};
    use crate::value::Value;

    fn hex(s: &str) -> Value {
        Value::Bytes(data_encoding::HEXLOWER.decode(s.as_bytes()).unwrap())
    }

    fn to_hex(v: Value) -> String {
        data_encoding::HEXLOWER.encode(&v.into_bytes())
    }

    fn args(pairs: &[(&'static str, &str)]) -> Vec<(&'static str, Value)> {
        pairs.iter().map(|(k, v)| (*k, Value::from(*v))).collect()
    }

    #[test]
    fn rc4_vectors() {
        // RFC 6229 (key 0102030405, offsets 0 and 768) and the Wikipedia example.
        let a = args(&[("key", "0102030405"), ("key_format", "hex")]);
        assert_eq!(to_hex(op("rc4", hex(&"00".repeat(16)), &a)), "b2396305f03dc027ccc3524a0a1118a8");
        let mut d = a.clone();
        d.push(("drop", Value::Int(768)));
        assert_eq!(to_hex(op("rc4", hex(&"00".repeat(16)), &d)), "eb62638d4f0ba1fe9fca20e05bf8ff2b");
        let ct = op("rc4", "Plaintext", &args(&[("key", "Key")]));
        assert_eq!(to_hex(ct.clone()), "bbf316e8d940af0ad3");
        assert_eq!(op("rc4", ct, &args(&[("key", "Key")])).into_bytes(), b"Plaintext");
        assert!(try_op("rc4", "x", &args(&[("key", "")])).is_err());
    }

    #[test]
    fn salsa20_vectors() {
        // XSalsa20 from the salsa20 crate's tests.
        let a = args(&[
            ("key", "this is 32-byte key for xsalsa20"),
            ("key_format", "text"),
            ("nonce", "24-byte nonce for xsalsa"),
            ("nonce_format", "text"),
        ]);
        assert_eq!(to_hex(op("salsa20", "Hello world!", &a)), "002d4513843fc240c401e541");
        // Reduced rounds and XSalsa, made with the salsa20 crate 0.11 (key 00..1f,
        // nonce 64..6b or c8..df, from block 3; 150 zero bytes, first 32 shown).
        let key: String = (0u8..32).map(|b| format!("{b:02x}")).collect();
        let n8: String = (100u8..108).map(|b| format!("{b:02x}")).collect();
        let n24: String = (200u8..224).map(|b| format!("{b:02x}")).collect();
        for (nonce, rounds, want) in [
            (&n8, "20", "ad29a211f33f31d74974d4cddb7109540f8ca73eb909bb90aba85a9308cb125d"),
            (&n8, "12", "e4eee1d84b98e5797c55e8d56009b6b895888a0d0b383e22352a35398868b8d4"),
            (&n8, "8", "546dde6fe0f84cf925439a3b01ab0d3081c0117a5949c814c5978255b5c40bd9"),
            (&n24, "12", "f414fa2e20a3253417a7f5dfdab99a0130f9c00ae5538ee26de5bbbd24f17088"),
            (&n24, "8", "ee30933ea48fa9b97cabe9a249389afb869e463b484380d2fc753df501ead802"),
        ] {
            let mut a = args(&[("key", &key), ("nonce", nonce), ("rounds", rounds)]);
            a.push(("counter", Value::Int(3)));
            let out = to_hex(op("salsa20", hex(&"00".repeat(150)), &a));
            assert_eq!(out.len(), 300);
            assert!(out.starts_with(want), "{rounds} {out}");
        }
        assert!(try_op("salsa20", "x", &args(&[("key", &"00".repeat(16)), ("nonce", &"00".repeat(24))])).is_err());
        assert!(try_op("salsa20", "x", &args(&[("key", &"00".repeat(32)), ("nonce", &"00".repeat(12))])).is_err());
    }

    #[test]
    fn aes_key_wrap_vectors() {
        // RFC 3394 4.1 and RFC 5649 section 6.
        let a = args(&[("key", "000102030405060708090a0b0c0d0e0f")]);
        let wrapped = "1fa68b0a8112b447aef34bd8fb5a7b829d3e862371d2cfe5";
        assert_eq!(to_hex(op("aes_key_wrap", hex("00112233445566778899aabbccddeeff"), &a)), wrapped);
        assert_eq!(to_hex(op("aes_key_unwrap", hex(wrapped), &a)), "00112233445566778899aabbccddeeff");
        let mut bad = wrapped.to_string();
        bad.replace_range(0..2, "00");
        assert!(try_op("aes_key_unwrap", hex(&bad), &a).unwrap_err().to_string().contains("integrity"));
        assert!(try_op("aes_key_wrap", hex("0011"), &a).unwrap_err().to_string().contains("rfc5649"));
        let p = args(&[("key", "5840df6e29b02af1ab493b705bf16ea1ae8338f4dcc176a8"), ("padding", "rfc5649")]);
        for (key, want) in [
            (
                "c37b7e6492584340bed12207808941155068f738",
                "138bdeaa9b8fa7fc61f97742e72248ee5ae6ae5360d1ae6a5f54f373fa543b6a",
            ),
            ("466f7250617369", "afbeb0f07dfbf5419200f2ccb50bb24f"),
        ] {
            assert_eq!(to_hex(op("aes_key_wrap", hex(key), &p)), want);
            assert_eq!(to_hex(op("aes_key_unwrap", hex(want), &p)), key);
        }
    }

    #[test]
    fn fernet_spec_vector() {
        // The Fernet spec's generate.json: "hello" at 1985-10-26T01:20:00-07:00.
        let key = "cw_0x689RpI-jtRR7oE8h_eQsKImvJapLeSbXpwF4e4=";
        let token =
            "gAAAAAAdwJ6wAAECAwQFBgcICQoLDA0ODy021cpGVWKZ_eEwCGM4BLLF_5CV9dOPmrhuVUPgJobwOz7JcbmrR64jVmpU4IwqDA==";
        let mut a = args(&[("key", key), ("iv", "000102030405060708090a0b0c0d0e0f")]);
        a.push(("timestamp", Value::Int(499_162_800)));
        assert_eq!(op("fernet_encrypt", "hello", &a), Value::from(token));
        assert_eq!(op("fernet_decrypt", token, &args(&[("key", key)])).into_bytes(), b"hello");
        let m = op("fernet_decrypt", token, &args(&[("key", key), ("output", "map")])).into_map().unwrap();
        assert_eq!(m["timestamp"], Value::Int(499_162_800));
        // That token is long expired, a changed byte fails the HMAC, and a fresh
        // token round-trips under a ttl.
        let mut ttl = args(&[("key", key)]);
        ttl.push(("ttl", Value::Int(60)));
        assert!(try_op("fernet_decrypt", token, &ttl).unwrap_err().to_string().contains("expired"));
        let bad = token.replacen("gAAAAAAd", "gAAAAAAe", 1);
        assert!(
            try_op("fernet_decrypt", bad.as_str(), &args(&[("key", key)])).unwrap_err().to_string().contains("HMAC")
        );
        let fresh = op("fernet_encrypt", "hi", &args(&[("key", key)]));
        assert_eq!(op("fernet_decrypt", fresh, &ttl).into_bytes(), b"hi");
        assert!(
            try_op("fernet_encrypt", "x", &args(&[("key", "c2hvcnQ=")])).unwrap_err().to_string().contains("32 bytes")
        );
    }
}
