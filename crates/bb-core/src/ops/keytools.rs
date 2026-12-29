//! Working with keys: generate key pairs, take the public key out of a
//! private key, certificate or CSR, convert PEM and JWK, JWK thumbprints and
//! ECDSA signature formats.

use std::collections::BTreeMap;

use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use der::{Decode, Encode};
use getrandom::SysRng;
use getrandom::rand_core::UnwrapErr;

use super::asn1::pem_encode;
use super::keys::{PrivateKey, PublicKey, read_der};
use super::prelude::*;
use crate::registry::{ArgKind, Dflt};

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "key_generate",
        category: Category::Crypto,
        description: "Generate a new key pair: RSA (2048, 3072 or 4096 bits, exponent 65537) or ECDSA on P-256 or \
                      P-384. Returns {private, public}: PKCS#8 and SubjectPublicKeyInfo PEM (what `openssl genpkey` \
                      and `openssl pkey -pubout` write), or JWKs with format=jwk. The input is ignored. RSA keys \
                      take a moment, longer in the browser (a few seconds for 4096 bits). Also known as keygen or \
                      making a key pair.",
        args: &[
            ArgSpec::choice("type", &["p256", "p384", "rsa2048", "rsa3072", "rsa4096"], "p256", "Key type"),
            ArgSpec::choice("format", &["pem", "jwk"], "pem", "How to write the keys"),
        ],
        input: Kind::Any,
        output: Kind::Map,
        run: Runner::Sync(key_generate),
    },
    OpDef {
        name: "public_key",
        category: Category::Crypto,
        description: "The public key of a private key, certificate, certificate request or JWK, as \
                      SubjectPublicKeyInfo PEM (`openssl pkey -pubout`, `openssl x509 -pubkey`, `openssl req \
                      -pubkey`), DER or a JWK. Certificates and requests give their key whatever its algorithm \
                      (Ed25519, P-521...); private keys and JWKs must be RSA, P-256 or P-384. A PKCS#1 `RSA PUBLIC \
                      KEY` comes out as SubjectPublicKeyInfo. A bundle or list uses the first key.",
        args: &[ArgSpec::choice("format", &["pem", "der", "jwk"], "pem", "Output format")],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(public_key),
    },
    OpDef {
        name: "to_jwk",
        category: Category::Crypto,
        description: "Convert a key to a JSON Web Key (RFC 7517) map: {kty, n, e} for RSA or {kty, crv, x, y} for \
                      EC (P-256, P-384), plus the private members (d, and p, q, dp, dq, qi for RSA) when the input \
                      is a private key, unless public_only is set. kid adds a key ID. Takes the same inputs as \
                      public_key (so a certificate gives its key's JWK). PEM to JWK; json_format \
                      prints it, and from_jwk is the reverse.",
        args: &[
            ArgSpec::text("kid", "", "Key ID to add (none when empty)"),
            ArgSpec::bool("public_only", false, "Leave out the private members"),
        ],
        input: Kind::Any,
        output: Kind::Map,
        run: Runner::Sync(to_jwk),
    },
    OpDef {
        name: "from_jwk",
        category: Category::Crypto,
        description: "Convert a JSON Web Key (text or a map; RSA or EC on P-256/P-384) to PEM: PKCS#8 `PRIVATE KEY` \
                      when it has private members, else SubjectPublicKeyInfo `PUBLIC KEY`. For a JWK set ({keys: \
                      [...]}), kid picks the key (needed when there is more than one). A private JWK is checked: \
                      its public members must match. JWK to PEM; to_jwk is the reverse.",
        args: &[
            ArgSpec::text("kid", "", "Key ID to pick from a JWK set"),
            ArgSpec::choice("format", &["pem", "der"], "pem", "Output format"),
        ],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(from_jwk),
    },
    OpDef {
        name: "jwk_thumbprint",
        category: Category::Crypto,
        description: "The RFC 7638 thumbprint of a key: the hash of its required JWK members (kty, n, e or crv, x, y) \
                      as compact JSON in sorted order, in base64url. Used as a key ID (kid) and in ACME account \
                      keys. Takes the same keys as public_key; a private key gives its public key's thumbprint.",
        args: &[ArgSpec::choice("hash", &["sha256", "sha384", "sha512"], "sha256", "Hash")],
        input: Kind::Any,
        output: Kind::Text,
        run: Runner::Sync(jwk_thumbprint),
    },
    OpDef {
        name: "ecdsa_signature_convert",
        category: Category::Crypto,
        description: "Convert an ECDSA (or DSA) signature between DER (a SEQUENCE of r and s: OpenSSL, Java, X.509) \
                      and raw (r and s side by side at a fixed width: JWS/JWT, WebCrypto, PKCS#11), or into a map \
                      of r and s in hex. The input is bytes in either form (DER is recognised) or a map {r, s} \
                      of hex text or integers. size is the width of r and s in bytes for raw output: by default \
                      the smallest of 32 (P-256, secp256k1), 48 (P-384) and 66 (P-521) that fits. Works for any \
                      curve; nothing is verified.",
        args: &[
            ArgSpec::choice("to", &["raw", "der", "map"], "raw", "Output form"),
            ArgSpec { name: "size", kind: ArgKind::Int, default: Dflt::Null, help: "Bytes per integer for raw" },
        ],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(ecdsa_signature_convert),
    },
];

