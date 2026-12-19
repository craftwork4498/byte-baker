//! Public-key cryptography: RSA encryption and signatures, ECDSA signatures.

use std::cell::RefCell;
use std::rc::Rc;

use getrandom::SysRng;
use getrandom::rand_core::UnwrapErr;
use sha2::Digest;

use super::crypto::{PublicKey, key_bytes, read_der};
use super::prelude::*;

const RSA_HASHES: &[&str] = &["sha1", "sha256", "sha384", "sha512"];
const EC_HASHES: &[&str] = &["auto", "sha1", "sha256", "sha384", "sha512"];
const SIG_FORMATS: &[&str] = &["hex", "base64"];

const PUBLIC_KEY_HELP: &str = "Public key: PEM or base64 (a public key, certificate or private key) or a JWK";
const PRIVATE_KEY_HELP: &str = "Private key: PEM or base64 (PKCS#8, PKCS#1 or SEC1), not encrypted";

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "rsa_encrypt",
        category: Category::Crypto,
        description: "Encrypt with an RSA public key, using OAEP (with `hash` for the padding and MGF1) or PKCS#1 v1.5 \
                      padding. The output is random each time and as long as the key's modulus. OpenSSL's \
                      `pkeyutl -decrypt` reads OAEP with SHA-256 given `-pkeyopt rsa_padding_mode:oaep -pkeyopt \
                      rsa_oaep_md:sha256`. Keys are usually long: pass them in a variable (`-v key=\"$(cat key.pem)\"`).",
        args: &[
            ArgSpec::text_req("key", PUBLIC_KEY_HELP),
            ArgSpec::choice("padding", &["oaep", "pkcs1"], "oaep", "Padding scheme"),
            ArgSpec::choice("hash", RSA_HASHES, "sha256", "Hash for OAEP"),
        ],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(rsa_encrypt),
    },
    OpDef {
        name: "rsa_decrypt",
        category: Category::Crypto,
        description: "Decrypt with an RSA private key, the reverse of rsa_encrypt. `padding` and `hash` must match \
                      the ones used to encrypt.",
        args: &[
            ArgSpec::text_req("key", PRIVATE_KEY_HELP),
            ArgSpec::choice("padding", &["oaep", "pkcs1"], "oaep", "Padding scheme"),
            ArgSpec::choice("hash", RSA_HASHES, "sha256", "Hash for OAEP"),
        ],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(rsa_decrypt),
    },
    OpDef {
        name: "rsa_sign",
        category: Category::Crypto,
        description: "Sign the input with an RSA private key: PKCS#1 v1.5 (the same bytes as `openssl dgst -sign`) \
                      or PSS with a salt as long as the hash. Returns the signature bytes; follow with to_hex or \
                      to_base64 to print it.",
        args: &[
            ArgSpec::text_req("key", PRIVATE_KEY_HELP),
            ArgSpec::choice("hash", RSA_HASHES, "sha256", "Hash of the message"),
            ArgSpec::choice("padding", &["pkcs1", "pss"], "pkcs1", "Signature scheme"),
        ],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(rsa_sign),
    },
    OpDef {
        name: "rsa_verify",
        category: Category::Crypto,
        description: "Check an RSA signature of the input: true if `signature` matches, else false. PSS signatures \
                      with any salt length are accepted. Use as a condition: `where rsa_verify(key=$key, \
                      signature=$sig)`.",
        args: &[
            ArgSpec::text_req("key", PUBLIC_KEY_HELP),
            ArgSpec::text_req("signature", "The signature"),
            ArgSpec::choice("signature_format", SIG_FORMATS, "hex", "How the signature is written"),
            ArgSpec::choice("hash", RSA_HASHES, "sha256", "Hash of the message"),
            ArgSpec::choice("padding", &["pkcs1", "pss"], "pkcs1", "Signature scheme"),
        ],
        input: Kind::Bytes,
        output: Kind::Bool,
        run: Runner::Sync(rsa_verify),
    },
    OpDef {
        name: "ecdsa_sign",
        category: Category::Crypto,
        description: "Sign the input with an ECDSA private key on P-256 or P-384. Signatures are deterministic \
                      (RFC 6979). `der` is the format of `openssl dgst -sign`; `raw` is r and s side by side, as in \
                      JWTs and WebCrypto. `auto` hashes with SHA-256 for P-256 and SHA-384 for P-384.",
        args: &[
            ArgSpec::text_req("key", PRIVATE_KEY_HELP),
            ArgSpec::choice("hash", EC_HASHES, "auto", "Hash of the message"),
            ArgSpec::choice("format", &["der", "raw"], "der", "Signature format"),
        ],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(ecdsa_sign),
    },
    OpDef {
        name: "ecdsa_verify",
        category: Category::Crypto,
        description: "Check an ECDSA signature (P-256 or P-384) of the input: true if `signature` matches, else \
                      false. Takes DER or raw (r and s) signatures.",
        args: &[
            ArgSpec::text_req("key", PUBLIC_KEY_HELP),
            ArgSpec::text_req("signature", "The signature, DER or raw"),
            ArgSpec::choice("signature_format", SIG_FORMATS, "hex", "How the signature is written"),
            ArgSpec::choice("hash", EC_HASHES, "auto", "Hash of the message"),
        ],
        input: Kind::Bytes,
        output: Kind::Bool,
        run: Runner::Sync(ecdsa_verify),
    },
];

