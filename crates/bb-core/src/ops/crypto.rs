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

fn x509_parse(v: Value, _: &Args) -> Result<Value> {
    use x509_parser::pem::Pem;
    let raw = v.into_bytes();
    let trimmed = raw.trim_ascii();
    // PEM may have text before and between the blocks (as CA bundles do).
    let ders: Vec<Vec<u8>> = if let Some(start) = trimmed.windows(10).position(|w| w == b"-----BEGIN") {
        let trimmed = &trimmed[start..];
        let mut out = Vec::new();
        for pem in Pem::iter_from_buffer(trimmed) {
            let pem = pem.map_err(|e| Error::op(format!("invalid PEM: {e}")))?;
            if pem.label.ends_with("CERTIFICATE") {
                out.push(pem.contents);
            }
        }
        if out.is_empty() {
            return Err(Error::op("no CERTIFICATE block in this PEM"));
        }
        out
    } else if trimmed.first() == Some(&0x30) {
        vec![trimmed.to_vec()]
    } else {
        let text: String = String::from_utf8_lossy(trimmed).chars().filter(|c| !c.is_whitespace()).collect();
        vec![BASE64.decode(text.as_bytes()).map_err(|_| Error::op("not a certificate: expected PEM, base64 or DER"))?]
    };
    let mut certs = ders.iter().map(|d| cert_to_value(d)).collect::<Result<Vec<_>>>()?;
    Ok(if certs.len() == 1 { certs.remove(0) } else { Value::List(certs) })
}

fn cert_to_value(der: &[u8]) -> Result<Value> {
    use sha1::Sha1;
    use sha2::{Digest, Sha256};
    use x509_parser::prelude::*;
    let (_, cert) =
        X509Certificate::from_der(der).map_err(|e| Error::op(format!("not a valid X.509 certificate: {e}")))?;
    let reg = x509_parser::objects::oid_registry();
    let oid_name = |oid: &x509_parser::der_parser::oid::Oid| {
        x509_parser::objects::oid2sn(oid, reg).map(str::to_string).unwrap_or_else(|_| oid.to_id_string())
    };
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

    let spki = cert.public_key();
    let mut key = BTreeMap::new();
    key.insert("algorithm".into(), text(oid_name(&spki.algorithm.algorithm)));
    if let Ok(pk) = spki.parsed() {
        key.insert("bits".into(), Value::Int(pk.key_size() as i64));
        if let x509_parser::public_key::PublicKey::RSA(rsa) = &pk
            && let Ok(e) = rsa.try_exponent()
        {
            key.insert("exponent".into(), Value::Int(e as i64));
        }
    }
    // EC keys name their curve in the algorithm parameters (RSA's are NULL).
    let is_ec = spki.algorithm.algorithm.to_id_string() == "1.2.840.10045.2.1";
    if let Some(curve) = spki.algorithm.parameters.as_ref().filter(|_| is_ec).and_then(|p| p.as_oid().ok()) {
        key.insert("curve".into(), text(oid_name(&curve)));
    }
    m.insert("public_key".into(), Value::Map(key));

    let mut sans = Vec::new();
    if let Ok(Some(san)) = cert.subject_alternative_name() {
        for name in &san.value.general_names {
            sans.push(text(match name {
                GeneralName::DNSName(d) => format!("DNS:{d}"),
                GeneralName::RFC822Name(e) => format!("email:{e}"),
                GeneralName::URI(u) => format!("URI:{u}"),
                GeneralName::IPAddress(ip) => match ip.len() {
                    4 => format!("IP:{}", std::net::Ipv4Addr::from(<[u8; 4]>::try_from(*ip).expect("4 bytes"))),
                    16 => format!("IP:{}", std::net::Ipv6Addr::from(<[u8; 16]>::try_from(*ip).expect("16 bytes"))),
                    _ => format!("IP:{}", data_encoding::HEXLOWER.encode(ip)),
                },
                other => other.to_string(),
            }));
        }
    }
    m.insert("san".into(), Value::List(sans));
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
                r#""public_key":{"algorithm":"id-ecPublicKey","bits":256,"curve":"prime256v1"},"#,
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
        assert_eq!(json(&ca["public_key"]), r#"{"algorithm":"rsaEncryption","bits":2048,"exponent":65537}"#);
        assert_eq!((ca["is_ca"].clone(), ca["self_signed"].clone()), (Value::Bool(true), Value::Bool(true)));
        assert_eq!(json(&ca["key_usage"]), r#"["Key Cert Sign","CRL Sign"]"#);

        assert!(try_op("x509_parse", "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n", &[]).is_err());
        assert!(try_op("x509_parse", "hello", &[]).is_err());
        let commented = format!("# Test Root CA\n{}", &CHAIN[leaf_pem.len()..]);
        assert_eq!(op("x509_parse", commented.as_str(), &[]), all[1]);
        assert!(try_op("x509_parse", Value::Bytes(vec![0x30, 0x03, 1, 2, 3]), &[]).is_err());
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
