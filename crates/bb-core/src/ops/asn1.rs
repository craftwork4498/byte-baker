//! ASN.1 / DER: a generic parser (`asn1_parse`), and the names and string
//! decoding shared with the X.509 ops.
//!
//! Built on the RustCrypto `der` crate, which RSA, ECDSA and `x509-cert` use
//! too, so there is one ASN.1 implementation in the build.

use std::collections::BTreeMap;

use der::asn1::{AnyRef, ObjectIdentifier};
use der::{Decode, Reader, SliceReader, Tag, Tagged};

use super::keys::{pem_blocks, read_der};
use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "asn1_parse",
        category: Category::Data,
        description: "Parse DER-encoded ASN.1 (PEM, base64 or raw bytes) into a tree, like `openssl asn1parse`. \
                      Each element is a map with `tag` (SEQUENCE, INTEGER, OBJECT IDENTIFIER, [0], ...), `offset` and \
                      `length` (of its contents), and either `children` or a `value`: integers as numbers (hex text \
                      when larger than 64 bits), OIDs in dotted form with a `name` when known, strings as text, times \
                      as written, BIT and OCTET STRINGs as hex (with `children` too when they hold DER, as \
                      certificate extensions do). Several top-level elements give a list.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(asn1_parse),
    },
    OpDef {
        name: "oid_encode",
        category: Category::Data,
        description: "Encode an object identifier (OID) in dotted form, such as \"1.2.840.113549.1.1.11\", as \
                      the bytes DER uses for it (2a 86 48 86 f7 0d 01 01 0b), for OID to hex. A name `asn1_parse` \
                      knows (\"sha256WithRSAEncryption\", \"CN\", \"prime256v1\"...) works too. With `tlv`, the \
                      tag (06) and length are included, giving a complete DER element. Arcs can be any size. \
                      `oid_decode` is the reverse.",
        args: &[ArgSpec::bool("tlv", false, "Include the OBJECT IDENTIFIER tag and length")],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(oid_encode),
    },
    OpDef {
        name: "oid_decode",
        category: Category::Data,
        description: "Decode the DER bytes of an object identifier (OID) into dotted form: \
                      2a 86 48 86 f7 0d 01 01 0b -> \"1.2.840.113549.1.1.11\", for hex to OID (use `from_hex` \
                      first). By default the input is just the contents; with `tlv`, it must start with the tag \
                      (06) and length. `asn1_parse` names well-known OIDs inside a larger structure; \
                      `oid_encode` is the reverse.",
        args: &[ArgSpec::bool("tlv", false, "The input starts with the OBJECT IDENTIFIER tag and length")],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(oid_decode),
    },
    OpDef {
        name: "to_pem",
        category: Category::Crypto,
        description: "Wrap binary data, usually DER (a certificate, key or CSR), in PEM: a `-----BEGIN LABEL-----` \
                      line, the base64 in 64-character lines, and an END line, as OpenSSL writes it. The label is \
                      up to you (CERTIFICATE, PUBLIC KEY, PRIVATE KEY, CERTIFICATE REQUEST, X509 CRL...); the data \
                      isn't checked. For DER to PEM; `from_pem` is the reverse, and `pgp_armour` does OpenPGP's \
                      variant.",
        args: &[ArgSpec::text("label", "CERTIFICATE", "The word(s) for the BEGIN and END lines")],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(to_pem),
    },
    OpDef {
        name: "from_pem",
        category: Category::Crypto,
        description: "Unwrap PEM into its binary data (usually DER), for PEM to DER or PEM to hex. Text around the \
                      blocks (as in CA bundles) and RFC 1421 headers inside them (`Proc-Type: ...`) are skipped. \
                      Gives the first block, or the first with a given `label` (\"CERTIFICATE\"); with `all`, a list \
                      of every matching block as {label, data}. A block with no END line or bad base64 is an \
                      error. `to_pem` is the reverse.",
        args: &[
            ArgSpec::text("label", "", "Only blocks with this label (any label when empty)"),
            ArgSpec::bool("all", false, "Return every block as a list of {label, data}"),
        ],
        input: Kind::Text,
        output: Kind::Any,
        run: Runner::Sync(from_pem),
    },
];