/// A private key for signing and decrypting.
enum PrivateKey {
    Rsa(rsa::PrivateKey),
    P256(p256::ecdsa::SigningKey),
    P384(p384::ecdsa::SigningKey),
}

impl PrivateKey {
    fn load(src: &str) -> Result<PrivateKey> {
        let ders = read_der(src.trim().as_bytes(), &|l| l.ends_with("PRIVATE KEY"), "private key")?;
        let (label, der) = &ders[0];
        if label.as_deref() == Some("ENCRYPTED PRIVATE KEY") {
            return Err(Error::Arg(
                "encrypted private keys aren't supported; decrypt it first (openssl pkey -in key.pem)".into(),
            ));
        }
        use p256::pkcs8::DecodePrivateKey;
        use rsa::pkcs1::DecodeRsaPrivateKey;
        if let Ok(k) = rsa::PrivateKey::from_pkcs8_der(der).or_else(|_| rsa::PrivateKey::from_pkcs1_der(der)) {
            return Ok(PrivateKey::Rsa(k));
        }
        if let Ok(k) = p256::SecretKey::from_pkcs8_der(der).or_else(|_| p256::SecretKey::from_sec1_der(der)) {
            return Ok(PrivateKey::P256(k.into()));
        }
        if let Ok(k) = p384::SecretKey::from_pkcs8_der(der).or_else(|_| p384::SecretKey::from_sec1_der(der)) {
            return Ok(PrivateKey::P384(k.into()));
        }
        Err(Error::Arg("unsupported private key: expected RSA, P-256 or P-384".into()))
    }

    fn describe(&self) -> &'static str {
        match self {
            PrivateKey::Rsa(_) => "an RSA key",
            PrivateKey::P256(_) => "a P-256 key",
            PrivateKey::P384(_) => "a P-384 key",
        }
    }

    fn public(&self) -> PublicKey {
        match self {
            PrivateKey::Rsa(k) => PublicKey::Rsa(k.to_public_key()),
            PrivateKey::P256(k) => PublicKey::P256(*k.verifying_key()),
            PrivateKey::P384(k) => PublicKey::P384(*k.verifying_key()),
        }
    }
}

fn describe_public(k: &PublicKey) -> &'static str {
    match k {
        PublicKey::Rsa(_) => "an RSA key",
        PublicKey::P256(_) => "a P-256 key",
        PublicKey::P384(_) => "a P-384 key",
    }
}

