//! Cryptography: AES, DES, JSON Web Tokens and X.509 certificates.

use std::collections::BTreeMap;

use data_encoding::{BASE64, BASE64URL_NOPAD, HEXLOWER_PERMISSIVE};
use hmac::{KeyInit, Mac, SimpleHmac};

use super::prelude::*;

const KEY_FORMATS: &[&str] = &["text", "hex", "base64"];

const AES_ARGS: &[ArgSpec] = &[
    ArgSpec::text_req("key", "Key: 16, 24 or 32 bytes"),
    ArgSpec::choice("key_format", KEY_FORMATS, "hex", "How the key is written"),
    ArgSpec::choice("mode", &["CBC", "ECB", "CTR", "GCM", "CFB", "OFB"], "CBC", "Block cipher mode"),
    ArgSpec::text("iv", "", "IV / nonce: 16 bytes (CBC, CTR, CFB, OFB), 12 (GCM), none for ECB"),
    ArgSpec::choice("iv_format", KEY_FORMATS, "hex", "How the IV is written"),
    ArgSpec::choice("padding", &["pkcs7", "none"], "pkcs7", "Padding for CBC and ECB"),
    ArgSpec::text("aad", "", "Additional authenticated data for GCM"),
    ArgSpec::choice("aad_format", KEY_FORMATS, "text", "How the aad is written"),
];