/// Names for the OIDs people meet in certificates and keys, as OpenSSL
/// writes them. Anything else is shown in dotted form.
const OID_NAMES: &[(&str, &str)] = &[
    // Public key algorithms
    ("1.2.840.113549.1.1.1", "rsaEncryption"),
    ("1.2.840.113549.1.1.7", "rsaesOaep"),
    ("1.2.840.113549.1.1.10", "rsassaPss"),
    ("1.2.840.10045.2.1", "id-ecPublicKey"),
    ("1.2.840.10040.4.1", "dsa"),
    ("1.3.101.110", "x25519"),
    ("1.3.101.111", "x448"),
    ("1.3.101.112", "ed25519"),
    ("1.3.101.113", "ed448"),
    // Signature algorithms
    ("1.2.840.113549.1.1.4", "md5WithRSAEncryption"),
    ("1.2.840.113549.1.1.5", "sha1WithRSAEncryption"),
    ("1.2.840.113549.1.1.11", "sha256WithRSAEncryption"),
    ("1.2.840.113549.1.1.12", "sha384WithRSAEncryption"),
    ("1.2.840.113549.1.1.13", "sha512WithRSAEncryption"),
    ("1.2.840.113549.1.1.14", "sha224WithRSAEncryption"),
    ("1.2.840.10045.4.1", "ecdsa-with-SHA1"),
    ("1.2.840.10045.4.3.1", "ecdsa-with-SHA224"),
    ("1.2.840.10045.4.3.2", "ecdsa-with-SHA256"),
    ("1.2.840.10045.4.3.3", "ecdsa-with-SHA384"),
    ("1.2.840.10045.4.3.4", "ecdsa-with-SHA512"),
    ("1.2.840.10040.4.3", "dsa-with-SHA1"),
    ("2.16.840.1.101.3.4.3.2", "dsa-with-SHA256"),
    // Curves
    ("1.2.840.10045.3.1.1", "prime192v1"),
    ("1.2.840.10045.3.1.7", "prime256v1"),
    ("1.3.132.0.10", "secp256k1"),
    ("1.3.132.0.33", "secp224r1"),
    ("1.3.132.0.34", "secp384r1"),
    ("1.3.132.0.35", "secp521r1"),
    ("1.3.36.3.3.2.8.1.1.7", "brainpoolP256r1"),
    ("1.3.36.3.3.2.8.1.1.11", "brainpoolP384r1"),
    ("1.3.36.3.3.2.8.1.1.13", "brainpoolP512r1"),
    // Hashes
    ("1.3.14.3.2.26", "sha1"),
    ("2.16.840.1.101.3.4.2.1", "sha256"),
    ("2.16.840.1.101.3.4.2.2", "sha384"),
    ("2.16.840.1.101.3.4.2.3", "sha512"),
    ("2.16.840.1.101.3.4.2.4", "sha224"),
    // Name attributes
    ("2.5.4.3", "CN"),
    ("2.5.4.4", "SN"),
    ("2.5.4.5", "serialNumber"),
    ("2.5.4.6", "C"),
    ("2.5.4.7", "L"),
    ("2.5.4.8", "ST"),
    ("2.5.4.9", "street"),
    ("2.5.4.10", "O"),
    ("2.5.4.11", "OU"),
    ("2.5.4.12", "title"),
    ("2.5.4.17", "postalCode"),
    ("2.5.4.42", "GN"),
    ("2.5.4.43", "initials"),
    ("2.5.4.46", "dnQualifier"),
    ("2.5.4.65", "pseudonym"),
    ("2.5.4.97", "organizationIdentifier"),
    ("1.2.840.113549.1.9.1", "emailAddress"),
    ("0.9.2342.19200300.100.1.1", "UID"),
    ("0.9.2342.19200300.100.1.25", "DC"),
    // Extensions and attributes
    ("2.5.29.14", "subjectKeyIdentifier"),
    ("2.5.29.15", "keyUsage"),
    ("2.5.29.17", "subjectAltName"),
    ("2.5.29.19", "basicConstraints"),
    ("2.5.29.20", "cRLNumber"),
    ("2.5.29.21", "cRLReason"),
    ("2.5.29.24", "invalidityDate"),
    ("2.5.29.27", "deltaCRLIndicator"),
    ("2.5.29.28", "issuingDistributionPoint"),
    ("2.5.29.29", "certificateIssuer"),
    ("2.5.29.31", "cRLDistributionPoints"),
    ("2.5.29.32", "certificatePolicies"),
    ("2.5.29.35", "authorityKeyIdentifier"),
    ("2.5.29.37", "extendedKeyUsage"),
    ("1.3.6.1.5.5.7.1.1", "authorityInfoAccess"),
    ("1.2.840.113549.1.9.14", "extensionRequest"),
    // Extended key usages
    ("2.5.29.37.0", "anyExtendedKeyUsage"),
    ("1.3.6.1.5.5.7.3.1", "serverAuth"),
    ("1.3.6.1.5.5.7.3.2", "clientAuth"),
    ("1.3.6.1.5.5.7.3.3", "codeSigning"),
    ("1.3.6.1.5.5.7.3.4", "emailProtection"),
    ("1.3.6.1.5.5.7.3.8", "timeStamping"),
    ("1.3.6.1.5.5.7.3.9", "OCSPSigning"),
];