thread_local! {
    // Parsing a key (RSA especially) costs far more than using it once, and
    // a recipe uses the same key for every record: keep the last one.
    static PRIVATE: RefCell<Option<(String, Rc<PrivateKey>)>> = const { RefCell::new(None) };
    static PUBLIC: RefCell<Option<(String, Rc<PublicKey>)>> = const { RefCell::new(None) };
}

fn private_key(src: &str) -> Result<Rc<PrivateKey>> {
    if let Some(k) = PRIVATE.with_borrow(|c| c.as_ref().filter(|(s, _)| s == src).map(|(_, k)| k.clone())) {
        return Ok(k);
    }
    let k = Rc::new(PrivateKey::load(src)?);
    PRIVATE.set(Some((src.to_string(), k.clone())));
    Ok(k)
}

/// A public key, or the public half of a private key.
fn public_key(src: &str) -> Result<Rc<PublicKey>> {
    if let Some(k) = PUBLIC.with_borrow(|c| c.as_ref().filter(|(s, _)| s == src).map(|(_, k)| k.clone())) {
        return Ok(k);
    }
    let k = if src.contains("PRIVATE KEY-----") { private_key(src)?.public() } else { PublicKey::load(src, None)? };
    let k = Rc::new(k);
    PUBLIC.set(Some((src.to_string(), k.clone())));
    Ok(k)
}

fn rng() -> UnwrapErr<SysRng> {
    UnwrapErr(SysRng)
}

/// Run `$body` with `$D` bound to the hash type named by `$name`.
macro_rules! with_hash {
    ($name:expr, $D:ident => $body:expr) => {
        match $name {
            "sha1" => {
                type $D = sha1::Sha1;
                $body
            }
            "sha384" => {
                type $D = sha2::Sha384;
                $body
            }
            "sha512" => {
                type $D = sha2::Sha512;
                $body
            }
            _ => {
                type $D = sha2::Sha256;
                $body
            }
        }
    };
}

fn rsa_public(a: &Args) -> Result<Rc<PublicKey>> {
    let k = public_key(a.str("key"))?;
    match *k {
        PublicKey::Rsa(_) => Ok(k),
        ref other => Err(Error::Arg(format!("this needs an RSA key, not {}", describe_public(other)))),
    }
}

fn rsa_private(a: &Args) -> Result<Rc<PrivateKey>> {
    let k = private_key(a.str("key"))?;
    match *k {
        PrivateKey::Rsa(_) => Ok(k),
        ref other => Err(Error::Arg(format!("this needs an RSA key, not {}", other.describe()))),
    }
}

fn rsa_encrypt(v: Value, a: &Args) -> Result<Value> {
    let k = rsa_public(a)?;
    let PublicKey::Rsa(k) = &*k else { unreachable!() };
    let msg = v.into_bytes();
    let out = if a.str("padding") == "pkcs1" {
        k.encrypt(&mut rng(), rsa::Pkcs1v15Encrypt, &msg)
    } else {
        with_hash!(a.str("hash"), D => k.encrypt(&mut rng(), rsa::Oaep::<D>::new(), &msg))
    };
    out.map(Value::Bytes)
        .map_err(|e| Error::op(format!("RSA encryption failed: {e} (the input may be too long for the key)")))
}

fn rsa_decrypt(v: Value, a: &Args) -> Result<Value> {
    let k = rsa_private(a)?;
    let PrivateKey::Rsa(k) = &*k else { unreachable!() };
    let msg = v.into_bytes();
    let out = if a.str("padding") == "pkcs1" {
        k.decrypt_blinded(&mut rng(), rsa::Pkcs1v15Encrypt, &msg)
    } else {
        with_hash!(a.str("hash"), D => k.decrypt_blinded(&mut rng(), rsa::Oaep::<D>::new(), &msg))
    };
    // Deliberately vague: details of padding failures help attackers.
    out.map(Value::Bytes).map_err(|_| Error::op("RSA decryption failed: wrong key, padding or hash, or corrupt data"))
}