const CHACHA_ARGS: &[ArgSpec] = &[
    ArgSpec::text_req("key", "Key: 32 bytes"),
    ArgSpec::choice("key_format", KEY_FORMATS, "hex", "How the key is written"),
    ArgSpec::text_req("nonce", "Nonce: 12 bytes, or 24 for XChaCha20-Poly1305"),
    ArgSpec::choice("nonce_format", KEY_FORMATS, "hex", "How the nonce is written"),
    ArgSpec::text("aad", "", "Additional authenticated data"),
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
                      unless padding=none; CTR uses the IV as a 128-bit big-endian counter; CFB (full-block, OpenSSL's \
                      CFB128) and OFB take any length; GCM takes a 12-byte IV \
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
        name: "chacha20_poly1305_encrypt",
        category: Category::Crypto,
        description: "Encrypt with ChaCha20-Poly1305 (RFC 8439): a 32-byte key and a 12-byte nonce, or a 24-byte \
                      nonce for XChaCha20-Poly1305. The 16-byte tag is appended to the ciphertext.",
        args: CHACHA_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| chacha(v, a, true)),
    },
    OpDef {
        name: "chacha20_poly1305_decrypt",
        category: Category::Crypto,
        description: "Decrypt ChaCha20-Poly1305 or XChaCha20-Poly1305 (see chacha20_poly1305_encrypt): the input is the \
                      ciphertext then the 16-byte tag, and decryption fails if the tag doesn't match.",
        args: CHACHA_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| chacha(v, a, false)),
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
        name: "x509_parse",
        category: Category::Crypto,
        description: "Read an X.509 certificate (PEM, base64 or DER) into a map: subject, issuer, serial, validity \
                      (UTC, ISO 8601), signature algorithm, public key, subject alternative names, CA flag, \
                      key usages and SHA-1/SHA-256 fingerprints. A PEM bundle gives a list. The signature is not checked.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(x509_parse),
    },
    OpDef {
        name: "csr_parse",
        category: Category::Crypto,
        description: "Read a certificate signing request (PKCS#10; PEM, base64 or DER) into a map: subject, public key, \
                      signature algorithm, requested subject alternative names and other requested extensions. \
                      The signature is not checked.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(csr_parse),
    },
    OpDef {
        name: "key_parse",
        category: Category::Crypto,
        description: "Describe a public or private key (PEM, base64 or DER): SubjectPublicKeyInfo, PKCS#8, PKCS#1 (RSA) \
                      or SEC1 (EC). Returns {type, format, algorithm, bits, exponent or curve}, plus spki_sha256 for \
                      public keys. Never returns the key material itself. Encrypted keys are reported, not decrypted.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(key_parse),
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
        description: "Check a JSON Web Token's signature and return its payload; fails if it doesn't match. \
                      HS256/384/512 use `secret`. RS256/384/512, PS256/384/512, ES256 and ES384 take the public key \
                      in `secret`: PEM (public key or certificate), a JWK, or a JWK set (the key is picked by the \
                      token's kid). Times (exp, nbf) are not checked. \
                      Use in a condition with `try` or `if (try { jwt_verify(...) })`.",
        args: &[
            ArgSpec::text_req("secret", "Shared secret (HS*), or public key / JWK / JWKS (RS*, PS*, ES*)"),
            ArgSpec::choice("secret_format", KEY_FORMATS, "text", "How an HS* secret is written"),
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
        "CFB" => {
            use cipher::KeyIvInit;
            check_len("IV", iv.len(), &[16], "AES-CFB")?;
            let mut buf = data;
            macro_rules! cfb {
                ($c:ty) => {
                    if enc {
                        cfb_mode::Encryptor::<$c>::new_from_slices(&key, &iv)
                            .expect("lengths checked")
                            .encrypt(&mut buf)
                    } else {
                        cfb_mode::Decryptor::<$c>::new_from_slices(&key, &iv)
                            .expect("lengths checked")
                            .decrypt(&mut buf)
                    }
                };
            }
            match key.len() {
                16 => cfb!(Aes128),
                24 => cfb!(Aes192),
                _ => cfb!(Aes256),
            }
            buf
        }
        "OFB" => {
            use cipher::{KeyIvInit, StreamCipher};
            check_len("IV", iv.len(), &[16], "AES-OFB")?;
            let mut buf = data;
            match key.len() {
                16 => {
                    ofb::Ofb::<Aes128>::new_from_slices(&key, &iv).expect("lengths checked").apply_keystream(&mut buf)
                }
                24 => {
                    ofb::Ofb::<Aes192>::new_from_slices(&key, &iv).expect("lengths checked").apply_keystream(&mut buf)
                }
                _ => ofb::Ofb::<Aes256>::new_from_slices(&key, &iv).expect("lengths checked").apply_keystream(&mut buf),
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

fn chacha(v: Value, a: &Args, enc: bool) -> Result<Value> {
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    use chacha20poly1305::{ChaCha20Poly1305, XChaCha20Poly1305};
    let key = key_bytes(a, "key", "key_format")?;
    let nonce = key_bytes(a, "nonce", "nonce_format")?;
    let aad = key_bytes(a, "aad", "aad_format")?;
    let data = v.into_bytes();
    check_len("key", key.len(), &[32], "ChaCha20-Poly1305")?;
    check_len("nonce", nonce.len(), &[12, 24], "ChaCha20-Poly1305")?;
    let payload = Payload { msg: &data, aad: &aad };
    let res = if nonce.len() == 12 {
        let c = ChaCha20Poly1305::new_from_slice(&key).expect("length checked");
        let n = chacha20poly1305::Nonce::try_from(nonce.as_slice()).expect("length checked");
        if enc { c.encrypt(&n, payload) } else { c.decrypt(&n, payload) }
    } else {
        let c = XChaCha20Poly1305::new_from_slice(&key).expect("length checked");
        let n = chacha20poly1305::XNonce::try_from(nonce.as_slice()).expect("length checked");
        if enc { c.encrypt(&n, payload) } else { c.decrypt(&n, payload) }
    };
    res.map(Value::Bytes).map_err(|_| {
        Error::op(
            "ChaCha20-Poly1305 decryption failed: the tag doesn't match (wrong key, nonce or aad, or altered data)",
        )
    })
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

/// Unix seconds as `YYYY-MM-DDTHH:MM:SSZ` (proleptic Gregorian, UTC).
pub(crate) fn iso_utc(ts: i64) -> String {
    let (days, secs) = (ts.div_euclid(86_400), ts.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs / 60 % 60, secs % 60)
}

/// The DER blocks in PEM text (with any text around them, as in CA
/// bundles) whose label `want` accepts, with their labels; or the input
/// itself as DER, or as bare base64 of DER (label `None`).
pub(super) fn read_der(raw: &[u8], want: &dyn Fn(&str) -> bool, what: &str) -> Result<Vec<(Option<String>, Vec<u8>)>> {
    use x509_parser::pem::Pem;
    let trimmed = raw.trim_ascii();
    if let Some(start) = trimmed.windows(10).position(|w| w == b"-----BEGIN") {
        let mut out = Vec::new();
        for pem in Pem::iter_from_buffer(&trimmed[start..]) {
            let pem = pem.map_err(|e| Error::op(format!("invalid PEM: {e}")))?;
            if want(&pem.label) {
                out.push((Some(pem.label), pem.contents));
            }
        }
        if out.is_empty() {
            return Err(Error::op(format!("no {what} in this PEM")));
        }
        return Ok(out);
    }
    if trimmed.first() == Some(&0x30) {
        return Ok(vec![(None, trimmed.to_vec())]);
    }
    let text: String = String::from_utf8_lossy(trimmed).chars().filter(|c| !c.is_whitespace()).collect();
    let der =
        BASE64.decode(text.as_bytes()).map_err(|_| Error::op(format!("not a {what}: expected PEM, base64 or DER")))?;
    Ok(vec![(None, der)])
}

fn one_or_list(mut items: Vec<Value>) -> Value {
    if items.len() == 1 { items.remove(0) } else { Value::List(items) }
}

fn x509_parse(v: Value, _: &Args) -> Result<Value> {
    let ders = read_der(&v.into_bytes(), &|l| l.ends_with("CERTIFICATE") && !l.ends_with("REQUEST"), "certificate")?;
    Ok(one_or_list(ders.iter().map(|(_, d)| cert_to_value(d)).collect::<Result<Vec<_>>>()?))
}

fn csr_parse(v: Value, _: &Args) -> Result<Value> {
    let ders = read_der(&v.into_bytes(), &|l| l.ends_with("CERTIFICATE REQUEST"), "certificate request")?;
    Ok(one_or_list(ders.iter().map(|(_, d)| csr_to_value(d)).collect::<Result<Vec<_>>>()?))
}

fn oid_name(oid: &x509_parser::der_parser::oid::Oid) -> String {
    x509_parser::objects::oid2sn(oid, x509_parser::objects::oid_registry())
        .map(str::to_string)
        .unwrap_or_else(|_| oid.to_id_string())
}

/// Key sizes for algorithms whose keys don't say (EdDSA, X25519, …).
fn fixed_key_bits(algorithm: &str) -> Option<i64> {
    match algorithm.to_ascii_lowercase().as_str() {
        "1.3.101.110" | "1.3.101.112" | "x25519" | "ed25519" => Some(256),
        "1.3.101.111" | "x448" => Some(448),
        "1.3.101.113" | "ed448" => Some(456),
        _ => None,
    }
}

/// The summary of a public key: algorithm, bits, exponent (RSA), curve
/// (EC), and the SHA-256 of its SubjectPublicKeyInfo (as used for pinning).
fn spki_summary(spki: &x509_parser::x509::SubjectPublicKeyInfo) -> Value {
    use sha2::{Digest, Sha256};
    let mut key = BTreeMap::new();
    let alg = oid_name(&spki.algorithm.algorithm);
    if let Ok(pk) = spki.parsed() {
        if pk.key_size() > 0 {
            key.insert("bits".into(), Value::Int(pk.key_size() as i64));
        }
        if let x509_parser::public_key::PublicKey::RSA(rsa) = &pk
            && let Ok(e) = rsa.try_exponent()
        {
            key.insert("exponent".into(), Value::Int(e as i64));
        }
    }
    if let Some(bits) = fixed_key_bits(&spki.algorithm.algorithm.to_id_string()) {
        key.insert("bits".into(), Value::Int(bits));
    }
    // EC keys name their curve in the algorithm parameters (RSA's are NULL).
    let is_ec = spki.algorithm.algorithm.to_id_string() == "1.2.840.10045.2.1";
    if let Some(curve) = spki.algorithm.parameters.as_ref().filter(|_| is_ec).and_then(|p| p.as_oid().ok()) {
        key.insert("curve".into(), Value::Text(oid_name(&curve)));
    }
    key.insert("algorithm".into(), Value::Text(alg));
    key.insert("spki_sha256".into(), Value::Text(data_encoding::HEXLOWER.encode(&Sha256::digest(spki.raw))));
    Value::Map(key)
}

fn general_names(names: &[x509_parser::extensions::GeneralName]) -> Value {
    use x509_parser::extensions::GeneralName;
    Value::List(
        names
            .iter()
            .map(|name| {
                Value::Text(match name {
                    GeneralName::DNSName(d) => format!("DNS:{d}"),
                    GeneralName::RFC822Name(e) => format!("email:{e}"),
                    GeneralName::URI(u) => format!("URI:{u}"),
                    GeneralName::IPAddress(ip) => match ip.len() {
                        4 => format!("IP:{}", std::net::Ipv4Addr::from(<[u8; 4]>::try_from(*ip).expect("4 bytes"))),
                        16 => format!("IP:{}", std::net::Ipv6Addr::from(<[u8; 16]>::try_from(*ip).expect("16 bytes"))),
                        _ => format!("IP:{}", data_encoding::HEXLOWER.encode(ip)),
                    },
                    other => other.to_string(),
                })
            })
            .collect(),
    )
}

/// One DER element: (tag, contents, the bytes after it).
fn der_tlv(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = b.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 0x80 {
        (first as usize, rest)
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        (rest[..n].iter().fold(0usize, |acc, &x| acc << 8 | x as usize), &rest[n..])
    };
    (rest.len() >= len).then(|| (tag, &rest[..len], &rest[len..]))
}

/// The elements of a DER SEQUENCE.
fn der_seq(b: &[u8]) -> Option<Vec<(u8, &[u8])>> {
    let (tag, mut body, _) = der_tlv(b)?;
    if tag != 0x30 {
        return None;
    }
    let mut out = Vec::new();
    while !body.is_empty() {
        let (t, c, rest) = der_tlv(body)?;
        out.push((t, c));
        body = rest;
    }
    Some(out)
}

/// Bits in a DER INTEGER's magnitude.
fn int_bits(b: &[u8]) -> i64 {
    let b: &[u8] = &b[b.iter().take_while(|&&x| x == 0).count()..];
    match b.first() {
        Some(&top) => (b.len() as i64 - 1) * 8 + (8 - top.leading_zeros() as i64),
        None => 0,
    }
}

fn int_u64(b: &[u8]) -> Option<i64> {
    let b: &[u8] = &b[b.iter().take_while(|&&x| x == 0).count()..];
    (b.len() <= 7).then(|| b.iter().fold(0i64, |acc, &x| acc << 8 | i64::from(x)))
}

fn oid_text(content: &[u8]) -> String {
    oid_name(&x509_parser::der_parser::oid::Oid::new(std::borrow::Cow::Borrowed(content)))
}

fn curve_bits(curve: &str) -> Option<i64> {
    match curve {
        "prime256v1" | "secp256k1" | "brainpoolP256r1" => Some(256),
        "secp384r1" | "brainpoolP384r1" => Some(384),
        "secp521r1" => Some(521),
        "secp224r1" => Some(224),
        "prime192v1" => Some(192),
        _ => None,
    }
}

type KeyInfo = BTreeMap<String, Value>;

/// A key layout to try: (public or private, format name, reader).
type KeyReader<'a> = (&'static str, &'static str, &'a dyn Fn() -> Option<KeyInfo>);

fn rsa_info(n: &[u8], e: &[u8]) -> KeyInfo {
    let mut m = KeyInfo::new();
    m.insert("algorithm".into(), Value::Text("rsaEncryption".into()));
    m.insert("bits".into(), Value::Int(int_bits(n)));
    if let Some(e) = int_u64(e) {
        m.insert("exponent".into(), Value::Int(e));
    }
    m
}

/// PKCS#1 RSAPrivateKey: SEQUENCE { version, n, e, d, … }.
fn pkcs1_private(der: &[u8]) -> Option<KeyInfo> {
    let s = der_seq(der)?;
    (s.len() >= 9 && s.iter().take(3).all(|(t, _)| *t == 0x02)).then(|| rsa_info(s[1].1, s[2].1))
}

/// PKCS#1 RSAPublicKey: SEQUENCE { n, e }.
fn pkcs1_public(der: &[u8]) -> Option<KeyInfo> {
    let s = der_seq(der)?;
    (s.len() == 2 && s.iter().all(|(t, _)| *t == 0x02)).then(|| rsa_info(s[0].1, s[1].1))
}

/// SEC1 ECPrivateKey: SEQUENCE { 1, privateKey, [0] curve, [1] publicKey }.
fn sec1_private(der: &[u8], curve: Option<String>) -> Option<KeyInfo> {
    let s = der_seq(der)?;
    if s.len() < 2 || s[0] != (0x02, &[1u8][..]) || s[1].0 != 0x04 {
        return None;
    }
    let curve = curve.or_else(|| {
        s.iter()
            .find(|(t, _)| *t == 0xa0)
            .and_then(|(_, c)| der_tlv(c))
            .filter(|(t, ..)| *t == 0x06)
            .map(|(_, oid, _)| oid_text(oid))
    });
    let mut m = KeyInfo::new();
    m.insert("algorithm".into(), Value::Text("id-ecPublicKey".into()));
    if let Some(c) = curve {
        if let Some(bits) = curve_bits(&c) {
            m.insert("bits".into(), Value::Int(bits));
        }
        m.insert("curve".into(), Value::Text(c));
    }
    Some(m)
}

/// PKCS#8 PrivateKeyInfo: SEQUENCE { version, AlgorithmIdentifier, privateKey, … }.
fn pkcs8_private(der: &[u8]) -> Option<KeyInfo> {
    let s = der_seq(der)?;
    if s.len() < 3 || s[0].0 != 0x02 || s[1].0 != 0x30 || s[2].0 != 0x04 {
        return None;
    }
    let mut alg = s[1].1;
    let (t, oid, rest) = der_tlv(alg)?;
    if t != 0x06 {
        return None;
    }
    alg = rest;
    let algorithm = oid_text(oid);
    let params = der_tlv(alg).filter(|(t, ..)| *t == 0x06).map(|(_, p, _)| oid_text(p));
    Some(match algorithm.as_str() {
        "rsaEncryption" | "rsassaPss" => {
            let mut m = pkcs1_private(s[2].1)?;
            m.insert("algorithm".into(), Value::Text(algorithm));
            m
        }
        "id-ecPublicKey" => sec1_private(s[2].1, params)?,
        other => {
            let mut m = KeyInfo::new();
            if let Some(bits) = fixed_key_bits(other) {
                m.insert("bits".into(), Value::Int(bits));
            }
            m.insert("algorithm".into(), Value::Text(algorithm));
            m
        }
    })
}

fn key_parse(v: Value, _: &Args) -> Result<Value> {
    let ders = read_der(&v.into_bytes(), &|l| l.ends_with("KEY"), "key")?;
    let mut out = Vec::new();
    for (label, der) in &ders {
        let label = label.as_deref().unwrap_or("");
        let found: Option<(&str, &str, KeyInfo)> = match label {
            "ENCRYPTED PRIVATE KEY" => Some(("private key", "PKCS#8 (encrypted)", KeyInfo::new())),
            "OPENSSH PRIVATE KEY" => {
                return Err(Error::op("OpenSSH private keys aren't supported; convert with ssh-keygen -p -m PKCS8"));
            }
            _ => {
                let spki = || {
                    use x509_parser::prelude::FromDer;
                    x509_parser::x509::SubjectPublicKeyInfo::from_der(der)
                        .ok()
                        .filter(|(rest, _)| rest.is_empty())
                        .map(|(_, k)| k)
                };
                let summary = |v: Value| match v {
                    Value::Map(m) => m,
                    _ => KeyInfo::new(),
                };
                let tries: [KeyReader; 5] = [
                    ("public key", "SubjectPublicKeyInfo", &|| spki().map(|k| summary(spki_summary(&k)))),
                    ("private key", "PKCS#8", &|| pkcs8_private(der)),
                    ("private key", "PKCS#1", &|| pkcs1_private(der)),
                    ("private key", "SEC1", &|| sec1_private(der, None)),
                    ("public key", "PKCS#1", &|| pkcs1_public(der)),
                ];
                tries.iter().find_map(|(kind, format, f)| f().map(|m| (*kind, *format, m)))
            }
        };
        let (kind, format, mut m) =
            found.ok_or_else(|| Error::op("not a key this op can read (SPKI, PKCS#8, PKCS#1 or SEC1)"))?;
        m.insert("type".into(), Value::Text(kind.into()));
        m.insert("format".into(), Value::Text(format.into()));
        out.push(Value::Map(m));
    }
    Ok(one_or_list(out))
}

fn csr_to_value(der: &[u8]) -> Result<Value> {
    use x509_parser::prelude::*;
    let (_, csr) = X509CertificationRequest::from_der(der)
        .map_err(|e| Error::op(format!("not a valid certificate request: {e}")))?;
    let info = &csr.certification_request_info;
    let reg = x509_parser::objects::oid_registry();
    let mut m = BTreeMap::new();
    m.insert(
        "subject".into(),
        Value::Text(info.subject.to_string_with_registry(reg).unwrap_or_else(|_| info.subject.to_string())),
    );
    m.insert("public_key".into(), spki_summary(&info.subject_pki));
    m.insert("signature_algorithm".into(), Value::Text(oid_name(&csr.signature_algorithm.algorithm)));
    let mut san = Value::List(vec![]);
    let mut exts = Vec::new();
    if let Some(requested) = csr.requested_extensions() {
        for e in requested {
            match e {
                ParsedExtension::SubjectAlternativeName(s) => san = general_names(&s.general_names),
                ParsedExtension::BasicConstraints(b) => exts.push(Value::Text(format!("basicConstraints CA:{}", b.ca))),
                ParsedExtension::KeyUsage(k) => exts.push(Value::Text(format!("keyUsage {k}"))),
                ParsedExtension::ExtendedKeyUsage(_) => exts.push(Value::Text("extendedKeyUsage".into())),
                _ => {}
            }
        }
    }
    m.insert("san".into(), san);
    m.insert("other_extensions".into(), Value::List(exts));
    Ok(Value::Map(m))
}

fn cert_to_value(der: &[u8]) -> Result<Value> {
    use sha1::Sha1;
    use sha2::{Digest, Sha256};
    use x509_parser::prelude::*;
    let (_, cert) =
        X509Certificate::from_der(der).map_err(|e| Error::op(format!("not a valid X.509 certificate: {e}")))?;
    let reg = x509_parser::objects::oid_registry();
    let text = |s: String| Value::Text(s);
    let mut m = BTreeMap::new();
    m.insert("version".into(), Value::Int(i64::from(cert.version().0) + 1));
    m.insert("serial".into(), text(cert.raw_serial_as_string()));
    m.insert(
        "subject".into(),
        text(cert.subject().to_string_with_registry(reg).unwrap_or_else(|_| cert.subject().to_string())),
    );
    m.insert(
        "issuer".into(),
        text(cert.issuer().to_string_with_registry(reg).unwrap_or_else(|_| cert.issuer().to_string())),
    );
    m.insert("not_before".into(), text(iso_utc(cert.validity().not_before.timestamp())));
    m.insert("not_after".into(), text(iso_utc(cert.validity().not_after.timestamp())));
    m.insert("signature_algorithm".into(), text(oid_name(&cert.signature_algorithm.algorithm)));
    m.insert("self_signed".into(), Value::Bool(cert.subject() == cert.issuer()));

    m.insert("public_key".into(), spki_summary(cert.public_key()));
    let sans = match cert.subject_alternative_name() {
        Ok(Some(san)) => general_names(&san.value.general_names),
        _ => Value::List(vec![]),
    };
    m.insert("san".into(), sans);
    m.insert("is_ca".into(), Value::Bool(cert.is_ca()));
    let usages = match cert.key_usage() {
        Ok(Some(ku)) => {
            ku.value.to_string().split(", ").filter(|s| !s.is_empty()).map(|s| text(s.to_string())).collect()
        }
        _ => vec![],
    };
    m.insert("key_usage".into(), Value::List(usages));
    let mut eku = Vec::new();
    if let Ok(Some(e)) = cert.extended_key_usage() {
        let e = e.value;
        for (on, name) in [
            (e.any, "any"),
            (e.server_auth, "serverAuth"),
            (e.client_auth, "clientAuth"),
            (e.code_signing, "codeSigning"),
            (e.email_protection, "emailProtection"),
            (e.time_stamping, "timeStamping"),
            (e.ocsp_signing, "OCSPSigning"),
        ] {
            if on {
                eku.push(text(name.into()));
            }
        }
        eku.extend(e.other.iter().map(|o| text(oid_name(o))));
    }
    m.insert("ext_key_usage".into(), Value::List(eku));
    m.insert("sha1".into(), text(data_encoding::HEXLOWER.encode(&Sha1::digest(der))));
    m.insert("sha256".into(), text(data_encoding::HEXLOWER.encode(&Sha256::digest(der))));
    Ok(Value::Map(m))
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
    let Value::Map(header) = &t.header else { return Err(Error::op("JWT header is not a JSON object")) };
    let Some(Value::Text(alg)) = header.get("alg") else { return Err(Error::op("JWT header has no \"alg\"")) };
    let sig = b64url_decode(t.signature, "signature")?;
    let msg = t.signing_input.as_bytes();
    let ok = match alg.as_str() {
        "none" => return Err(Error::op("JWT is unsigned (alg \"none\")")),
        alg if alg.starts_with("HS") => same(&hmac_sign(alg, &key_bytes(a, "secret", "secret_format")?, msg)?, &sig),
        alg => {
            let kid = match header.get("kid") {
                Some(Value::Text(k)) => Some(k.as_str()),
                _ => None,
            };
            let key = PublicKey::load(a.str("secret"), kid)?;
            key.verify(alg, msg, &sig)?
        }
    };
    if !ok {
        return Err(Error::op("JWT signature doesn't match"));
    }
    Ok(t.payload)
}

/// A public key for checking JWT signatures.
pub(super) enum PublicKey {
    Rsa(rsa::PublicKey),
    P256(p256::ecdsa::VerifyingKey),
    P384(p384::ecdsa::VerifyingKey),
}

impl PublicKey {
    /// From PEM or DER (a public key or a certificate), or a JWK / JWK set.
    pub(super) fn load(src: &str, kid: Option<&str>) -> Result<PublicKey> {
        let src = src.trim();
        if src.starts_with('{') {
            let j: serde_json::Value =
                serde_json::from_str(src).map_err(|e| Error::Arg(format!("invalid JWK: {e}")))?;
            return Self::from_jwk(&j, kid);
        }
        let ders = read_der(
            src.as_bytes(),
            &|l| l.ends_with("PUBLIC KEY") || l == "CERTIFICATE",
            "public key or certificate",
        )?;
        let (label, der) = &ders[0];
        let spki = if label.as_deref() == Some("CERTIFICATE") {
            use x509_parser::prelude::*;
            let (_, cert) =
                X509Certificate::from_der(der).map_err(|e| Error::Arg(format!("invalid certificate: {e}")))?;
            cert.public_key().raw.to_vec()
        } else {
            der.clone()
        };
        use p256::pkcs8::DecodePublicKey;
        use rsa::pkcs1::DecodeRsaPublicKey;
        if let Ok(k) = rsa::PublicKey::from_public_key_der(&spki).or_else(|_| rsa::PublicKey::from_pkcs1_der(&spki)) {
            return Ok(PublicKey::Rsa(k));
        }
        if let Ok(k) = p256::ecdsa::VerifyingKey::from_public_key_der(&spki) {
            return Ok(PublicKey::P256(k));
        }
        if let Ok(k) = p384::ecdsa::VerifyingKey::from_public_key_der(&spki) {
            return Ok(PublicKey::P384(k));
        }
        Err(Error::Arg("unsupported public key: expected RSA, P-256 or P-384".into()))
    }

    fn from_jwk(j: &serde_json::Value, kid: Option<&str>) -> Result<PublicKey> {
        if let Some(keys) = j.get("keys").and_then(|k| k.as_array()) {
            let key = match kid {
                Some(kid) => keys.iter().find(|k| k.get("kid").and_then(|v| v.as_str()) == Some(kid)),
                None if keys.len() == 1 => keys.first(),
                None => None,
            };
            let key = key.ok_or_else(|| {
                Error::Arg(match kid {
                    Some(kid) => format!("no key with kid {kid:?} in the JWK set"),
                    None => "the token has no kid, and the JWK set has more than one key".into(),
                })
            })?;
            return Self::from_jwk(key, None);
        }
        let field = |name: &str| -> Result<Vec<u8>> {
            let s = j.get(name).and_then(|v| v.as_str()).ok_or_else(|| Error::Arg(format!("JWK has no \"{name}\"")))?;
            BASE64URL_NOPAD
                .decode(s.trim_end_matches('=').as_bytes())
                .map_err(|_| Error::Arg(format!("JWK \"{name}\" isn't base64url")))
        };
        let bad = |what: &str| Error::Arg(format!("invalid {what} JWK"));
        match j.get("kty").and_then(|v| v.as_str()) {
            Some("RSA") => {
                let (n, e) = (field("n")?, field("e")?);
                let k = rsa::PublicKey::new(
                    rsa::BoxedUint::from_be_slice_vartime(&n),
                    rsa::BoxedUint::from_be_slice_vartime(&e),
                )
                .map_err(|_| bad("RSA"))?;
                Ok(PublicKey::Rsa(k))
            }
            Some("EC") => {
                let mut point = vec![4u8];
                point.extend(field("x")?);
                point.extend(field("y")?);
                match j.get("crv").and_then(|v| v.as_str()) {
                    Some("P-256") => p256::ecdsa::VerifyingKey::from_sec1_bytes(&point)
                        .map(PublicKey::P256)
                        .map_err(|_| bad("P-256")),
                    Some("P-384") => p384::ecdsa::VerifyingKey::from_sec1_bytes(&point)
                        .map(PublicKey::P384)
                        .map_err(|_| bad("P-384")),
                    other => Err(Error::Arg(format!("unsupported EC curve {other:?} (P-256 and P-384 are)"))),
                }
            }
            other => Err(Error::Arg(format!("unsupported JWK key type {other:?} (RSA and EC are)"))),
        }
    }

    fn verify(&self, alg: &str, msg: &[u8], sig: &[u8]) -> Result<bool> {
        use rsa::signature::Verifier;
        let wrong = |key: &str| Error::op(format!("JWT algorithm {alg} needs a different key (this is {key})"));
        Ok(match (self, alg) {
            (PublicKey::Rsa(k), "RS256" | "RS384" | "RS512") => {
                let Ok(sig) = rsa::pkcs1v15::Signature::try_from(sig) else { return Ok(false) };
                match alg {
                    "RS256" => rsa::pkcs1v15::VerifyingKey::<sha2::Sha256>::new(k.clone()).verify(msg, &sig).is_ok(),
                    "RS384" => rsa::pkcs1v15::VerifyingKey::<sha2::Sha384>::new(k.clone()).verify(msg, &sig).is_ok(),
                    _ => rsa::pkcs1v15::VerifyingKey::<sha2::Sha512>::new(k.clone()).verify(msg, &sig).is_ok(),
                }
            }
            (PublicKey::Rsa(k), "PS256" | "PS384" | "PS512") => {
                let Ok(sig) = rsa::pss::Signature::try_from(sig) else { return Ok(false) };
                match alg {
                    "PS256" => rsa::pss::VerifyingKey::<sha2::Sha256>::new(k.clone()).verify(msg, &sig).is_ok(),
                    "PS384" => rsa::pss::VerifyingKey::<sha2::Sha384>::new(k.clone()).verify(msg, &sig).is_ok(),
                    _ => rsa::pss::VerifyingKey::<sha2::Sha512>::new(k.clone()).verify(msg, &sig).is_ok(),
                }
            }
            (PublicKey::P256(k), "ES256") => {
                p256::ecdsa::Signature::from_slice(sig).is_ok_and(|s| k.verify(msg, &s).is_ok())
            }
            (PublicKey::P384(k), "ES384") => {
                p384::ecdsa::Signature::from_slice(sig).is_ok_and(|s| k.verify(msg, &s).is_ok())
            }
            (_, "RS256" | "RS384" | "RS512" | "PS256" | "PS384" | "PS512" | "ES256" | "ES384") => {
                return Err(wrong(match self {
                    PublicKey::Rsa(_) => "an RSA key",
                    PublicKey::P256(_) => "a P-256 key",
                    PublicKey::P384(_) => "a P-384 key",
                }));
            }
            (_, other) => {
                return Err(Error::op(format!(
                    "JWT algorithm {other:?} isn't supported (HS*, RS*, PS*, ES256 and ES384 are); jwt_decode still reads it"
                )));
            }
        })
    }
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
    fn chacha20_poly1305_rfc8439() {
        // RFC 8439 section 2.8.2.
        let pt = "Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let a = args(&[
            ("key", "808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f"),
            ("nonce", "070000004041424344454647"),
            ("aad", "50515253c0c1c2c3c4c5c6c7"),
            ("aad_format", "hex"),
        ]);
        let ct = to_hex(op("chacha20_poly1305_encrypt", pt, &a));
        assert!(ct.starts_with("d31a8d34648e60db7b86afbc53ef7ec2"), "{ct}");
        assert!(ct.ends_with("1ae10b594f09e26a7e902ecbd0600691"), "{ct}");
        assert_eq!(op("chacha20_poly1305_decrypt", hex(&ct), &a).into_bytes(), pt.as_bytes());
        let mut bad = ct.clone();
        bad.replace_range(0..2, "00");
        assert!(try_op("chacha20_poly1305_decrypt", hex(&bad), &a).unwrap_err().to_string().contains("tag"));
        // XChaCha20-Poly1305 with a 24-byte nonce.
        let x = args(&[("key", &"11".repeat(32)), ("nonce", &"22".repeat(24))]);
        let ct = op("chacha20_poly1305_encrypt", "hi", &x);
        assert_eq!(ct.clone().into_bytes().len(), 2 + 16);
        assert_eq!(op("chacha20_poly1305_decrypt", ct, &x).into_bytes(), b"hi");
        assert!(
            try_op("chacha20_poly1305_encrypt", "x", &args(&[("key", "00"), ("nonce", &"00".repeat(12))])).is_err()
        );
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

    // A test CA and an EC leaf it signed (made with openssl; see the x509 test).
    const CHAIN: &str = include_str!("testdata/chain.pem");

    #[test]
    fn parses_certificates() {
        let leaf_pem = &CHAIN[..CHAIN.find("-----END CERTIFICATE-----").unwrap() + 25];
        let v = op("x509_parse", leaf_pem, &[]);
        assert_eq!(
            json(&v),
            concat!(
                r#"{"ext_key_usage":["serverAuth","clientAuth"],"is_ca":false,"issuer":"C=GB, O=Byte Baker Test, CN=Test Root CA","#,
                r#""key_usage":["Digital Signature"],"not_after":"2027-03-18T12:03:22Z","not_before":"2026-12-18T12:03:22Z","#,
                r#""public_key":{"algorithm":"id-ecPublicKey","bits":256,"curve":"prime256v1","#,
                r#""spki_sha256":"ac1ffdbf0926dfce942b5c77c3445324b4e5bc06a3272499bcb4573a76d1d3e7"},"#,
                r#""san":["DNS:example.com","DNS:*.example.com","IP:192.0.2.1","IP:2001:db8::1","email:a@example.com"],"#,
                r#""self_signed":false,"serial":"1a:fd:a5:95:67:c3:4f:68:20:8b:46:43:2d:b9:2a:7b:64:23:52:d5","#,
                r#""sha1":"c536f2714943aed8e2387dc39f3f56d080befe0e","#,
                r#""sha256":"c8bc0e2173acbd21c1d071b04ab21ef97cdbdcd5dce80327a656b0a6e19775fa","#,
                r#""signature_algorithm":"sha256WithRSAEncryption","subject":"CN=example.com, O=Ex, Inc.","version":3}"#
            )
        );
        // The same certificate as bare base64 and as DER.
        let b64: String = leaf_pem.lines().filter(|l| !l.starts_with("-----")).collect();
        assert_eq!(op("x509_parse", b64.as_str(), &[]), v);
        let der = data_encoding::BASE64.decode(b64.as_bytes()).unwrap();
        assert_eq!(op("x509_parse", Value::Bytes(der), &[]), v);

        // A bundle gives a list; the CA is a self-signed RSA CA.
        let all = op("x509_parse", CHAIN, &[]).into_list().unwrap();
        assert_eq!(all.len(), 2);
        let ca = all[1].clone().into_map().unwrap();
        assert_eq!(
            json(&ca["public_key"]),
            r#"{"algorithm":"rsaEncryption","bits":2048,"exponent":65537,"spki_sha256":"122640c724ecd1319f26d9309569bf3b7ab525afa1cd5d4fc37acac095168f34"}"#
        );
        assert_eq!((ca["is_ca"].clone(), ca["self_signed"].clone()), (Value::Bool(true), Value::Bool(true)));
        assert_eq!(json(&ca["key_usage"]), r#"["Key Cert Sign","CRL Sign"]"#);

        assert!(try_op("x509_parse", "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n", &[]).is_err());
        assert!(try_op("x509_parse", "hello", &[]).is_err());
        let commented = format!("# Test Root CA\n{}", &CHAIN[leaf_pem.len()..]);
        assert_eq!(op("x509_parse", commented.as_str(), &[]), all[1]);
        assert!(try_op("x509_parse", Value::Bytes(vec![0x30, 0x03, 1, 2, 3]), &[]).is_err());
    }

    #[test]
    fn parses_csrs() {
        let v = op("csr_parse", include_str!("testdata/req.csr"), &[]);
        let m = v.into_map().unwrap();
        assert_eq!(m["subject"], Value::from("CN=csr.example, O=Test"));
        assert_eq!(json(&m["san"]), r#"["DNS:csr.example","IP:10.0.0.1"]"#);
        assert_eq!(json(&m["other_extensions"]), r#"["keyUsage Digital Signature"]"#);
        assert_eq!(m["signature_algorithm"], Value::from("ecdsa-with-SHA256"));
        assert!(try_op("csr_parse", CHAIN, &[]).unwrap_err().to_string().contains("no certificate request"));
    }

    /// A DER element (short or long length).
    fn der(tag: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        match body.len() {
            n @ 0..=127 => out.push(n as u8),
            n @ 128..=255 => out.extend([0x81, n as u8]),
            n => out.extend([0x82, (n >> 8) as u8, n as u8]),
        }
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn parses_keys() {
        // Public keys in PEM (SPKI for EC and Ed25519, PKCS#1 for RSA), made with openssl.
        let keys = op("key_parse", include_str!("testdata/public-keys.pem"), &[]).into_list().unwrap();
        let got: Vec<String> = keys.iter().map(json).collect();
        assert_eq!(
            got,
            [
                r#"{"algorithm":"id-ecPublicKey","bits":384,"curve":"secp384r1","format":"SubjectPublicKeyInfo","spki_sha256":"4b5f607b48f06c994dacbc390ed679adc74f44f276ff7f051dea8f6bdd4fa801","type":"public key"}"#,
                r#"{"algorithm":"ed25519","bits":256,"format":"SubjectPublicKeyInfo","spki_sha256":"b79633ad2e00147508d867388fe67870ab3dffb0a387e53a54b919d39c5194c0","type":"public key"}"#,
                r#"{"algorithm":"rsaEncryption","bits":2048,"exponent":65537,"format":"PKCS#1","type":"public key"}"#,
            ]
        );
        // Private key layouts, built here from dummy numbers (not real keys).
        let int = |b: &[u8]| der(0x02, b);
        let mut n = vec![0x00, 0xc0];
        n.extend([0xff; 255]);
        let rsa: Vec<u8> =
            [int(&[0]), int(&n), int(&[1, 0, 1])].into_iter().chain((0..6).map(|_| int(&[1]))).flatten().collect();
        let pkcs1 = der(0x30, &rsa);
        let rsa_oid = der(0x06, &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01]);
        let pkcs8 = der(0x30, &[int(&[0]), der(0x30, &[rsa_oid, der(0x05, &[])].concat()), der(0x04, &pkcs1)].concat());
        let p256 = der(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07]);
        let sec1 = der(0x30, &[int(&[1]), der(0x04, &[7; 32]), der(0xa0, &p256)].concat());
        let ed = der(
            0x30,
            &[int(&[0]), der(0x30, &der(0x06, &[0x2b, 0x65, 0x70])), der(0x04, &der(0x04, &[0; 32]))].concat(),
        );
        for (key, want) in [
            (
                &pkcs1,
                r#"{"algorithm":"rsaEncryption","bits":2048,"exponent":65537,"format":"PKCS#1","type":"private key"}"#,
            ),
            (
                &pkcs8,
                r#"{"algorithm":"rsaEncryption","bits":2048,"exponent":65537,"format":"PKCS#8","type":"private key"}"#,
            ),
            (
                &sec1,
                r#"{"algorithm":"id-ecPublicKey","bits":256,"curve":"prime256v1","format":"SEC1","type":"private key"}"#,
            ),
            (&ed, r#"{"algorithm":"ed25519","bits":256,"format":"PKCS#8","type":"private key"}"#),
        ] {
            assert_eq!(json(&op("key_parse", Value::Bytes(key.clone()), &[])), want);
            // The same as base64, and wrapped in PEM.
            let b64 = data_encoding::BASE64.encode(key);
            assert_eq!(json(&op("key_parse", b64.as_str(), &[])), want);
        }
        let pem = format!(
            "-----BEGIN ENCRYPTED PRIVATE KEY-----\n{}\n-----END ENCRYPTED PRIVATE KEY-----\n",
            data_encoding::BASE64.encode(&pkcs8)
        );
        assert_eq!(
            json(&op("key_parse", pem.as_str(), &[])),
            r#"{"format":"PKCS#8 (encrypted)","type":"private key"}"#
        );
        assert!(try_op("key_parse", Value::Bytes(der(0x30, &int(&[5]))), &[]).is_err());
        assert!(try_op("key_parse", CHAIN, &[]).unwrap_err().to_string().contains("no key"));
    }

    #[test]
    fn iso_dates() {
        use super::iso_utc;
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso_utc(-1), "1969-12-31T23:59:59Z");
        assert_eq!(iso_utc(253_402_300_799), "9999-12-31T23:59:59Z");
        assert_eq!(iso_utc(-2_208_988_800), "1900-01-01T00:00:00Z");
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
    fn verifies_rsa_and_ecdsa_tokens() {
        // Tokens signed with openssl, and the public keys as PEM and as a JWK set.
        let jwks = include_str!("testdata/jwt/jwks.json");
        let pem = |alg: &str| match alg {
            "ES256" => include_str!("testdata/jwt/ec256.pub.pem"),
            "ES384" => include_str!("testdata/jwt/ec384.pub.pem"),
            _ => include_str!("testdata/jwt/rsa.pub.pem"),
        };
        let mut n = 0;
        for line in include_str!("testdata/jwt/tokens.txt").lines() {
            let (alg, token) = line.split_once(' ').unwrap();
            for key in [pem(alg), jwks] {
                let v = op("jwt_verify", token, &[("secret", key.into())]);
                assert_eq!(json(&v), r#"{"admin":false,"sub":"ann"}"#, "{alg}");
            }
            // A changed payload, or the wrong key, fails.
            let parts: Vec<&str> = token.split('.').collect();
            let forged = format!("{}.eyJzdWIiOiJyb290In0.{}", parts[0], parts[2]);
            assert!(try_op("jwt_verify", forged, &[("secret", pem(alg).into())]).is_err(), "{alg}");
            let other = if alg.starts_with("ES") { pem("RS256") } else { pem("ES256") };
            assert!(try_op("jwt_verify", token, &[("secret", other.into())]).is_err(), "{alg}");
            n += 1;
        }
        assert_eq!(n, 5);
        // A JWK set without the token's kid.
        let rs = include_str!("testdata/jwt/tokens.txt").lines().next().unwrap().split_once(' ').unwrap().1;
        let e = try_op(
            "jwt_verify",
            rs,
            &[("secret", r#"{"keys":[{"kty":"RSA","kid":"x","n":"AQAB","e":"AQAB"}]}"#.into())],
        );
        assert!(e.unwrap_err().to_string().contains("no key with kid"));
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