fn rng() -> UnwrapErr<SysRng> {
    UnwrapErr(SysRng)
}

fn b64u(b: &[u8]) -> Value {
    Value::Text(BASE64URL_NOPAD.encode(b))
}

/// A key read from the input: private, or public as SubjectPublicKeyInfo
/// DER (which may be an algorithm we can't otherwise use).
enum Key {
    Private(Box<PrivateKey>),
    Public(Vec<u8>),
}

impl Key {
    fn spki(&self) -> Result<Vec<u8>> {
        match self {
            Key::Private(k) => k.public().to_spki_der(),
            Key::Public(spki) => Ok(spki.clone()),
        }
    }

    fn public(&self) -> Result<PublicKey> {
        match self {
            Key::Private(k) => Ok(k.public()),
            // Bare base64 of DER is one of the forms load reads.
            Key::Public(spki) => PublicKey::load(&data_encoding::BASE64.encode(spki), None),
        }
    }
}

fn jwk_json(v: Value) -> Result<serde_json::Value> {
    match v {
        Value::Map(_) => Ok(v.to_json()),
        other => {
            let text = other.into_text()?;
            serde_json::from_str(text.trim()).map_err(|e| Error::op(format!("invalid JWK: {e}")))
        }
    }
}

fn is_jwk(v: &Value) -> bool {
    match v {
        Value::Map(_) => true,
        Value::Text(t) => t.trim_start().starts_with('{'),
        Value::Bytes(b) => b.trim_ascii_start().starts_with(b"{"),
        _ => false,
    }
}

/// The key in the input, in any of the forms KEY_INPUT lists.
fn read_key(v: Value, kid: Option<&str>) -> Result<Key> {
    if is_jwk(&v) {
        let j = jwk_json(v)?;
        let j = pick_jwk(&j, kid)?;
        return Ok(if j.get("d").is_some() {
            Key::Private(Box::new(private_from_jwk(j)?))
        } else {
            Key::Public(PublicKey::from_jwk(j, None)?.to_spki_der()?)
        });
    }
    let raw = match v {
        Value::List(items) => {
            items.into_iter().next().ok_or_else(|| Error::op("no key: the list is empty"))?.into_bytes()
        }
        other => other.into_bytes(),
    };
    let ders = read_der(
        &raw,
        &|l| l.ends_with("KEY") || l.ends_with("CERTIFICATE") || l.ends_with("CERTIFICATE REQUEST"),
        "key, certificate or certificate request",
    )?;
    let (label, der) = &ders[0];
    match label.as_deref() {
        Some("ENCRYPTED PRIVATE KEY") => {
            Err(Error::op("encrypted private keys aren't supported; decrypt it first (openssl pkey -in key.pem)"))
        }
        Some(l) if l.ends_with("PRIVATE KEY") => Ok(Key::Private(Box::new(PrivateKey::from_der(der)?))),
        Some("CERTIFICATE") | Some("TRUSTED CERTIFICATE") | Some("X509 CERTIFICATE") => {
            Ok(Key::Public(super::x509::certificate_spki(der)?))
        }
        Some(l) if l.ends_with("CERTIFICATE REQUEST") => Ok(Key::Public(csr_spki(der)?)),
        Some("RSA PUBLIC KEY") => Ok(Key::Public(pkcs1_to_spki(der)?)),
        Some(_) => spki_check(der).map(Key::Public),
        // Bare DER or base64: try each layout.
        None => spki_check(der)
            .map(Key::Public)
            .or_else(|_| super::x509::certificate_spki(der).map(Key::Public))
            .or_else(|_| csr_spki(der).map(Key::Public))
            .or_else(|_| PrivateKey::from_der(der).map(|k| Key::Private(Box::new(k))))
            .or_else(|_| pkcs1_to_spki(der).map(Key::Public))
            .map_err(|_| Error::op("not a key, certificate or certificate request this can read")),
    }
}