fn rsa_sign(v: Value, a: &Args) -> Result<Value> {
    use rsa::signature::{RandomizedSigner, SignatureEncoding, Signer};
    let k = rsa_private(a)?;
    let PrivateKey::Rsa(k) = &*k else { unreachable!() };
    let msg = v.into_bytes();
    let sig = if a.str("padding") == "pss" {
        with_hash!(a.str("hash"), D => rsa::pss::SigningKey::<D>::new(k.clone()).sign_with_rng(&mut rng(), &msg).to_vec())
    } else {
        with_hash!(a.str("hash"), D => rsa::pkcs1v15::SigningKey::<D>::new(k.clone()).sign(&msg).to_vec())
    };
    Ok(Value::Bytes(sig))
}

fn signature_arg(a: &Args) -> Result<Vec<u8>> {
    key_bytes(a, "signature", "signature_format")
}

fn rsa_verify(v: Value, a: &Args) -> Result<Value> {
    use rsa::signature::Verifier;
    let k = rsa_public(a)?;
    let PublicKey::Rsa(k) = &*k else { unreachable!() };
    let sig = signature_arg(a)?;
    let msg = v.into_bytes();
    let ok = if a.str("padding") == "pss" {
        rsa::pss::Signature::try_from(&sig[..]).is_ok_and(|s| {
            with_hash!(a.str("hash"), D => rsa::pss::VerifyingKey::<D>::new_with_auto_salt_len(k.clone()).verify(&msg, &s).is_ok())
        })
    } else {
        rsa::pkcs1v15::Signature::try_from(&sig[..]).is_ok_and(|s| {
            with_hash!(a.str("hash"), D => rsa::pkcs1v15::VerifyingKey::<D>::new(k.clone()).verify(&msg, &s).is_ok())
        })
    };
    Ok(Value::Bool(ok))
}

/// The digest ECDSA signs: `hash`, or the curve's own hash for `auto`.
fn ec_digest(hash: &str, curve_hash: &str, msg: &[u8]) -> Vec<u8> {
    let hash = if hash == "auto" { curve_hash } else { hash };
    with_hash!(hash, D => D::digest(msg).to_vec())
}

fn ecdsa_sign(v: Value, a: &Args) -> Result<Value> {
    use p256::ecdsa::signature::hazmat::PrehashSigner;
    let k = private_key(a.str("key"))?;
    let msg = v.into_bytes();
    let der = a.str("format") == "der";
    let fail = |e: p256::ecdsa::Error| Error::op(format!("ECDSA signing failed: {e}"));
    let sig = match &*k {
        PrivateKey::P256(k) => {
            let s: p256::ecdsa::Signature = k.sign_prehash(&ec_digest(a.str("hash"), "sha256", &msg)).map_err(fail)?;
            if der { s.to_der().as_bytes().to_vec() } else { s.to_bytes().to_vec() }
        }
        PrivateKey::P384(k) => {
            let s: p384::ecdsa::Signature = k.sign_prehash(&ec_digest(a.str("hash"), "sha384", &msg)).map_err(fail)?;
            if der { s.to_der().as_bytes().to_vec() } else { s.to_bytes().to_vec() }
        }
        other => return Err(Error::Arg(format!("this needs a P-256 or P-384 key, not {}", other.describe()))),
    };
    Ok(Value::Bytes(sig))
}

fn ecdsa_verify(v: Value, a: &Args) -> Result<Value> {
    use p256::ecdsa::signature::hazmat::PrehashVerifier;
    let k = public_key(a.str("key"))?;
    let sig = signature_arg(a)?;
    let msg = v.into_bytes();
    let ok = match &*k {
        PublicKey::P256(k) => p256::ecdsa::Signature::from_der(&sig)
            .or_else(|_| p256::ecdsa::Signature::from_slice(&sig))
            .is_ok_and(|s| k.verify_prehash(&ec_digest(a.str("hash"), "sha256", &msg), &s).is_ok()),
        PublicKey::P384(k) => p384::ecdsa::Signature::from_der(&sig)
            .or_else(|_| p384::ecdsa::Signature::from_slice(&sig))
            .is_ok_and(|s| k.verify_prehash(&ec_digest(a.str("hash"), "sha384", &msg), &s).is_ok()),
        other => return Err(Error::Arg(format!("this needs a P-256 or P-384 key, not {}", describe_public(other)))),
    };
    Ok(Value::Bool(ok))
}