fn known_name(oid: &ObjectIdentifier) -> Option<&'static str> {
    let dotted = oid.to_string();
    OID_NAMES.iter().find(|(o, _)| *o == dotted).map(|(_, n)| *n)
}

/// An OID's name (OpenSSL's short name for the common ones), or its dotted form.
pub(super) fn oid_name(oid: &ObjectIdentifier) -> String {
    known_name(oid).map_or_else(|| oid.to_string(), str::to_string)
}

/// The text of an ASN.1 string (UTF8String, PrintableString, IA5String,
/// TeletexString as Latin-1, BMPString, UniversalString, ...), or `None` for
/// other types.
pub(super) fn string_value(tag: Tag, bytes: &[u8]) -> Option<String> {
    match tag {
        Tag::Utf8String
        | Tag::PrintableString
        | Tag::Ia5String
        | Tag::NumericString
        | Tag::VisibleString
        | Tag::UtcTime
        | Tag::GeneralizedTime => Some(String::from_utf8_lossy(bytes).into_owned()),
        Tag::TeletexString | Tag::VideotexString => Some(bytes.iter().map(|&b| char::from(b)).collect()),
        Tag::BmpString => {
            let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
            Some(String::from_utf16_lossy(&units))
        }
        _ if tag.number().value() == 28 && tag.class() == der::Class::Universal => Some(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| char::from_u32(u32::from_be_bytes(*c)).unwrap_or('\u{fffd}'))
                .collect(),
        ),
        _ => None,
    }
}

/// Bits in a big-endian unsigned integer.
pub(super) fn int_bits(b: &[u8]) -> i64 {
    let b: &[u8] = &b[b.iter().take_while(|&&x| x == 0).count()..];
    match b.first() {
        Some(&top) => (b.len() as i64 - 1) * 8 + (8 - top.leading_zeros() as i64),
        None => 0,
    }
}

/// A big-endian unsigned integer, if it fits in 63 bits.
pub(super) fn uint_value(b: &[u8]) -> Option<i64> {
    let b: &[u8] = &b[b.iter().take_while(|&&x| x == 0).count()..];
    (b.len() <= 7 || (b.len() == 8 && b[0] < 0x80)).then(|| b.iter().fold(0i64, |acc, &x| acc << 8 | i64::from(x)))
}

const MAX_DEPTH: usize = 64;

