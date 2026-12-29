//! Reading keys and key-like arguments, shared by the crypto ops: text/hex/base64
//! arguments, PEM/DER/base64 blocks, and public keys (PEM, certificates, JWK).

use std::cell::RefCell;
use std::rc::Rc;

use data_encoding::{BASE64, BASE64URL_NOPAD, HEXLOWER_PERMISSIVE};

use super::prelude::*;

pub(super) const KEY_FORMATS: &[&str] = &["text", "hex", "base64"];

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

/// The DER blocks in PEM text (with any text around them, as in CA
/// bundles) whose label `want` accepts, with their labels; or the input
/// itself as DER, or as bare base64 of DER (label `None`).
pub(super) fn read_der(raw: &[u8], want: &dyn Fn(&str) -> bool, what: &str) -> Result<Vec<(Option<String>, Vec<u8>)>> {
    let trimmed = raw.trim_ascii();
    if trimmed.windows(10).any(|w| w == b"-----BEGIN") {
        let out: Vec<_> = pem_blocks(&String::from_utf8_lossy(trimmed))?
            .into_iter()
            .filter(|(label, _)| want(label))
            .map(|(label, der)| (Some(label), der))
            .collect();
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

/// Every `-----BEGIN X-----` ... `-----END X-----` block in `text`, as
/// (label, contents). Text between blocks and RFC 1421 headers inside them
/// (`Proc-Type: ...`) are skipped.
pub(super) fn pem_blocks(text: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some(label) = line.strip_prefix("-----BEGIN ").and_then(|l| l.strip_suffix("-----")) else { continue };
        let end = format!("-----END {label}-----");
        let mut b64 = String::new();
        let mut ended = false;
        for line in lines.by_ref() {
            if line == end {
                ended = true;
                break;
            }
            if !line.contains(':') {
                b64.push_str(line);
            }
        }
        if !ended {
            return Err(Error::op(format!("invalid PEM: no {end} line")));
        }
        let der =
            BASE64.decode(b64.as_bytes()).map_err(|_| Error::op(format!("invalid PEM: bad base64 in {label}")))?;
        out.push((label.to_string(), der));
    }
    Ok(out)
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
        let spki =
            if label.as_deref() == Some("CERTIFICATE") { super::x509::certificate_spki(der)? } else { der.clone() };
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

    pub(super) fn from_jwk(j: &serde_json::Value, kid: Option<&str>) -> Result<PublicKey> {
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
}

/// A private key for signing and decrypting.
pub(super) enum PrivateKey {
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
        Self::from_der(der)
    }

    /// From PKCS#8, PKCS#1 (RSA) or SEC1 (EC) DER.
    pub(super) fn from_der(der: &[u8]) -> Result<PrivateKey> {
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

    pub(super) fn describe(&self) -> &'static str {
        match self {
            PrivateKey::Rsa(_) => "an RSA key",
            PrivateKey::P256(_) => "a P-256 key",
            PrivateKey::P384(_) => "a P-384 key",
        }
    }

    pub(super) fn public(&self) -> PublicKey {
        match self {
            PrivateKey::Rsa(k) => PublicKey::Rsa(k.to_public_key()),
            PrivateKey::P256(k) => PublicKey::P256(*k.verifying_key()),
            PrivateKey::P384(k) => PublicKey::P384(*k.verifying_key()),
        }
    }
}

impl PublicKey {
    /// As SubjectPublicKeyInfo DER.
    pub(super) fn to_spki_der(&self) -> Result<Vec<u8>> {
        use p256::pkcs8::EncodePublicKey;
        let doc = match self {
            PublicKey::Rsa(k) => k.to_public_key_der(),
            PublicKey::P256(k) => k.to_public_key_der(),
            PublicKey::P384(k) => k.to_public_key_der(),
        };
        doc.map(|d| d.as_bytes().to_vec()).map_err(|e| Error::op(format!("can't encode the public key: {e}")))
    }

    pub(super) fn describe(&self) -> &'static str {
        match self {
            PublicKey::Rsa(_) => "an RSA key",
            PublicKey::P256(_) => "a P-256 key",
            PublicKey::P384(_) => "a P-384 key",
        }
    }
}

thread_local! {
    // Parsing a key (RSA especially) costs far more than using it once, and
    // a recipe uses the same key for every record: keep the last one.
    static PRIVATE: RefCell<Option<(String, Rc<PrivateKey>)>> = const { RefCell::new(None) };
    static PUBLIC: RefCell<Option<(String, Rc<PublicKey>)>> = const { RefCell::new(None) };
}

pub(super) fn private_key(src: &str) -> Result<Rc<PrivateKey>> {
    if let Some(k) = PRIVATE.with_borrow(|c| c.as_ref().filter(|(s, _)| s == src).map(|(_, k)| k.clone())) {
        return Ok(k);
    }
    let k = Rc::new(PrivateKey::load(src)?);
    PRIVATE.set(Some((src.to_string(), k.clone())));
    Ok(k)
}

/// A public key, or the public half of a private key.
pub(super) fn public_key(src: &str) -> Result<Rc<PublicKey>> {
    if let Some(k) = PUBLIC.with_borrow(|c| c.as_ref().filter(|(s, _)| s == src).map(|(_, k)| k.clone())) {
        return Ok(k);
    }
    let k = if src.contains("PRIVATE KEY-----") { private_key(src)?.public() } else { PublicKey::load(src, None)? };
    let k = Rc::new(k);
    PUBLIC.set(Some((src.to_string(), k.clone())));
    Ok(k)
}