fn spki_check(der: &[u8]) -> Result<Vec<u8>> {
    x509_cert::spki::SubjectPublicKeyInfoOwned::from_der(der)
        .map(|_| der.to_vec())
        .map_err(|e| Error::op(format!("invalid public key: {e}")))
}

fn csr_spki(der: &[u8]) -> Result<Vec<u8>> {
    let req = x509_cert::request::CertReq::from_der(der)
        .map_err(|e| Error::op(format!("invalid certificate request: {e}")))?;
    req.info.public_key.to_der().map_err(|e| Error::op(format!("invalid certificate request: {e}")))
}

fn pkcs1_to_spki(der: &[u8]) -> Result<Vec<u8>> {
    use rsa::pkcs1::DecodeRsaPublicKey;
    let k = rsa::PublicKey::from_pkcs1_der(der).map_err(|e| Error::op(format!("invalid RSA public key: {e}")))?;
    PublicKey::Rsa(k).to_spki_der()
}

/// One key from a JWK or a JWK set.
fn pick_jwk<'a>(j: &'a serde_json::Value, kid: Option<&str>) -> Result<&'a serde_json::Value> {
    let Some(keys) = j.get("keys").and_then(|k| k.as_array()) else { return Ok(j) };
    let found = match kid {
        Some(kid) => keys.iter().find(|k| k.get("kid").and_then(|v| v.as_str()) == Some(kid)),
        None if keys.len() == 1 => keys.first(),
        None => {
            return Err(Error::Arg(format!("the JWK set has {} keys: pick one with kid", keys.len())));
        }
    };
    found.ok_or_else(|| Error::Arg(format!("no key with kid {:?} in the JWK set", kid.unwrap_or_default())))
}

fn jwk_field(j: &serde_json::Value, name: &str) -> Result<Vec<u8>> {
    let s = j.get(name).and_then(|v| v.as_str()).ok_or_else(|| Error::op(format!("JWK has no \"{name}\"")))?;
    BASE64URL_NOPAD
        .decode(s.trim_end_matches('=').as_bytes())
        .map_err(|_| Error::op(format!("JWK \"{name}\" isn't base64url")))
}

/// A private key from a JWK with private members, checked against its
/// public members.
fn private_from_jwk(j: &serde_json::Value) -> Result<PrivateKey> {
    match j.get("kty").and_then(|v| v.as_str()) {
        Some("RSA") => {
            let uint = |name: &str| -> Result<rsa::BoxedUint> {
                Ok(rsa::BoxedUint::from_be_slice_vartime(&jwk_field(j, name)?))
            };
            let primes = match (j.get("p"), j.get("q")) {
                (Some(_), Some(_)) => vec![uint("p")?, uint("q")?],
                _ => vec![],
            };
            let k = rsa::PrivateKey::from_components(uint("n")?, uint("e")?, uint("d")?, primes)
                .map_err(|e| Error::op(format!("invalid RSA JWK: {e}")))?;
            k.validate().map_err(|e| Error::op(format!("invalid RSA JWK: {e}")))?;
            Ok(PrivateKey::Rsa(k))
        }
        Some("EC") => {
            let d = jwk_field(j, "d")?;
            let k = match j.get("crv").and_then(|v| v.as_str()) {
                Some("P-256") => PrivateKey::P256(
                    p256::SecretKey::from_slice(&d).map_err(|_| Error::op("invalid P-256 JWK: bad \"d\""))?.into(),
                ),
                Some("P-384") => PrivateKey::P384(
                    p384::SecretKey::from_slice(&d).map_err(|_| Error::op("invalid P-384 JWK: bad \"d\""))?.into(),
                ),
                other => return Err(Error::op(format!("unsupported EC curve {other:?} (P-256 and P-384 are)"))),
            };
            let public = public_jwk(&k.public());
            if public.get("x") != Some(&b64u(&jwk_field(j, "x")?))
                || public.get("y") != Some(&b64u(&jwk_field(j, "y")?))
            {
                return Err(Error::op("invalid EC JWK: x and y don't belong to d"));
            }
            Ok(k)
        }
        other => Err(Error::op(format!("unsupported JWK key type {other:?} (RSA and EC are)"))),
    }
}