fn tag_name(tag: Tag) -> String {
    let n = tag.number().value();
    match tag.class() {
        der::Class::ContextSpecific => format!("[{n}]"),
        der::Class::Application => format!("[APPLICATION {n}]"),
        der::Class::Private => format!("[PRIVATE {n}]"),
        der::Class::Universal => match tag {
            Tag::Boolean => "BOOLEAN".into(),
            Tag::Integer => "INTEGER".into(),
            Tag::BitString => "BIT STRING".into(),
            Tag::OctetString => "OCTET STRING".into(),
            Tag::Null => "NULL".into(),
            Tag::ObjectIdentifier => "OBJECT IDENTIFIER".into(),
            Tag::Real => "REAL".into(),
            Tag::Enumerated => "ENUMERATED".into(),
            Tag::Utf8String => "UTF8String".into(),
            Tag::RelativeOid => "RELATIVE-OID".into(),
            Tag::Sequence => "SEQUENCE".into(),
            Tag::Set => "SET".into(),
            Tag::NumericString => "NumericString".into(),
            Tag::PrintableString => "PrintableString".into(),
            Tag::TeletexString => "TeletexString".into(),
            Tag::VideotexString => "VideotexString".into(),
            Tag::Ia5String => "IA5String".into(),
            Tag::UtcTime => "UTCTime".into(),
            Tag::GeneralizedTime => "GeneralizedTime".into(),
            Tag::VisibleString => "VisibleString".into(),
            Tag::BmpString => "BMPString".into(),
            _ => format!("[UNIVERSAL {n}]"),
        },
    }
}

/// Parse `bytes` (starting at `base` in the whole input) into elements.
fn elements(bytes: &[u8], base: usize, depth: usize) -> std::result::Result<Vec<Value>, String> {
    if depth > MAX_DEPTH {
        return Err(format!("nested more than {MAX_DEPTH} deep"));
    }
    let mut r = SliceReader::new(bytes).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while !r.is_finished() {
        let start = u32::from(r.position()) as usize;
        let any = AnyRef::decode(&mut r).map_err(|e| format!("at byte {}: {e}", base + start))?;
        let value = any.value();
        let header_len = u32::from(r.position()) as usize - start - value.len();
        out.push(element(any.tag(), value, base + start, base + start + header_len, depth)?);
    }
    Ok(out)
}

/// Elements in a string's contents, if it is exactly a SEQUENCE or SET.
fn encapsulated(bytes: &[u8], base: usize, depth: usize) -> Option<Vec<Value>> {
    if !matches!(bytes.first(), Some(0x30 | 0x31)) {
        return None;
    }
    elements(bytes, base, depth + 1).ok()
}

fn element(tag: Tag, v: &[u8], offset: usize, content: usize, depth: usize) -> std::result::Result<Value, String> {
    let mut m = BTreeMap::new();
    m.insert("tag".into(), Value::Text(tag_name(tag)));
    m.insert("offset".into(), Value::Int(offset as i64));
    m.insert("length".into(), Value::Int(v.len() as i64));
    let hex = |b: &[u8]| Value::Text(data_encoding::HEXLOWER.encode(b));
    if tag.is_constructed() {
        m.insert("children".into(), Value::List(elements(v, content, depth + 1)?));
        return Ok(Value::Map(m));
    }
    let value = match tag {
        Tag::Boolean => Value::Bool(v.first().is_some_and(|&b| b != 0)),
        Tag::Null => Value::Null,
        Tag::Integer | Tag::Enumerated => {
            let negative = v.first().is_some_and(|&b| b & 0x80 != 0);
            if v.len() <= 8 {
                let fill = if negative { 0xff } else { 0 };
                let mut buf = [fill; 8];
                buf[8 - v.len()..].copy_from_slice(v);
                Value::Int(i64::from_be_bytes(buf))
            } else {
                Value::Text(format!("0x{}", data_encoding::HEXLOWER.encode(v)))
            }
        }
        Tag::ObjectIdentifier => {
            let oid = ObjectIdentifier::from_bytes(v).map_err(|e| format!("at byte {offset}: {e}"))?;
            if let Some(name) = known_name(&oid) {
                m.insert("name".into(), Value::Text(name.into()));
            }
            Value::Text(oid.to_string())
        }
        Tag::BitString => {
            let unused = v.first().copied().unwrap_or(0);
            m.insert("unused_bits".into(), Value::Int(i64::from(unused)));
            if unused == 0
                && let Some(children) = encapsulated(&v[1.min(v.len())..], content + 1, depth)
            {
                m.insert("children".into(), Value::List(children));
            }
            hex(&v[1.min(v.len())..])
        }
        Tag::OctetString => {
            if let Some(children) = encapsulated(v, content, depth) {
                m.insert("children".into(), Value::List(children));
            }
            hex(v)
        }
        t => string_value(t, v).map_or_else(|| hex(v), Value::Text),
    };
    m.insert("value".into(), value);
    Ok(Value::Map(m))
}

