//! Cryptography: AES, DES and JSON Web Tokens.

use std::collections::BTreeMap;

use data_encoding::{BASE64, BASE64URL_NOPAD, HEXLOWER_PERMISSIVE};
use hmac::{KeyInit, Mac, SimpleHmac};

use super::prelude::*;

const KEY_FORMATS: &[&str] = &["text", "hex", "base64"];

const AES_ARGS: &[ArgSpec] = &[
    ArgSpec::text_req("key", "Key: 16, 24 or 32 bytes"),
    ArgSpec::choice("key_format", KEY_FORMATS, "hex", "How the key is written"),
    ArgSpec::choice("mode", &["CBC", "ECB", "CTR", "GCM"], "CBC", "Block cipher mode"),
    ArgSpec::text("iv", "", "IV / nonce: 16 bytes (CBC, CTR), 12 (GCM), none for ECB"),
    ArgSpec::choice("iv_format", KEY_FORMATS, "hex", "How the IV is written"),
    ArgSpec::choice("padding", &["pkcs7", "none"], "pkcs7", "Padding for CBC and ECB"),
    ArgSpec::text("aad", "", "Additional authenticated data for GCM"),
    ArgSpec::choice("aad_format", KEY_FORMATS, "text", "How the aad is written"),
];

const DES_ARGS: &[ArgSpec] = &[
    ArgSpec::text_req("key", "Key: 8 bytes (DES), 16 or 24 (Triple DES)"),
    ArgSpec::choice("key_format", KEY_FORMATS, "hex", "How the key is written"),
    ArgSpec::choice("mode", &["CBC", "ECB"], "CBC", "Block cipher mode"),
    ArgSpec::text("iv", "", "IV: 8 bytes for CBC"),
    ArgSpec::choice("iv_format", KEY_FORMATS, "hex", "How the IV is written"),
    ArgSpec::choice("padding", &["pkcs7", "none"], "pkcs7", "Padding"),
];

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "aes_encrypt",
        category: Category::Crypto,
        description: "Encrypt with AES (128, 192 or 256 bits, from the key length). CBC and ECB pad with PKCS#7 \
                      unless padding=none; CTR uses the IV as a 128-bit big-endian counter; GCM takes a 12-byte IV \
                      and appends the 16-byte tag to the ciphertext (as OpenSSL, Go and WebCrypto do).",
        args: AES_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| aes(v, a, true)),
    },
    OpDef {
        name: "aes_decrypt",
        category: Category::Crypto,
        description: "Decrypt AES (see aes_encrypt). For GCM the input is ciphertext then the 16-byte tag, \
                      and decryption fails if the tag doesn't match.",
        args: AES_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| aes(v, a, false)),
    },
    OpDef {
        name: "des_encrypt",
        category: Category::Crypto,
        description: "Encrypt with DES (8-byte key) or Triple DES (16- or 24-byte key, EDE). \
                      CBC and ECB, padded with PKCS#7 unless padding=none. DES is broken; use it only for old data.",
        args: DES_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| des(v, a, true)),
    },
    OpDef {
        name: "des_decrypt",
        category: Category::Crypto,
        description: "Decrypt DES or Triple DES (see des_encrypt).",
        args: DES_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| des(v, a, false)),
    },
    OpDef {
        name: "jwt_decode",
        category: Category::Crypto,
        description: "Split a JSON Web Token into {header, payload, signature} without checking the signature. \
                      The signature is left as base64url text.",
        args: &[],
        input: Kind::Text,
        output: Kind::Map,
        run: Runner::Sync(jwt_decode),
    },
    OpDef {
        name: "jwt_verify",
        category: Category::Crypto,
        description: "Check an HMAC-signed JSON Web Token (HS256, HS384 or HS512) and return its payload; \
                      fails if the signature doesn't match. Times (exp, nbf) are not checked. \
                      Use in a condition with `try` or `if (try { jwt_verify(...) })`.",
        args: &[
            ArgSpec::text_req("secret", "Shared secret"),
            ArgSpec::choice("secret_format", KEY_FORMATS, "text", "How the secret is written"),
        ],
        input: Kind::Text,
        output: Kind::Any,
        run: Runner::Sync(jwt_verify),
    },
    OpDef {
        name: "jwt_sign",
        category: Category::Crypto,
        description: "Make a JSON Web Token from a payload (a map, or JSON text), signed with HMAC; \
                      `none` makes an unsigned token.",
        args: &[
            ArgSpec::text("secret", "", "Shared secret"),
            ArgSpec::choice("secret_format", KEY_FORMATS, "text", "How the secret is written"),
            ArgSpec::choice("algorithm", &["HS256", "HS384", "HS512", "none"], "HS256", "Signature algorithm"),
        ],
        input: Kind::Any,
        output: Kind::Text,
        run: Runner::Sync(jwt_sign),
    },
];