/// The required public members of a key's JWK (RFC 7638's set).
fn public_jwk(k: &PublicKey) -> BTreeMap<String, Value> {
    use p256::elliptic_curve::sec1::ToSec1Point;
    use rsa::traits::PublicKeyParts;
    let text = |s: &str| Value::Text(s.into());
    let ec = |crv: &str, point: &[u8]| {
        let half = (point.len() - 1) / 2;
        BTreeMap::from([
            ("kty".into(), text("EC")),
            ("crv".into(), text(crv)),
            ("x".into(), b64u(&point[1..1 + half])),
            ("y".into(), b64u(&point[1 + half..])),
        ])
    };
    match k {
        PublicKey::Rsa(k) => BTreeMap::from([
            ("kty".into(), text("RSA")),
            ("n".into(), b64u(&k.n_bytes())),
            ("e".into(), b64u(&k.e_bytes())),
        ]),
        PublicKey::P256(k) => ec("P-256", k.as_affine().to_sec1_point(false).as_bytes()),
        PublicKey::P384(k) => ec("P-384", k.as_affine().to_sec1_point(false).as_bytes()),
    }
}

fn private_jwk(k: &PrivateKey) -> Result<BTreeMap<String, Value>> {
    let mut m = public_jwk(&k.public());
    match k {
        PrivateKey::Rsa(k) => {
            use rsa::pkcs1::EncodeRsaPrivateKey;
            // Every member comes from the PKCS#1 encoding, already big-endian.
            let doc = k.to_pkcs1_der().map_err(|e| Error::op(format!("can't encode the RSA key: {e}")))?;
            let p = pkcs1::RsaPrivateKey::<pkcs1::UintRef>::from_der(doc.as_bytes())
                .map_err(|e| Error::op(format!("can't encode the RSA key: {e}")))?;
            for (name, v) in [
                ("d", p.private_exponent),
                ("p", p.prime1),
                ("q", p.prime2),
                ("dp", p.exponent1),
                ("dq", p.exponent2),
                ("qi", p.coefficient),
            ] {
                m.insert(name.into(), b64u(v.as_bytes()));
            }
        }
        PrivateKey::P256(k) => {
            m.insert("d".into(), b64u(&k.to_bytes()));
        }
        PrivateKey::P384(k) => {
            m.insert("d".into(), b64u(&k.to_bytes()));
        }
    }
    Ok(m)
}

fn private_pkcs8(k: &PrivateKey) -> Result<Vec<u8>> {
    use p256::pkcs8::EncodePrivateKey;
    let doc = match k {
        PrivateKey::Rsa(k) => k.to_pkcs8_der(),
        PrivateKey::P256(k) => p256::SecretKey::from(k).to_pkcs8_der(),
        PrivateKey::P384(k) => p384::SecretKey::from(k).to_pkcs8_der(),
    };
    doc.map(|d| d.as_bytes().to_vec()).map_err(|e| Error::op(format!("can't encode the private key: {e}")))
}

fn key_generate(_: Value, a: &Args) -> Result<Value> {
    use p256::elliptic_curve::Generate;
    let k = match a.str("type") {
        "p256" => PrivateKey::P256(p256::SecretKey::generate_from_rng(&mut rng()).into()),
        "p384" => PrivateKey::P384(p384::SecretKey::generate_from_rng(&mut rng()).into()),
        t => {
            let bits =
                t.trim_start_matches("rsa").parse().map_err(|_| Error::Arg(format!("unknown key type {t:?}")))?;
            PrivateKey::Rsa(
                rsa::PrivateKey::new(&mut rng(), bits)
                    .map_err(|e| Error::op(format!("RSA key generation failed: {e}")))?,
            )
        }
    };
    let (private, public) = if a.str("format") == "jwk" {
        (Value::Map(private_jwk(&k)?), Value::Map(public_jwk(&k.public())))
    } else {
        (
            Value::Text(pem_encode("PRIVATE KEY", &private_pkcs8(&k)?)),
            Value::Text(pem_encode("PUBLIC KEY", &k.public().to_spki_der()?)),
        )
    };
    Ok(Value::Map(BTreeMap::from([("private".into(), private), ("public".into(), public)])))
}