fn asn1_parse(v: Value, _: &Args) -> Result<Value> {
    let raw = v.into_bytes();
    let trimmed = raw.trim_ascii();
    // PEM; else the bytes themselves when they parse; else base64 or hex text.
    let der = if trimmed.windows(10).any(|w| w == b"-----BEGIN") {
        read_der(trimmed, &|_| true, "DER data")?.swap_remove(0).1
    } else if elements(&raw, 0, 0).is_ok() {
        raw.clone()
    } else {
        let text: String = String::from_utf8_lossy(trimmed).chars().filter(|c| !c.is_whitespace()).collect();
        data_encoding::HEXLOWER_PERMISSIVE
            .decode(text.as_bytes())
            .or_else(|_| data_encoding::BASE64.decode(text.as_bytes()))
            .unwrap_or_else(|_| raw.clone())
    };
    let mut items = elements(&der, 0, 0).map_err(|e| Error::op(format!("invalid DER: {e}")))?;
    Ok(if items.len() == 1 { items.remove(0) } else { Value::List(items) })
}

// ---------- OIDs ----------

/// The longest OID `oid_decode` and `oid_encode` take, in bytes or characters.
const MAX_OID: usize = 4096;

fn oid_encode(v: Value, a: &Args) -> Result<Value> {
    let text = v.into_text()?;
    let text = text.trim();
    let dotted = OID_NAMES.iter().find(|(_, n)| *n == text).map_or(text, |(o, _)| *o);
    let bad = |m: &str| Error::op(format!("{text:?} is not an OID: {m}"));
    if dotted.len() > MAX_OID {
        return Err(bad("too long"));
    }
    let arcs = dotted
        .split('.')
        .map(|p| {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad("expected numbers separated by dots, or a known name"));
            }
            p.parse::<u128>().map_err(|_| bad("an arc is larger than 128 bits"))
        })
        .collect::<Result<Vec<u128>>>()?;
    if arcs.len() < 2 {
        return Err(bad("it needs at least two arcs"));
    }
    if arcs[0] > 2 || (arcs[0] < 2 && arcs[1] >= 40) {
        return Err(bad("the first arc must be 0, 1 or 2, and the second below 40 unless the first is 2"));
    }
    let first = (arcs[0] * 40).checked_add(arcs[1]).ok_or_else(|| bad("the second arc is too large"))?;
    let mut body = Vec::new();
    for arc in std::iter::once(first).chain(arcs[2..].iter().copied()) {
        let mut groups = vec![(arc & 0x7f) as u8];
        let mut rest = arc >> 7;
        while rest > 0 {
            groups.push((rest & 0x7f) as u8 | 0x80);
            rest >>= 7;
        }
        body.extend(groups.iter().rev());
    }
    if !a.bool("tlv") {
        return Ok(Value::Bytes(body));
    }
    let mut out = vec![0x06];
    let len = body.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let be: Vec<u8> = len.to_be_bytes().into_iter().skip_while(|&b| b == 0).collect();
        out.push(0x80 | be.len() as u8);
        out.extend(be);
    }
    out.extend(body);
    Ok(Value::Bytes(out))
}