/// Decode a key or IV argument written as text, hex or base64 (standard or URL-safe).
pub(crate) fn key_bytes(a: &Args, name: &str, format_arg: &str) -> Result<Vec<u8>> {
    let s = a.str(name);
    let bad = |what: &str| Error::Arg(format!("`{name}` is not valid {what}"));
    match a.str(format_arg) {
        "hex" => HEXLOWER_PERMISSIVE.decode(s.replace([' ', ':'], "").as_bytes()).map_err(|_| bad("hex")),
        "base64" => {
            let t: String = s.chars().filter(|c| !c.is_whitespace() && *c != '=').collect();
            let t = t.replace('-', "+").replace('_', "/");
            let padded = format!("{t}{}", "=".repeat((4 - t.len() % 4) % 4));
            BASE64.decode(padded.as_bytes()).map_err(|_| bad("base64"))
        }
        _ => Ok(s.as_bytes().to_vec()),
    }
}

fn check_len(what: &str, got: usize, want: &[usize], cipher: &str) -> Result<()> {
    if want.contains(&got) {
        return Ok(());
    }
    let list = want.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
    Err(Error::Arg(format!("{cipher} needs a {list}-byte {what}, got {got} bytes")))
}

/// CBC or ECB with a concrete block cipher.
macro_rules! block_mode {
    ($c:ty, $mode:expr, $enc:expr, $key:expr, $iv:expr, $data:expr, $pad:expr) => {{
        use cipher::block_padding::{NoPadding, Pkcs7};
        use cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyInit, KeyIvInit};
        let bad_pad = || Error::op("decryption failed: bad padding (wrong key or IV, or try padding=none)");
        match ($mode, $enc, $pad) {
            ("CBC", true, true) => cbc::Encryptor::<$c>::new_from_slices($key, $iv)
                .expect("lengths checked")
                .encrypt_padded_vec::<Pkcs7>($data),
            ("CBC", true, false) => cbc::Encryptor::<$c>::new_from_slices($key, $iv)
                .expect("lengths checked")
                .encrypt_padded_vec::<NoPadding>($data),
            ("CBC", false, true) => cbc::Decryptor::<$c>::new_from_slices($key, $iv)
                .expect("lengths checked")
                .decrypt_padded_vec::<Pkcs7>($data)
                .map_err(|_| bad_pad())?,
            ("CBC", false, false) => cbc::Decryptor::<$c>::new_from_slices($key, $iv)
                .expect("lengths checked")
                .decrypt_padded_vec::<NoPadding>($data)
                .map_err(|_| bad_pad())?,
            (_, true, true) => {
                ecb::Encryptor::<$c>::new_from_slice($key).expect("lengths checked").encrypt_padded_vec::<Pkcs7>($data)
            }
            (_, true, false) => ecb::Encryptor::<$c>::new_from_slice($key)
                .expect("lengths checked")
                .encrypt_padded_vec::<NoPadding>($data),
            (_, false, true) => ecb::Decryptor::<$c>::new_from_slice($key)
                .expect("lengths checked")
                .decrypt_padded_vec::<Pkcs7>($data)
                .map_err(|_| bad_pad())?,
            (_, false, false) => ecb::Decryptor::<$c>::new_from_slice($key)
                .expect("lengths checked")
                .decrypt_padded_vec::<NoPadding>($data)
                .map_err(|_| bad_pad())?,
        }
    }};
}