fn public_key(v: Value, a: &Args) -> Result<Value> {
    let k = read_key(v, None)?;
    Ok(match a.str("format") {
        "jwk" => Value::Map(public_jwk(&k.public()?)),
        "der" => Value::Bytes(k.spki()?),
        _ => Value::Text(pem_encode("PUBLIC KEY", &k.spki()?)),
    })
}

fn to_jwk(v: Value, a: &Args) -> Result<Value> {
    let k = read_key(v, None)?;
    let mut m = match &k {
        Key::Private(p) if !a.bool("public_only") => private_jwk(p)?,
        _ => public_jwk(&k.public()?),
    };
    if !a.str("kid").is_empty() {
        m.insert("kid".into(), Value::Text(a.str("kid").into()));
    }
    Ok(Value::Map(m))
}

fn from_jwk(v: Value, a: &Args) -> Result<Value> {
    if !is_jwk(&v) {
        return Err(Error::op("from_jwk needs a JWK: JSON text or a map"));
    }
    let kid = Some(a.str("kid")).filter(|k| !k.is_empty());
    let (label, der) = match read_key(v, kid)? {
        Key::Private(k) => ("PRIVATE KEY", private_pkcs8(&k)?),
        Key::Public(spki) => ("PUBLIC KEY", spki),
    };
    Ok(if a.str("format") == "der" { Value::Bytes(der) } else { Value::Text(pem_encode(label, &der)) })
}

fn jwk_thumbprint(v: Value, a: &Args) -> Result<Value> {
    let m = public_jwk(&read_key(v, None)?.public()?);
    // BTreeMap order is RFC 7638's lexicographic order; the values are
    // base64url and member names, which need no JSON escaping.
    let json = m
        .iter()
        .map(|(k, v)| format!("\"{k}\":\"{}\"", if let Value::Text(t) = v { t.as_str() } else { "" }))
        .collect::<Vec<_>>()
        .join(",");
    let digest = super::digests::digest(a.str("hash"), format!("{{{json}}}").as_bytes())?;
    Ok(Value::Text(BASE64URL_NOPAD.encode(&digest)))
}

// ---------- ECDSA signatures ----------

/// r and s from a DER `SEQUENCE { INTEGER r, INTEGER s }` that fills `b`.
fn sig_from_der(b: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    fn len(b: &[u8], i: &mut usize) -> Option<usize> {
        let first = *b.get(*i)?;
        *i += 1;
        match first {
            0..=0x7f => Some(first as usize),
            0x81 => {
                let n = *b.get(*i)? as usize;
                *i += 1;
                (n >= 0x80).then_some(n)
            }
            0x82 => {
                let n = u16::from_be_bytes([*b.get(*i)?, *b.get(*i + 1)?]) as usize;
                *i += 2;
                (n >= 0x100).then_some(n)
            }
            _ => None,
        }
    }
    fn int(b: &[u8], i: &mut usize) -> Option<Vec<u8>> {
        if *b.get(*i)? != 0x02 {
            return None;
        }
        *i += 1;
        let n = len(b, i)?;
        let v = b.get(*i..*i + n)?;
        *i += n;
        // Positive: no sign bit set, and at most one leading zero.
        if v.is_empty() || v[0] & 0x80 != 0 || (v.len() > 1 && v[0] == 0 && v[1] & 0x80 == 0) {
            return None;
        }
        Some(v.iter().copied().skip_while(|&x| x == 0).collect())
    }
    let mut i = 0;
    if *b.first()? != 0x30 {
        return None;
    }
    i += 1;
    let n = len(b, &mut i)?;
    if i + n != b.len() {
        return None;
    }
    let r = int(b, &mut i)?;
    let s = int(b, &mut i)?;
    (i == b.len()).then_some((r, s))
}

fn der_int(v: &[u8], out: &mut Vec<u8>) {
    let v: Vec<u8> = v.iter().copied().skip_while(|&x| x == 0).collect();
    let mut body = Vec::with_capacity(v.len() + 1);
    if v.first().is_none_or(|&x| x & 0x80 != 0) {
        body.push(0);
    }
    body.extend(v);
    out.push(0x02);
    der_len(body.len(), out);
    out.extend(body);
}