fn oid_decode(v: Value, a: &Args) -> Result<Value> {
    let raw = v.into_bytes();
    let mut b = &raw[..];
    if b.len() > MAX_OID {
        return Err(Error::op("not an OID: too long"));
    }
    if a.bool("tlv") {
        let (tag, len_byte) = match b {
            [t, l, ..] => (*t, *l),
            _ => return Err(Error::op("not an OID: too short for a tag and length")),
        };
        if tag != 0x06 {
            return Err(Error::op(format!("not an OID: the tag is {tag:02x}, not 06")));
        }
        let (len, start) = if len_byte < 0x80 {
            (usize::from(len_byte), 2)
        } else {
            let n = usize::from(len_byte & 0x7f);
            let digits = b.get(2..2 + n).filter(|_| n <= 4).ok_or_else(|| Error::op("not an OID: bad length"))?;
            (digits.iter().fold(0usize, |acc, &d| acc << 8 | usize::from(d)), 2 + n)
        };
        if b.len() - start != len {
            return Err(Error::op(format!("not an OID: the length says {len} bytes, but {} follow", b.len() - start)));
        }
        b = &b[start..];
    }
    if b.is_empty() {
        return Err(Error::op("not an OID: no bytes"));
    }
    if b.last().is_some_and(|&l| l & 0x80 != 0) {
        return Err(Error::op("not an OID: the last arc is cut off"));
    }
    let mut arcs: Vec<u128> = Vec::new();
    let mut cur: u128 = 0;
    let mut fresh = true;
    for &byte in b {
        if fresh && byte == 0x80 {
            return Err(Error::op("not an OID: an arc starts with a padding byte (80)"));
        }
        if cur >> 121 != 0 {
            return Err(Error::op("not an OID: an arc is larger than 128 bits"));
        }
        cur = cur << 7 | u128::from(byte & 0x7f);
        fresh = byte & 0x80 == 0;
        if fresh {
            arcs.push(cur);
            cur = 0;
        }
    }
    let first = arcs[0];
    let (x, y) = if first < 80 { (first / 40, first % 40) } else { (2, first - 80) };
    let mut out = format!("{x}.{y}");
    for arc in &arcs[1..] {
        out.push('.');
        out.push_str(&arc.to_string());
    }
    Ok(Value::Text(out))
}

// ---------- PEM ----------

fn to_pem(v: Value, a: &Args) -> Result<Value> {
    let label = a.str("label").trim();
    if label.is_empty() || label.contains(['\n', '\r']) || label.contains("-----") {
        return Err(Error::Arg("the label must be one line, not empty, and without -----".into()));
    }
    Ok(Value::Text(pem_encode(label, &v.into_bytes())))
}