/// Check the IV and, without padding or when decrypting, the data length.
fn check_block_args(
    cipher: &str,
    mode: &str,
    enc: bool,
    pad: bool,
    block: usize,
    iv: &[u8],
    data: &[u8],
) -> Result<()> {
    if mode == "CBC" {
        check_len("IV", iv.len(), &[block], &format!("{cipher}-CBC"))?;
    }
    if (!enc || !pad) && !data.len().is_multiple_of(block) {
        let what = if enc { "without padding, the input" } else { "the ciphertext" };
        return Err(Error::op(format!(
            "{cipher}-{mode}: {what} must be a multiple of {block} bytes, got {}",
            data.len()
        )));
    }
    Ok(())
}

fn aes(v: Value, a: &Args, enc: bool) -> Result<Value> {
    use aes::{Aes128, Aes192, Aes256};
    let key = key_bytes(a, "key", "key_format")?;
    let iv = key_bytes(a, "iv", "iv_format")?;
    let data = v.into_bytes();
    let mode = a.str("mode");
    check_len("key", key.len(), &[16, 24, 32], "AES")?;
    let out = match mode {
        "CTR" => {
            use cipher::{KeyIvInit, StreamCipher};
            check_len("IV", iv.len(), &[16], "AES-CTR")?;
            let mut buf = data;
            match key.len() {
                16 => ctr::Ctr128BE::<Aes128>::new_from_slices(&key, &iv)
                    .expect("lengths checked")
                    .apply_keystream(&mut buf),
                24 => ctr::Ctr128BE::<Aes192>::new_from_slices(&key, &iv)
                    .expect("lengths checked")
                    .apply_keystream(&mut buf),
                _ => ctr::Ctr128BE::<Aes256>::new_from_slices(&key, &iv)
                    .expect("lengths checked")
                    .apply_keystream(&mut buf),
            }
            buf
        }
        "GCM" => {
            use aes_gcm::aead::{Aead, KeyInit, Payload};
            use aes_gcm::{AesGcm, Nonce, aead::consts::U12};
            check_len("IV", iv.len(), &[12], "AES-GCM")?;
            let nonce = Nonce::<U12>::try_from(iv.as_slice()).expect("length checked");
            let aad = key_bytes(a, "aad", "aad_format")?;
            let payload = Payload { msg: &data, aad: &aad };
            let res = match (key.len(), enc) {
                (16, true) => AesGcm::<Aes128, U12>::new_from_slice(&key).expect("checked").encrypt(&nonce, payload),
                (16, false) => AesGcm::<Aes128, U12>::new_from_slice(&key).expect("checked").decrypt(&nonce, payload),
                (24, true) => AesGcm::<Aes192, U12>::new_from_slice(&key).expect("checked").encrypt(&nonce, payload),
                (24, false) => AesGcm::<Aes192, U12>::new_from_slice(&key).expect("checked").decrypt(&nonce, payload),
                (_, true) => AesGcm::<Aes256, U12>::new_from_slice(&key).expect("checked").encrypt(&nonce, payload),
                (_, false) => AesGcm::<Aes256, U12>::new_from_slice(&key).expect("checked").decrypt(&nonce, payload),
            };
            res.map_err(|_| {
                Error::op("AES-GCM decryption failed: the tag doesn't match (wrong key, IV or aad, or altered data)")
            })?
        }
        _ => {
            let pad = a.str("padding") == "pkcs7";
            check_block_args("AES", mode, enc, pad, 16, &iv, &data)?;
            match key.len() {
                16 => block_mode!(Aes128, mode, enc, &key, &iv, &data, pad),
                24 => block_mode!(Aes192, mode, enc, &key, &iv, &data, pad),
                _ => block_mode!(Aes256, mode, enc, &key, &iv, &data, pad),
            }
        }
    };
    Ok(Value::Bytes(out))
}

fn des(v: Value, a: &Args, enc: bool) -> Result<Value> {
    use des::{Des, TdesEde2, TdesEde3};
    let key = key_bytes(a, "key", "key_format")?;
    let iv = key_bytes(a, "iv", "iv_format")?;
    let data = v.into_bytes();
    let mode = a.str("mode");
    let pad = a.str("padding") == "pkcs7";
    check_len("key", key.len(), &[8, 16, 24], "DES")?;
    check_block_args(if key.len() == 8 { "DES" } else { "3DES" }, mode, enc, pad, 8, &iv, &data)?;
    let out = match key.len() {
        8 => block_mode!(Des, mode, enc, &key, &iv, &data, pad),
        16 => block_mode!(TdesEde2, mode, enc, &key, &iv, &data, pad),
        _ => block_mode!(TdesEde3, mode, enc, &key, &iv, &data, pad),
    };
    Ok(Value::Bytes(out))
}