fn der_len(n: usize, out: &mut Vec<u8>) {
    match n {
        0..=0x7f => out.push(n as u8),
        0x80..=0xff => out.extend([0x81, n as u8]),
        _ => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
}

fn sig_part(m: &BTreeMap<String, Value>, name: &str) -> Result<Vec<u8>> {
    match m.get(name) {
        Some(Value::Int(i)) if *i >= 0 => Ok(i.to_be_bytes().to_vec()),
        Some(Value::Text(t)) => {
            let t = t.trim().trim_start_matches("0x");
            let t = if t.len() % 2 == 1 { format!("0{t}") } else { t.to_string() };
            data_encoding::HEXLOWER_PERMISSIVE
                .decode(t.as_bytes())
                .map_err(|_| Error::op(format!("signature \"{name}\" isn't hex")))
        }
        Some(Value::Bytes(b)) => Ok(b.clone()),
        _ => Err(Error::op(format!("the signature map needs \"{name}\" (hex text or a non-negative integer)"))),
    }
}

fn ecdsa_signature_convert(v: Value, a: &Args) -> Result<Value> {
    let (r, s) = match v {
        Value::Map(m) => (sig_part(&m, "r")?, sig_part(&m, "s")?),
        other => {
            let b = other.into_bytes();
            match sig_from_der(&b) {
                Some(rs) => rs,
                None if !b.is_empty() && b.len().is_multiple_of(2) => {
                    let (r, s) = b.split_at(b.len() / 2);
                    (r.to_vec(), s.to_vec())
                }
                None => {
                    return Err(Error::op(format!(
                        "not an ECDSA signature: not DER, and {} bytes can't be raw r and s",
                        b.len()
                    )));
                }
            }
        }
    };
    let trim = |v: &[u8]| v.iter().copied().skip_while(|&x| x == 0).collect::<Vec<u8>>();
    let (r, s) = (trim(&r), trim(&s));
    let longest = r.len().max(s.len());
    let size = match a.get("size") {
        Value::Int(n) => {
            let n = usize::try_from(*n).ok().filter(|n| (1..=1024).contains(n));
            n.ok_or_else(|| Error::Arg("size must be between 1 and 1024".into()))?
        }
        _ => [32, 48, 66].into_iter().find(|&n| n >= longest).unwrap_or(longest),
    };
    if longest > size {
        return Err(Error::op(format!("r or s is {longest} bytes, longer than size={size}")));
    }
    let fixed = |v: &[u8]| {
        let mut out = vec![0u8; size - v.len()];
        out.extend_from_slice(v);
        out
    };
    Ok(match a.str("to") {
        "der" => {
            let mut body = Vec::new();
            der_int(&r, &mut body);
            der_int(&s, &mut body);
            let mut out = vec![0x30];
            der_len(body.len(), &mut out);
            out.extend(body);
            Value::Bytes(out)
        }
        "map" => Value::Map(BTreeMap::from([
            ("r".into(), Value::Text(HEXLOWER.encode(&fixed(&r)))),
            ("s".into(), Value::Text(HEXLOWER.encode(&fixed(&s)))),
        ])),
        _ => Value::Bytes([fixed(&r), fixed(&s)].concat()),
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

    macro_rules! td {
        ($f:literal) => {
            include_str!(concat!("testdata/sig/", $f))
        };
    }

    #[test]
    fn public_keys_match_openssl() {
        // `openssl pkey -pubout` of each private key (see testdata/sig).
        for (key, public) in [
            (td!("rsa.pem"), td!("rsa.pub.pem")),
            (td!("rsa.pkcs1.pem"), td!("rsa.pub.pem")),
            (td!("ec256.pem"), td!("ec256.pub.pem")),
            (td!("ec256.sec1.pem"), td!("ec256.pub.pem")),
            (td!("ec384.pem"), td!("ec384.pub.pem")),
            (td!("ec384.pub.pem"), td!("ec384.pub.pem")),
        ] {
            assert_eq!(op("public_key", key, &[]), Value::from(public));
        }
        // Thumbprints from jwcrypto.
        assert_eq!(
            op("jwk_thumbprint", td!("rsa.pub.pem"), &[]),
            Value::from("WZlG5usV-Yu4Hz-ErjXrdf9JinH5fEaGEJkdgTRSUcY")
        );
        assert_eq!(
            op("jwk_thumbprint", td!("ec384.pem"), &[]),
            Value::from("MV7mO8zAmcwgsrB-KsJgz_gDvCWeAwAoRXE0iHiHLME")
        );
        assert!(try_op("public_key", "not a key", &[]).is_err());
    }

    #[test]
    fn jwk_round_trips() {
        for key in [td!("rsa.pem"), td!("ec256.pem"), td!("ec384.pem")] {
            let jwk = op("to_jwk", key, &[("kid", "k1".into())]);
            let m = jwk.clone().into_map().unwrap();
            assert_eq!(m["kid"], Value::from("k1"));
            assert!(m.contains_key("d"));
            // Back to the same PKCS#8 PEM OpenSSL wrote, from a map or JSON text.
            assert_eq!(op("from_jwk", jwk.clone(), &[]), Value::from(key));
            assert_eq!(op("from_jwk", Value::Text(jwk.to_json().to_string()), &[]), Value::from(key));
            let public = op("to_jwk", key, &[("public_only", true.into())]);
            assert!(!public.clone().into_map().unwrap().contains_key("d"));
            assert_eq!(op("from_jwk", public, &[]), op("public_key", key, &[]));
        }
        // A JWK set needs kid when it has more than one key.
        let set = format!(
            r#"{{"keys":[{},{}]}}"#,
            op("to_jwk", td!("ec256.pub.pem"), &[("kid", "a".into())]).to_json(),
            op("to_jwk", td!("ec384.pub.pem"), &[("kid", "b".into())]).to_json()
        );
        assert_eq!(op("from_jwk", set.as_str(), &[("kid", "b".into())]), Value::from(td!("ec384.pub.pem")));
        assert!(try_op("from_jwk", set.as_str(), &[]).unwrap_err().to_string().contains("kid"));
        // A private JWK whose x and y belong to another key is refused.
        let mut m = op("to_jwk", td!("ec256.pem"), &[]).into_map().unwrap();
        let other = op("key_generate", Value::Null, &[("format", "jwk".into())]).into_map().unwrap();
        m.insert("x".into(), other["public"].clone().into_map().unwrap()["x"].clone());
        assert!(try_op("from_jwk", Value::Map(m), &[]).unwrap_err().to_string().contains("don't belong"));
    }

    #[test]
    fn generated_keys_work() {
        for t in ["p256", "p384"] {
            let pair = op("key_generate", Value::Null, &[("type", t.into())]).into_map().unwrap();
            let sig = op("ecdsa_sign", "hi", &[("key", pair["private"].clone())]);
            let sig = data_encoding::HEXLOWER.encode(&sig.into_bytes());
            let ok = op("ecdsa_verify", "hi", &[("key", pair["public"].clone()), ("signature", sig.as_str().into())]);
            assert_eq!(ok, Value::Bool(true), "{t}");
        }
    }

    #[test]
    fn ecdsa_signature_forms() {
        // OpenSSL's DER signature (testdata/sig) to raw and back; both verify.
        let der = td!("ec256-sha256.der.hex").split_whitespace().collect::<String>();
        let raw = op("ecdsa_signature_convert", hex(&der), &[]);
        assert_eq!(raw.clone().into_bytes().len(), 64);
        assert_eq!(to_hex(op("ecdsa_signature_convert", raw.clone(), &[("to", "der".into())])), der);
        let raw_hex = to_hex(raw);
        let ok = op(
            "ecdsa_verify",
            "byte baker",
            &[("key", td!("ec256.pub.pem").into()), ("signature", raw_hex.as_str().into())],
        );
        assert_eq!(ok, Value::Bool(true));
        // r with its top bit set gets a leading zero in DER; a map goes both ways.
        let m = op(
            "ecdsa_signature_convert",
            hex(&format!("{}{}", "ff".repeat(32), "01".repeat(32))),
            &[("to", "map".into())],
        );
        assert_eq!(m.clone().into_map().unwrap()["r"], Value::from("ff".repeat(32)));
        let d = to_hex(op("ecdsa_signature_convert", m, &[("to", "der".into())]));
        assert!(d.starts_with("3045022100ff"), "{d}");
        assert!(try_op("ecdsa_signature_convert", hex("010203"), &[]).is_err());
        assert!(try_op("ecdsa_signature_convert", hex(&"11".repeat(64)), &[("size", Value::Int(16))]).is_err());
    }
}