/// `der` as a PEM block with 64-character lines.
pub(super) fn pem_encode(label: &str, der: &[u8]) -> String {
    let b64 = data_encoding::BASE64.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

fn from_pem(v: Value, a: &Args) -> Result<Value> {
    let want = a.str("label").trim();
    let mut blocks = pem_blocks(&v.into_text()?)?.into_iter().filter(|(l, _)| want.is_empty() || l == want);
    if a.bool("all") {
        return Ok(Value::List(
            blocks
                .map(|(label, data)| {
                    Value::Map(BTreeMap::from([
                        ("label".to_string(), Value::Text(label)),
                        ("data".to_string(), Value::Bytes(data)),
                    ]))
                })
                .collect(),
        ));
    }
    match blocks.next() {
        Some((_, data)) => Ok(Value::Bytes(data)),
        None if want.is_empty() => Err(Error::op("no PEM block (-----BEGIN ...-----) found")),
        None => Err(Error::op(format!("no PEM block labelled {want:?} found"))),
    }
}

#[cfg(test)]
mod tests {
    use crate::ops::test_util::{op, try_op};
    use crate::value::Value;

    fn json(v: &Value) -> String {
        v.to_json().to_string()
    }

    #[test]
    fn parses_a_key_tree() {
        // An EC public key (SPKI): SEQUENCE { SEQUENCE { OID, OID }, BIT STRING }.
        let v = op("asn1_parse", include_str!("testdata/sig/ec256.pub.pem"), &[]);
        let m = v.into_map().unwrap();
        assert_eq!(m["tag"], Value::from("SEQUENCE"));
        let kids = m["children"].clone().into_list().unwrap();
        assert_eq!(
            json(&kids[0]),
            concat!(
                r#"{"children":[{"length":7,"name":"id-ecPublicKey","offset":4,"tag":"OBJECT IDENTIFIER","value":"1.2.840.10045.2.1"},"#,
                r#"{"length":8,"name":"prime256v1","offset":13,"tag":"OBJECT IDENTIFIER","value":"1.2.840.10045.3.1.7"}],"#,
                r#""length":19,"offset":2,"tag":"SEQUENCE"}"#
            )
        );
        let bits = kids[1].clone().into_map().unwrap();
        assert_eq!((bits["tag"].clone(), bits["unused_bits"].clone()), (Value::from("BIT STRING"), Value::Int(0)));
        assert_eq!(bits["length"], Value::Int(66));
    }

    fn der(tag: u8, body: &[u8]) -> Vec<u8> {
        assert!(body.len() < 128);
        [&[tag, body.len() as u8][..], body].concat()
    }

    #[test]
    fn values_and_encapsulation() {
        let mut big = vec![1u8];
        big.extend([0; 9]);
        let seq = der(
            0x30,
            &[
                der(0x01, &[0xff]),
                der(0x02, &[0xfe]),
                der(0x05, &[]),
                der(0x0c, "hé".as_bytes()),
                der(0xa0, &der(0x02, &[0x01, 0x2c])),
                der(0x04, &der(0x30, &der(0x02, &[1]))),
                der(0x02, &big),
                der(0x13, b"abc"),
            ]
            .concat(),
        );
        let v = op("asn1_parse", Value::Bytes(seq), &[]);
        let kids = v.into_map().unwrap()["children"].clone().into_list().unwrap();
        let field = |i: usize, k: &str| json(&kids[i].clone().into_map().unwrap()[k].clone());
        let values: Vec<String> = [0, 1, 2, 3, 5, 6, 7].iter().map(|&i| field(i, "value")).collect();
        assert_eq!(values, ["true", "-2", "null", "\"hé\"", "\"3003020101\"", "\"0x01000000000000000000\"", "\"abc\""]);
        assert_eq!(field(4, "tag"), "\"[0]\"");
        assert_eq!(field(4, "children"), r#"[{"length":2,"offset":17,"tag":"INTEGER","value":300}]"#);
        // The OCTET STRING holds DER, so it is parsed too.
        assert_eq!(
            field(5, "children"),
            r#"[{"children":[{"length":1,"offset":25,"tag":"INTEGER","value":1}],"length":3,"offset":23,"tag":"SEQUENCE"}]"#
        );
    }

    #[test]
    fn errors() {
        let h = |s: &str| Value::Bytes(data_encoding::HEXLOWER.decode(s.as_bytes()).unwrap());
        assert!(try_op("asn1_parse", h("3005020101"), &[]).is_err(), "truncated");
        assert!(try_op("asn1_parse", h("30800201010000"), &[]).is_err(), "indefinite length isn't DER");
        let deep: String = "3002".repeat(70);
        assert!(try_op("asn1_parse", h(&deep), &[]).is_err());
        // Two top-level elements give a list.
        assert_eq!(json(&op("asn1_parse", "05 00 01 01 ff", &[])), json(&op("asn1_parse", h("05000101ff"), &[])));
        assert_eq!(
            json(&op("asn1_parse", h("05000101ff"), &[])),
            r#"[{"length":0,"offset":0,"tag":"NULL","value":null},{"length":1,"offset":2,"tag":"BOOLEAN","value":true}]"#
        );
    }

    fn hex(s: &str) -> Value {
        Value::Bytes(data_encoding::HEXLOWER.decode(s.as_bytes()).unwrap())
    }

    // Expected bytes from `openssl asn1parse -genstr OID:... -noout -out -`.
    #[test]
    fn oids() {
        let tlv = [("tlv", Value::Bool(true))];
        for (dotted, der) in [
            ("1.2.840.113549.1.1.11", "2a864886f70d01010b"),
            ("2.5.4.3", "550403"),
            ("0.9.2342.19200300.100.1.25", "0992268993f22c640119"),
            ("2.999.3", "883703"),
            ("1.3.6.1.4.1.311.21.20", "2b0601040182371514"),
            ("2.25.329800735698586629295641978511506172918", "6983f09da7ebcfdee0c7a1a7b2c0948cc8f9d776"),
        ] {
            assert_eq!(op("oid_encode", dotted, &[]), hex(der), "{dotted}");
            assert_eq!(op("oid_decode", hex(der), &[]), Value::from(dotted), "{der}");
        }
        assert_eq!(op("oid_encode", "sha256WithRSAEncryption", &tlv), hex("06092a864886f70d01010b"));
        assert_eq!(op("oid_decode", hex("06092a864886f70d01010b"), &tlv), Value::from("1.2.840.113549.1.1.11"));
        let long = format!("1.2{}", ".1".repeat(130));
        let enc = op("oid_encode", long.as_str(), &tlv);
        assert_eq!(enc.clone().into_bytes()[..3], [0x06, 0x81, 131]);
        assert_eq!(op("oid_decode", enc, &tlv), Value::from(long.as_str()));
        for bad in ["", "1", "3.1", "1.40", "1..2", "1.2.a", "nope", "1.2.-3"] {
            assert!(try_op("oid_encode", bad, &[]).is_err(), "{bad}");
        }
        for bad in ["", "2a86", "2a8001", "80"] {
            assert!(try_op("oid_decode", hex(bad), &[]).is_err(), "{bad}");
        }
        assert!(try_op("oid_decode", hex("0403550403"), &tlv).is_err(), "wrong tag");
        assert!(try_op("oid_decode", hex("0604550403"), &tlv).is_err(), "wrong length");
        assert!(try_op("oid_decode", hex(&"ff".repeat(20)), &[]).is_err(), "arc over 128 bits");
    }

    #[test]
    fn pem() {
        let bundle = include_str!("testdata/chain.pem");
        let all = op("from_pem", bundle, &[("all", Value::Bool(true))]).into_list().unwrap();
        assert!(all.len() >= 2);
        let first = all[0].clone().into_map().unwrap();
        assert_eq!(first["label"], Value::from("CERTIFICATE"));
        let der = op("from_pem", bundle, &[]);
        assert_eq!(der, first["data"]);
        // Round trip: our PEM is what OpenSSL writes (64-character lines).
        let pem = op("to_pem", der.clone(), &[]);
        assert_eq!(op("from_pem", pem.clone(), &[]), der);
        let first_block =
            &bundle[bundle.find("-----BEGIN").unwrap()..bundle.find("-----END CERTIFICATE-----\n").unwrap() + 26];
        assert_eq!(pem, Value::from(first_block));
        let key = op("to_pem", hex("3000"), &[("label", Value::from("PUBLIC KEY"))]);
        assert_eq!(key, Value::from("-----BEGIN PUBLIC KEY-----\nMAA=\n-----END PUBLIC KEY-----\n"));
        let mixed = format!("{}junk\n{}", key.clone().into_text().unwrap(), bundle);
        assert_eq!(op("from_pem", mixed.as_str(), &[("label", Value::from("CERTIFICATE"))]), der);
        assert_eq!(op("from_pem", mixed.as_str(), &[]), hex("3000"));
        assert!(try_op("from_pem", "no pem here", &[]).is_err());
        assert!(try_op("from_pem", mixed.as_str(), &[("label", Value::from("X509 CRL"))]).is_err());
        assert!(try_op("from_pem", "-----BEGIN X-----\nMAA=\n", &[]).is_err(), "no END line");
        assert!(try_op("to_pem", "x", &[("label", Value::from("A\nB"))]).is_err());
    }
}