fn b64url_decode(part: &str, what: &str) -> Result<Vec<u8>> {
    BASE64URL_NOPAD
        .decode(part.trim_end_matches('=').as_bytes())
        .map_err(|_| Error::op(format!("JWT {what} is not valid base64url")))
}

fn json_part(part: &str, what: &str) -> Result<Value> {
    let bytes = b64url_decode(part, what)?;
    serde_json::from_slice(&bytes).map(Value::from_json).map_err(|e| Error::op(format!("JWT {what} is not JSON: {e}")))
}

struct Token<'a> {
    signing_input: &'a str,
    header: Value,
    payload: Value,
    signature: &'a str,
}

fn split(token: &str) -> Result<Token<'_>> {
    let token = token.trim();
    let token = token.strip_prefix("Bearer ").unwrap_or(token).trim();
    let parts: Vec<&str> = token.split('.').collect();
    let [h, p, s] = parts[..] else {
        return Err(Error::op(format!(
            "a JWT has three parts separated by dots, this has {} (encrypted JWE tokens, with five, aren't supported)",
            parts.len()
        )));
    };
    Ok(Token {
        signing_input: &token[..h.len() + 1 + p.len()],
        header: json_part(h, "header")?,
        payload: json_part(p, "payload")?,
        signature: s,
    })
}

fn jwt_decode(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let t = split(&s)?;
    Ok(Value::Map(BTreeMap::from([
        ("header".into(), t.header),
        ("payload".into(), t.payload),
        ("signature".into(), Value::Text(t.signature.to_string())),
    ])))
}

fn hmac_sign(alg: &str, key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    macro_rules! mac {
        ($d:ty) => {{
            let mut m = <SimpleHmac<$d> as KeyInit>::new_from_slice(key).expect("HMAC takes keys of any length");
            m.update(data);
            m.finalize().into_bytes().to_vec()
        }};
    }
    Ok(match alg {
        "HS256" => mac!(sha2::Sha256),
        "HS384" => mac!(sha2::Sha384),
        "HS512" => mac!(sha2::Sha512),
        "none" => vec![],
        other => {
            return Err(Error::op(format!(
                "JWT algorithm {other:?} isn't supported for signing or checking (only HS256, HS384, HS512); jwt_decode still reads it"
            )));
        }
    })
}

/// Compare without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn jwt_verify(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let t = split(&s)?;
    let alg = match &t.header {
        Value::Map(m) => match m.get("alg") {
            Some(Value::Text(alg)) => alg.clone(),
            _ => return Err(Error::op("JWT header has no \"alg\"")),
        },
        _ => return Err(Error::op("JWT header is not a JSON object")),
    };
    if alg == "none" {
        return Err(Error::op("JWT is unsigned (alg \"none\")"));
    }
    let want = hmac_sign(&alg, &key_bytes(a, "secret", "secret_format")?, t.signing_input.as_bytes())?;
    let got = b64url_decode(t.signature, "signature")?;
    if !same(&want, &got) {
        return Err(Error::op("JWT signature doesn't match"));
    }
    Ok(t.payload)
}

fn jwt_sign(v: Value, a: &Args) -> Result<Value> {
    let payload = match v {
        Value::Map(_) => v.to_json(),
        other => {
            let s = other.into_text()?;
            serde_json::from_str(&s).map_err(|e| Error::op(format!("payload is not JSON: {e}")))?
        }
    };
    let alg = a.str("algorithm");
    let header = serde_json::json!({ "alg": alg, "typ": "JWT" });
    let enc = |j: &serde_json::Value| BASE64URL_NOPAD.encode(j.to_string().as_bytes());
    let signing_input = format!("{}.{}", enc(&header), enc(&payload));
    let sig = hmac_sign(alg, &key_bytes(a, "secret", "secret_format")?, signing_input.as_bytes())?;
    Ok(Value::Text(format!("{signing_input}.{}", BASE64URL_NOPAD.encode(&sig))))
}