#[cfg(test)]
mod tests {
    use crate::ops::test_util::{op, try_op};
    use crate::value::Value;

    macro_rules! td {
        ($f:literal) => {
            include_str!(concat!("testdata/sig/", $f))
        };
    }

    /// The message OpenSSL signed and encrypted for the files in testdata/sig.
    const MSG: &str = "byte baker";

    fn hex(v: &Value) -> String {
        match v {
            Value::Bytes(b) => data_encoding::HEXLOWER.encode(b),
            other => panic!("expected bytes, got {other:?}"),
        }
    }

    fn unhex(s: &str) -> Value {
        Value::Bytes(data_encoding::HEXLOWER_PERMISSIVE.decode(s.trim().as_bytes()).unwrap())
    }

    fn args(pairs: &[(&'static str, &str)]) -> Vec<(&'static str, Value)> {
        pairs.iter().map(|(k, v)| (*k, Value::from(*v))).collect()
    }

    fn verify(op_name: &str, key: &str, sig: &str, extra: &[(&'static str, &str)]) -> bool {
        let mut a = args(&[("key", key), ("signature", sig)]);
        a.extend(args(extra));
        op(op_name, MSG, &a) == Value::Bool(true)
    }

    #[test]
    fn rsa_pkcs1_signatures_match_openssl() {
        let want = td!("rsa-pkcs1-sha256.sig.hex").trim();
        for key in [td!("rsa.pem"), td!("rsa.pkcs1.pem")] {
            assert_eq!(hex(&op("rsa_sign", MSG, &args(&[("key", key)]))), want);
        }
        for key in [td!("rsa.pub.pem"), td!("rsa.pem")] {
            assert!(verify("rsa_verify", key, want, &[]));
            assert!(!verify("rsa_verify", key, want, &[("hash", "sha512")]));
        }
        let mut bad = want.to_string();
        bad.replace_range(0..2, "00");
        assert!(!verify("rsa_verify", td!("rsa.pub.pem"), &bad, &[]));
        assert!(!verify("rsa_verify", td!("rsa.pub.pem"), "00", &[]));
    }

    #[test]
    fn rsa_pss_signatures() {
        let pss = &[("padding", "pss"), ("hash", "sha512")];
        assert!(verify("rsa_verify", td!("rsa.pub.pem"), td!("rsa-pss-sha512.sig.hex").trim(), pss));
        let mut a = args(&[("key", td!("rsa.pem"))]);
        a.extend(args(pss));
        let sig = op("rsa_sign", MSG, &a);
        assert_ne!(sig, op("rsa_sign", MSG, &a), "PSS signatures are randomised");
        assert!(verify("rsa_verify", td!("rsa.pub.pem"), &hex(&sig), pss));
        assert!(!verify("rsa_verify", td!("rsa.pub.pem"), &hex(&sig), &[("padding", "pss")]));
    }

    #[test]
    fn rsa_decrypts_openssl_and_round_trips() {
        let key = &[("key", td!("rsa.pem"))];
        let oaep = op("rsa_decrypt", unhex(td!("rsa-oaep-sha256.bin.hex")), &args(key));
        assert_eq!(oaep, Value::Bytes(MSG.as_bytes().to_vec()));
        let pkcs1 = op("rsa_decrypt", unhex(td!("rsa-pkcs1.bin.hex")), &args(&[key[0], ("padding", "pkcs1")]));
        assert_eq!(pkcs1, Value::Bytes(MSG.as_bytes().to_vec()));
        assert!(try_op("rsa_decrypt", unhex(td!("rsa-pkcs1.bin.hex")), &args(key)).is_err());

        for (padding, hash) in [("oaep", "sha1"), ("oaep", "sha512"), ("pkcs1", "sha256")] {
            let p = [("padding", padding), ("hash", hash)];
            let mut enc_args = args(&[("key", td!("rsa.pub.pem"))]);
            enc_args.extend(args(&p));
            let ct = op("rsa_encrypt", MSG, &enc_args);
            assert_eq!(hex(&ct).len(), 512);
            let mut dec_args = args(key);
            dec_args.extend(args(&p));
            assert_eq!(op("rsa_decrypt", ct, &dec_args), Value::Bytes(MSG.as_bytes().to_vec()));
        }
        let too_long = "x".repeat(300);
        let err = try_op("rsa_encrypt", too_long, &args(&[("key", td!("rsa.pub.pem"))])).unwrap_err().to_string();
        assert!(err.contains("too long"), "{err}");
    }

    #[test]
    fn ecdsa_verifies_openssl_and_round_trips() {
        assert!(verify("ecdsa_verify", td!("ec256.pub.pem"), td!("ec256-sha256.der.hex").trim(), &[]));
        assert!(verify("ecdsa_verify", td!("ec384.pub.pem"), td!("ec384-sha384.der.hex").trim(), &[]));
        assert!(!verify(
            "ecdsa_verify",
            td!("ec384.pub.pem"),
            td!("ec384-sha384.der.hex").trim(),
            &[("hash", "sha256")]
        ));
        assert!(!verify("ecdsa_verify", td!("ec256.pub.pem"), td!("ec384-sha384.der.hex").trim(), &[]));

        for (key, public, raw_len) in [
            (td!("ec256.pem"), td!("ec256.pub.pem"), 64),
            (td!("ec256.sec1.pem"), td!("ec256.pub.pem"), 64),
            (td!("ec384.pem"), td!("ec384.pub.pem"), 96),
        ] {
            let der = op("ecdsa_sign", MSG, &args(&[("key", key)]));
            assert_eq!(der, op("ecdsa_sign", MSG, &args(&[("key", key)])), "RFC 6979 signatures are deterministic");
            let raw = op("ecdsa_sign", MSG, &args(&[("key", key), ("format", "raw")]));
            assert_eq!(hex(&raw).len(), raw_len * 2);
            for sig in [&der, &raw] {
                assert!(verify("ecdsa_verify", public, &hex(sig), &[]));
                assert!(verify("ecdsa_verify", key, &hex(sig), &[]), "a private key verifies too");
            }
            let sha512 = op("ecdsa_sign", MSG, &args(&[("key", key), ("hash", "sha512")]));
            assert!(verify("ecdsa_verify", public, &hex(&sha512), &[("hash", "sha512")]));
            assert!(!verify("ecdsa_verify", public, &hex(&sha512), &[]));
        }
        let b64 = data_encoding::BASE64
            .encode(&data_encoding::HEXLOWER.decode(td!("ec256-sha256.der.hex").trim().as_bytes()).unwrap());
        assert!(verify("ecdsa_verify", td!("ec256.pub.pem"), &b64, &[("signature_format", "base64")]));
    }

    #[test]
    fn wrong_keys_are_errors() {
        let cases = [
            ("rsa_sign", td!("ec256.pem")),
            ("rsa_encrypt", td!("ec256.pub.pem")),
            ("ecdsa_sign", td!("rsa.pem")),
            ("rsa_sign", td!("rsa.pub.pem")),
            ("rsa_sign", "not a key"),
        ];
        for (name, key) in cases {
            let a = args(&[("key", key), ("signature", "00")]);
            assert!(try_op(name, MSG, &a).is_err(), "{name}");
        }
        let a = args(&[("key", td!("ec256.pub.pem")), ("signature", "00")]);
        assert!(try_op("rsa_verify", MSG, &a).unwrap_err().to_string().contains("needs an RSA key"));
        let enc = "-----BEGIN ENCRYPTED PRIVATE KEY-----\nMAA=\n-----END ENCRYPTED PRIVATE KEY-----\n";
        assert!(try_op("rsa_sign", MSG, &args(&[("key", enc)])).unwrap_err().to_string().contains("encrypted"));
    }
}
