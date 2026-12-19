//! X.509 certificates, certificate signing requests and key descriptions.

use std::collections::BTreeMap;

use super::keys::read_der;
use super::prelude::*;

pub static OPS: &[OpDef] = &[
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
];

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

#[cfg(test)]
mod tests {
    use crate::ops::test_util::{op, try_op};
    use crate::value::Value;

    fn json(v: &Value) -> String {
        v.to_json().to_string()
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
}