#[cfg(test)]
mod tests {
    use crate::ops::test_util::{op, try_op};
    use crate::value::Value;

    // The example token from jwt.io.
    const JWT_IO: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";

    fn json(v: &Value) -> String {
        v.to_json().to_string()
    }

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
    fn aes_known_answers() {
        // FIPS-197 appendix C.1 and C.3: one block, no padding.
        let pt = "00112233445566778899aabbccddeeff";
        for (key, ct) in [
            ("000102030405060708090a0b0c0d0e0f", "69c4e0d86a7b0430d8cdb78070b4c55a"),
            ("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f", "8ea2b7ca516745bfeafc49904b496089"),
        ] {
            let a = args(&[("key", key), ("mode", "ECB"), ("padding", "none")]);
            assert_eq!(to_hex(op("aes_encrypt", hex(pt), &a)), ct);
            assert_eq!(to_hex(op("aes_decrypt", hex(ct), &a)), pt);
        }
        // GCM spec (McGrew & Viega) test cases 2 and 4: ciphertext then tag.
        let a =
            args(&[("key", "00000000000000000000000000000000"), ("mode", "GCM"), ("iv", "000000000000000000000000")]);
        assert_eq!(
            to_hex(op("aes_encrypt", hex("00000000000000000000000000000000"), &a)),
            "0388dace60b6a392f328c2b971b2fe78ab6e47d42cec13bdf53a67b21257bddf"
        );
        let key = "feffe9928665731c6d6a8f9467308308";
        let pt = "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39";
        let ct = "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e0915bc94fbc3221a5db94fae95ae7121a47";
        let a = args(&[
            ("key", key),
            ("mode", "GCM"),
            ("iv", "cafebabefacedbaddecaf888"),
            ("aad", "feedfacedeadbeeffeedfacedeadbeefabaddad2"),
            ("aad_format", "hex"),
        ]);
        let enc = to_hex(op("aes_encrypt", hex(pt), &a));
        assert_eq!(enc, ct);
        assert_eq!(to_hex(op("aes_decrypt", hex(ct), &a)), pt);
        let a = args(&[("key", key), ("mode", "GCM"), ("iv", "cafebabefacedbaddecaf888")]);
        let enc = to_hex(op("aes_encrypt", hex(pt), &a));
        // A changed byte, the wrong aad or the wrong key fail.
        let mut bad = enc.clone();
        bad.replace_range(0..2, "00");
        assert!(try_op("aes_decrypt", hex(&bad), &a).unwrap_err().to_string().contains("tag"));
        let mut with_aad = a.clone();
        with_aad.push(("aad", "hello".into()));
        let sealed = op("aes_encrypt", hex(pt), &with_aad);
        assert!(try_op("aes_decrypt", sealed.clone(), &a).is_err());
        assert_eq!(to_hex(op("aes_decrypt", sealed, &with_aad)), pt);
    }

