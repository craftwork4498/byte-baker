//! X.509 certificates, certificate signing requests and key descriptions.

use std::collections::BTreeMap;

use der::asn1::ObjectIdentifier;
use der::oid::AssociatedOid;
use der::{Decode, Encode, Tagged};
use x509_cert::certificate::{CertificateInner, Raw};
use x509_cert::ext::Extension;
use x509_cert::ext::pkix::name::GeneralName;
use x509_cert::ext::pkix::{BasicConstraints, ExtendedKeyUsage, KeyUsage, SubjectAltName};
use x509_cert::name::Name;
use x509_cert::spki::SubjectPublicKeyInfoOwned;

use super::asn1::{int_bits, oid_name, string_value, uint_value};
use super::keys::read_der;
use super::prelude::*;

/// Certificates are read without RFC 5280's extra checks (such as serial
/// number length), so that real-world certificates that bend the rules can
/// still be inspected.
type Certificate = CertificateInner<Raw>;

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
    OpDef {
        name: "crl_parse",
        category: Category::Crypto,
        description: "Read an X.509 certificate revocation list (CRL; PEM, base64 or DER, as served from a CRL \
                      distribution point) into a map: issuer, this_update and next_update (UTC, ISO 8601), signature \
                      algorithm, crl_number, authority_key_id, delta_base (for a delta CRL), revoked_count and \
                      revoked: a list of {serial, date, reason, invalidity_date} with serials written as in \
                      x509_parse, so `crl_parse | get(\"revoked\") | map(get(\"serial\"))` lists them. The \
                      signature is not checked. Like `openssl crl -text`.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(crl_parse),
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

fn crl_parse(v: Value, _: &Args) -> Result<Value> {
    let ders = read_der(&v.into_bytes(), &|l| l == "X509 CRL" || l.ends_with("CRL"), "CRL")?;
    Ok(one_or_list(ders.iter().map(|(_, d)| crl_to_value(d)).collect::<Result<Vec<_>>>()?))
}

/// Colon-separated hex, as serials and key IDs are usually shown.
fn colon_hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

/// RFC 5280's CRLReason names.
fn crl_reason(code: u8) -> String {
    match code {
        0 => "unspecified",
        1 => "keyCompromise",
        2 => "cACompromise",
        3 => "affiliationChanged",
        4 => "superseded",
        5 => "cessationOfOperation",
        6 => "certificateHold",
        8 => "removeFromCRL",
        9 => "privilegeWithdrawn",
        10 => "aACompromise",
        n => return format!("reason {n}"),
    }
    .into()
}

/// An integer extension value: an Int when it fits, else hex.
fn uint_or_hex(b: &[u8]) -> Value {
    uint_value(b).map(Value::Int).unwrap_or_else(|| Value::Text(colon_hex(b)))
}

fn crl_to_value(der: &[u8]) -> Result<Value> {
    use x509_cert::crl::CertificateList;
    use x509_cert::ext::pkix::{AuthorityKeyIdentifier, BaseCrlNumber, CrlNumber};
    let crl = CertificateList::<Raw>::from_der(der).map_err(|e| Error::op(format!("not a valid X.509 CRL: {e}")))?;
    let tbs = &crl.tbs_cert_list;
    let time = |t: &x509_cert::time::Time| Value::Text(iso_utc(t.to_unix_duration().as_secs() as i64));
    let mut m = BTreeMap::new();
    m.insert("version".into(), Value::Int(tbs.version as i64 + 1));
    m.insert("issuer".into(), Value::Text(name_text(&tbs.issuer)));
    m.insert("this_update".into(), time(&tbs.this_update));
    m.insert("next_update".into(), tbs.next_update.as_ref().map(time).unwrap_or(Value::Null));
    m.insert("signature_algorithm".into(), Value::Text(oid_name(&crl.signature_algorithm.oid)));
    for e in tbs.crl_extensions.iter().flatten() {
        match oid_name(&e.extn_id).as_str() {
            "cRLNumber" => {
                if let Some(n) = decode_ext::<CrlNumber>(e) {
                    m.insert("crl_number".into(), uint_or_hex(n.0.as_bytes()));
                }
            }
            "deltaCRLIndicator" => {
                if let Some(n) = decode_ext::<BaseCrlNumber>(e) {
                    m.insert("delta_base".into(), uint_or_hex(n.0.as_bytes()));
                }
            }
            "authorityKeyIdentifier" => {
                if let Some(id) = decode_ext::<AuthorityKeyIdentifier>(e).and_then(|a| a.key_identifier) {
                    m.insert("authority_key_id".into(), Value::Text(colon_hex(id.as_bytes())));
                }
            }
            _ => {}
        }
    }
    let revoked: Vec<Value> = tbs
        .revoked_certificates
        .iter()
        .flatten()
        .map(|r| {
            let mut e = BTreeMap::new();
            e.insert("serial".into(), Value::Text(colon_hex(r.serial_number.as_bytes())));
            e.insert("date".into(), time(&r.revocation_date));
            for x in r.crl_entry_extensions.iter().flatten() {
                match oid_name(&x.extn_id).as_str() {
                    // ENUMERATED: 0a 01 nn.
                    "cRLReason" => {
                        if let [0x0a, 1, code] = x.extn_value.as_bytes() {
                            e.insert("reason".into(), Value::Text(crl_reason(*code)));
                        }
                    }
                    "invalidityDate" => {
                        if let Ok(t) = der::asn1::GeneralizedTime::from_der(x.extn_value.as_bytes()) {
                            e.insert(
                                "invalidity_date".into(),
                                Value::Text(iso_utc(t.to_unix_duration().as_secs() as i64)),
                            );
                        }
                    }
                    _ => {}
                }
            }
            Value::Map(e)
        })
        .collect();
    m.insert("revoked_count".into(), Value::Int(revoked.len() as i64));
    m.insert("revoked".into(), Value::List(revoked));
    Ok(Value::Map(m))
}

/// The SubjectPublicKeyInfo inside a certificate, as DER.
pub(super) fn certificate_spki(der: &[u8]) -> Result<Vec<u8>> {
    let cert = Certificate::from_der(der).map_err(|e| Error::Arg(format!("invalid certificate: {e}")))?;
    cert.tbs_certificate()
        .subject_public_key_info()
        .to_der()
        .map_err(|e| Error::Arg(format!("invalid certificate: {e}")))
}

/// A name as `C=GB, O=Example, CN=example.com`: attributes in the order
/// they appear, multi-valued RDNs joined with `+`.
fn name_text(name: &Name) -> String {
    name.iter_rdn()
        .map(|rdn| {
            rdn.iter()
                .map(|atv| {
                    let value = string_value(atv.value.tag(), atv.value.value())
                        .unwrap_or_else(|| format!("#{}", data_encoding::HEXLOWER.encode(atv.value.value())));
                    format!("{}={value}", oid_name(&atv.oid))
                })
                .collect::<Vec<_>>()
                .join(" + ")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Key sizes for algorithms whose keys don't say (EdDSA, X25519, …).
fn fixed_key_bits(algorithm: &str) -> Option<i64> {
    match algorithm {
        "x25519" | "ed25519" => Some(256),
        "x448" => Some(448),
        "ed448" => Some(456),
        _ => None,
    }
}

fn curve_bits(curve: &str) -> Option<i64> {
    match curve {
        "prime256v1" | "secp256k1" | "brainpoolP256r1" => Some(256),
        "secp384r1" | "brainpoolP384r1" => Some(384),
        "brainpoolP512r1" => Some(512),
        "secp521r1" => Some(521),
        "secp224r1" => Some(224),
        "prime192v1" => Some(192),
        _ => None,
    }
}

type KeyInfo = BTreeMap<String, Value>;

const ID_EC_PUBLIC_KEY: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");

fn rsa_info(n: &[u8], e: &[u8]) -> KeyInfo {
    let mut m = KeyInfo::new();
    m.insert("algorithm".into(), Value::Text("rsaEncryption".into()));
    m.insert("bits".into(), Value::Int(int_bits(n)));
    if let Some(e) = uint_value(e) {
        m.insert("exponent".into(), Value::Int(e));
    }
    m
}

fn ec_info(curve: Option<ObjectIdentifier>, point_len: Option<usize>) -> KeyInfo {
    let mut m = KeyInfo::new();
    m.insert("algorithm".into(), Value::Text("id-ecPublicKey".into()));
    let curve = curve.map(|c| oid_name(&c));
    // An uncompressed point is 04 || x || y.
    let bits = curve.as_deref().and_then(curve_bits).or_else(|| point_len.map(|l| (l as i64 - 1) / 2 * 8));
    if let Some(bits) = bits {
        m.insert("bits".into(), Value::Int(bits));
    }
    if let Some(c) = curve {
        m.insert("curve".into(), Value::Text(c));
    }
    m
}

/// The summary of a public key: algorithm, bits, exponent (RSA), curve
/// (EC), and the SHA-256 of its SubjectPublicKeyInfo (as used for pinning).
fn spki_summary(spki: &SubjectPublicKeyInfoOwned) -> KeyInfo {
    use sha2::{Digest, Sha256};
    let alg = oid_name(&spki.algorithm.oid);
    let key = spki.subject_public_key.raw_bytes();
    let mut m = if spki.algorithm.oid == ID_EC_PUBLIC_KEY {
        let curve = spki.algorithm.parameters.as_ref().and_then(|p| p.decode_as::<ObjectIdentifier>().ok());
        ec_info(curve, Some(key.len()))
    } else if let Some(rsa) =
        matches!(alg.as_str(), "rsaEncryption" | "rsassaPss" | "rsaesOaep").then(|| pkcs1_public(key)).flatten()
    {
        rsa
    } else {
        let mut m = KeyInfo::new();
        if let Some(bits) = fixed_key_bits(&alg) {
            m.insert("bits".into(), Value::Int(bits));
        }
        m
    };
    m.insert("algorithm".into(), Value::Text(alg));
    if let Ok(der) = spki.to_der() {
        m.insert("spki_sha256".into(), Value::Text(data_encoding::HEXLOWER.encode(&Sha256::digest(der))));
    }
    m
}

/// PKCS#1 RSAPrivateKey.
fn pkcs1_private(der: &[u8]) -> Option<KeyInfo> {
    let k = pkcs1::RsaPrivateKey::<pkcs1::UintRef>::from_der(der).ok()?;
    Some(rsa_info(k.modulus.as_bytes(), k.public_exponent.as_bytes()))
}

/// PKCS#1 RSAPublicKey.
fn pkcs1_public(der: &[u8]) -> Option<KeyInfo> {
    let k = pkcs1::RsaPublicKey::<pkcs1::UintRef>::from_der(der).ok()?;
    Some(rsa_info(k.modulus.as_bytes(), k.public_exponent.as_bytes()))
}

/// SEC1 ECPrivateKey; the curve comes from PKCS#8 when it wraps one.
fn sec1_private(der: &[u8], curve: Option<ObjectIdentifier>) -> Option<KeyInfo> {
    let k = sec1::EcPrivateKey::from_der(der).ok()?;
    Some(ec_info(curve.or_else(|| k.parameters.and_then(|p| p.named_curve())), k.public_key.map(<[u8]>::len)))
}

/// PKCS#8 PrivateKeyInfo.
fn pkcs8_private(der: &[u8]) -> Option<KeyInfo> {
    let k = pkcs8::PrivateKeyInfoRef::from_der(der).ok()?;
    let algorithm = oid_name(&k.algorithm.oid);
    let inner = k.private_key.as_bytes();
    Some(match algorithm.as_str() {
        "rsaEncryption" | "rsassaPss" => {
            let mut m = pkcs1_private(inner)?;
            m.insert("algorithm".into(), Value::Text(algorithm));
            m
        }
        "id-ecPublicKey" => sec1_private(inner, k.algorithm.parameters_oid().ok())?,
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

/// A key layout to try: (public or private, format name, reader).
type KeyReader<'a> = (&'static str, &'static str, &'a dyn Fn() -> Option<KeyInfo>);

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
                let spki = || SubjectPublicKeyInfoOwned::from_der(der).ok().map(|k| spki_summary(&k));
                let tries: [KeyReader; 5] = [
                    ("public key", "SubjectPublicKeyInfo", &spki),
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

fn general_names(names: &[GeneralName]) -> Value {
    Value::List(
        names
            .iter()
            .map(|name| {
                Value::Text(match name {
                    GeneralName::DnsName(d) => format!("DNS:{d}"),
                    GeneralName::Rfc822Name(e) => format!("email:{e}"),
                    GeneralName::UniformResourceIdentifier(u) => format!("URI:{u}"),
                    GeneralName::IpAddress(ip) => {
                        let ip = ip.as_bytes();
                        match ip.len() {
                            4 => format!("IP:{}", std::net::Ipv4Addr::from(<[u8; 4]>::try_from(ip).expect("4 bytes"))),
                            16 => {
                                format!("IP:{}", std::net::Ipv6Addr::from(<[u8; 16]>::try_from(ip).expect("16 bytes")))
                            }
                            _ => format!("IP:{}", data_encoding::HEXLOWER.encode(ip)),
                        }
                    }
                    GeneralName::DirectoryName(n) => format!("dirName:{}", name_text(n)),
                    GeneralName::RegisteredId(oid) => format!("RID:{oid}"),
                    GeneralName::OtherName(o) => format!("otherName:{}", oid_name(&o.type_id)),
                    GeneralName::EdiPartyName(_) => "ediPartyName".into(),
                })
            })
            .collect(),
    )
}

const KEY_USAGES: &[&str] = &[
    "Digital Signature",
    "Non Repudiation",
    "Key Encipherment",
    "Data Encipherment",
    "Key Agreement",
    "Key Cert Sign",
    "CRL Sign",
    "Encipher Only",
    "Decipher Only",
];

fn key_usages(ku: &KeyUsage) -> Vec<Value> {
    let bits = ku.0.bits();
    KEY_USAGES.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).map(|(_, n)| Value::Text((*n).into())).collect()
}

fn decode_ext<'a, T: Decode<'a>>(e: &'a Extension) -> Option<T> {
    T::from_der(e.extn_value.as_bytes()).ok()
}

fn csr_to_value(der: &[u8]) -> Result<Value> {
    let csr = x509_cert::request::CertReq::from_der(der)
        .map_err(|e| Error::op(format!("not a valid certificate request: {e}")))?;
    let info = &csr.info;
    let mut m = BTreeMap::new();
    m.insert("subject".into(), Value::Text(name_text(&info.subject)));
    m.insert("public_key".into(), Value::Map(spki_summary(&info.public_key)));
    m.insert("signature_algorithm".into(), Value::Text(oid_name(&csr.algorithm.oid)));
    let mut san = Value::List(vec![]);
    let mut exts = Vec::new();
    let requested = info
        .attributes
        .iter()
        .filter(|a| a.oid == x509_cert::request::ExtensionReq::OID)
        .flat_map(|a| a.values.iter())
        .filter_map(|v| v.decode_as::<x509_cert::request::ExtensionReq>().ok())
        .flat_map(|r| r.0);
    for e in requested {
        match oid_name(&e.extn_id).as_str() {
            "subjectAltName" => {
                if let Some(s) = decode_ext::<SubjectAltName>(&e) {
                    san = general_names(&s.0);
                }
            }
            "basicConstraints" => {
                if let Some(b) = decode_ext::<BasicConstraints>(&e) {
                    exts.push(Value::Text(format!("basicConstraints CA:{}", b.ca)));
                }
            }
            "keyUsage" => {
                if let Some(k) = decode_ext::<KeyUsage>(&e) {
                    let names: Vec<String> = key_usages(&k).into_iter().filter_map(|v| v.into_text().ok()).collect();
                    exts.push(Value::Text(format!("keyUsage {}", names.join(", "))));
                }
            }
            "extendedKeyUsage" => exts.push(Value::Text("extendedKeyUsage".into())),
            _ => {}
        }
    }
    m.insert("san".into(), san);
    m.insert("other_extensions".into(), Value::List(exts));
    Ok(Value::Map(m))
}

fn cert_to_value(der: &[u8]) -> Result<Value> {
    use sha1::Sha1;
    use sha2::{Digest, Sha256};
    let cert = Certificate::from_der(der).map_err(|e| Error::op(format!("not a valid X.509 certificate: {e}")))?;
    let tbs = cert.tbs_certificate();
    let text = |s: String| Value::Text(s);
    let mut m = BTreeMap::new();
    m.insert("version".into(), Value::Int(tbs.version() as i64 + 1));
    let serial: Vec<String> = tbs.serial_number().as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    m.insert("serial".into(), text(serial.join(":")));
    m.insert("subject".into(), text(name_text(tbs.subject())));
    m.insert("issuer".into(), text(name_text(tbs.issuer())));
    let time = |t: x509_cert::time::Time| iso_utc(t.to_unix_duration().as_secs() as i64);
    m.insert("not_before".into(), text(time(tbs.validity().not_before)));
    m.insert("not_after".into(), text(time(tbs.validity().not_after)));
    m.insert("signature_algorithm".into(), text(oid_name(&cert.signature_algorithm().oid)));
    m.insert("self_signed".into(), Value::Bool(tbs.subject() == tbs.issuer()));
    m.insert("public_key".into(), Value::Map(spki_summary(tbs.subject_public_key_info())));

    let (mut sans, mut is_ca, mut usages, mut eku) = (Value::List(vec![]), false, vec![], vec![]);
    for e in tbs.extensions().into_iter().flatten() {
        match oid_name(&e.extn_id).as_str() {
            "subjectAltName" => {
                if let Some(s) = decode_ext::<SubjectAltName>(e) {
                    sans = general_names(&s.0);
                }
            }
            "basicConstraints" => is_ca = decode_ext::<BasicConstraints>(e).is_some_and(|b| b.ca),
            "keyUsage" => usages = decode_ext::<KeyUsage>(e).map(|k| key_usages(&k)).unwrap_or_default(),
            "extendedKeyUsage" => {
                for oid in decode_ext::<ExtendedKeyUsage>(e).map(|x| x.0).unwrap_or_default() {
                    let name = oid_name(&oid);
                    eku.push(text(if name == "anyExtendedKeyUsage" { "any".into() } else { name }));
                }
            }
            _ => {}
        }
    }
    m.insert("san".into(), sans);
    m.insert("is_ca".into(), Value::Bool(is_ca));
    m.insert("key_usage".into(), Value::List(usages));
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

    #[test]
    fn parses_crls() {
        // testdata/crl/make_crl.py; the values are those `openssl crl -text` shows.
        let pem = include_str!("testdata/crl/crl.pem");
        let v = op("crl_parse", pem, &[]);
        assert_eq!(
            json(&v),
            concat!(
                r#"{"authority_key_id":"36:86:88:db:f0:97:0c:af:8d:27:8d:9b:50:5d:36:31:13:20:0a:87","crl_number":42,"#,
                r#""issuer":"C=GB, O=Byte Baker Test, CN=Test CRL CA","next_update":"2026-12-08T09:30:00Z","#,
                r#""revoked":[{"date":"2026-11-28T09:30:00Z","serial":"10:01"},"#,
                r#"{"date":"2026-11-29T09:30:00Z","reason":"keyCompromise","serial":"1a:fd:a5:95:67:c3:4f:68:20:8b:46:43:2d:b9:2a:7b:64:23:52:d5"},"#,
                r#"{"date":"2026-11-30T09:30:00Z","invalidity_date":"2026-11-20T00:00:00Z","reason":"superseded","serial":"07"}],"#,
                r#""revoked_count":3,"signature_algorithm":"ecdsa-with-SHA256","this_update":"2026-12-01T09:30:00Z","version":2}"#
            )
        );
        let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = data_encoding::BASE64.decode(b64.as_bytes()).unwrap();
        assert_eq!(op("crl_parse", Value::Bytes(der), &[]), v);
        assert!(try_op("crl_parse", CHAIN, &[]).is_err());
    }
}