    #[test]
    fn aes_and_des_round_trips_and_errors() {
        let msg = "attack at dawn, bring snacks";
        for (op_enc, op_dec, key, iv) in [
            ("aes_encrypt", "aes_decrypt", "0123456789abcdef0123456789abcdef", "00112233445566778899aabbccddeeff"),
            ("des_encrypt", "des_decrypt", "0123456789abcdef", "0011223344556677"),
            ("des_encrypt", "des_decrypt", "0123456789abcdeffedcba98765432100123456789abcdef", "0011223344556677"),
        ] {
            for mode in ["CBC", "ECB"] {
                let a = args(&[("key", key), ("iv", iv), ("mode", mode)]);
                let ct = op(op_enc, msg, &a);
                assert_ne!(ct, Value::Bytes(msg.as_bytes().to_vec()));
                assert_eq!(op(op_dec, ct, &a).into_bytes(), msg.as_bytes());
            }
        }
        let a = args(&[
            ("key", "k".repeat(16).as_str()),
            ("key_format", "text"),
            ("iv", "i".repeat(16).as_str()),
            ("iv_format", "text"),
            ("mode", "CTR"),
        ]);
        let ct = op("aes_encrypt", msg, &a);
        assert_eq!(ct.clone().into_bytes().len(), msg.len());
        assert_eq!(op("aes_decrypt", ct, &a).into_bytes(), msg.as_bytes());

        let err = |name: &str, input: Value, a: &[(&'static str, &str)]| {
            try_op(name, input, &args(a)).unwrap_err().to_string()
        };
        assert!(err("aes_encrypt", "x".into(), &[("key", "00")]).contains("16, 24, 32-byte key"));
        assert!(err("aes_encrypt", "x".into(), &[("key", &"00".repeat(16))]).contains("IV"));
        assert!(
            err("aes_encrypt", "x".into(), &[("key", &"00".repeat(16)), ("mode", "ECB"), ("padding", "none")])
                .contains("multiple of 16")
        );
        assert!(
            err("aes_decrypt", hex(&"00".repeat(16)), &[("key", &"00".repeat(16)), ("mode", "ECB")])
                .contains("padding")
        );
        assert!(err("des_encrypt", "x".into(), &[("key", &"00".repeat(7))]).contains("8, 16, 24-byte key"));
        assert!(err("aes_encrypt", "x".into(), &[("key", "zz")]).contains("not valid hex"));
    }

    #[test]
    fn decodes_tokens() {
        let v = op("jwt_decode", format!("Bearer {JWT_IO}\n"), &[]);
        assert_eq!(
            json(&v),
            r#"{"header":{"alg":"HS256","typ":"JWT"},"payload":{"iat":1516239022,"name":"John Doe","sub":"1234567890"},"signature":"SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"}"#
        );
        assert!(try_op("jwt_decode", "a.b", &[]).unwrap_err().to_string().contains("three parts"));
        assert!(try_op("jwt_decode", "e30.!!.x", &[]).unwrap_err().to_string().contains("payload"));
    }

    #[test]
    fn verifies_hmac_signatures() {
        let secret = |s: &str| ("secret", Value::from(s));
        let v = op("jwt_verify", JWT_IO, &[secret("your-256-bit-secret")]);
        assert_eq!(json(&v), r#"{"iat":1516239022,"name":"John Doe","sub":"1234567890"}"#);
        let e = try_op("jwt_verify", JWT_IO, &[secret("wrong")]).unwrap_err();
        assert!(e.to_string().contains("doesn't match"), "{e}");
        // The same secret given as hex and as base64.
        let hex = data_encoding::HEXLOWER.encode(b"your-256-bit-secret");
        op("jwt_verify", JWT_IO, &[secret(&hex), ("secret_format", "hex".into())]);
        op("jwt_verify", JWT_IO, &[secret("eW91ci0yNTYtYml0LXNlY3JldA"), ("secret_format", "base64".into())]);
        // A tampered payload fails.
        let parts: Vec<&str> = JWT_IO.split('.').collect();
        let forged = format!("{}.eyJzdWIiOiJhZG1pbiJ9.{}", parts[0], parts[2]);
        assert!(try_op("jwt_verify", forged, &[secret("your-256-bit-secret")]).is_err());
    }

    #[test]
    fn signs_and_round_trips() {
        let payload = r#"{"sub":"1234567890","name":"John Doe","iat":1516239022}"#;
        for alg in ["HS256", "HS384", "HS512"] {
            let tok = op("jwt_sign", payload, &[("secret", "k".into()), ("algorithm", alg.into())]);
            let back = op("jwt_verify", tok.clone(), &[("secret", "k".into())]);
            assert_eq!(json(&back), r#"{"iat":1516239022,"name":"John Doe","sub":"1234567890"}"#);
            assert!(try_op("jwt_verify", tok, &[("secret", "K".into())]).is_err());
        }
        let unsigned = op("jwt_sign", payload, &[("algorithm", "none".into())]).into_text().unwrap();
        assert!(unsigned.ends_with('.'));
        assert!(
            try_op("jwt_verify", unsigned, &[("secret", "k".into())]).unwrap_err().to_string().contains("unsigned")
        );
        assert!(try_op("jwt_sign", "not json", &[]).is_err());
    }
}
