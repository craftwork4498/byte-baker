//! OpenPGP ASCII armour (RFC 9580 section 6).

use data_encoding::BASE64;

use super::prelude::*;

const KINDS: &[&str] = &["message", "public_key", "private_key", "signature"];

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "pgp_armour",
        category: Category::Crypto,
        description: "Wrap binary OpenPGP data (a message, key or signature) in ASCII armour (armor), as \
                      `gpg --armor` does: a BEGIN line, optional Comment header, base64 in 64-character lines, \
                      the CRC-24 checksum line and an END line. The data is not checked.",
        args: &[
            ArgSpec::choice("type", KINDS, "message", "What the data is, for the BEGIN and END lines"),
            ArgSpec::text("comment", "", "A Comment header (none when empty)"),
            ArgSpec::bool("checksum", true, "Write the CRC-24 checksum line (optional since RFC 9580)"),
        ],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(pgp_armour),
    },
    OpDef {
        name: "pgp_dearmour",
        category: Category::Crypto,
        description: "Unwrap the first ASCII-armoured (armored) OpenPGP block in the input into its binary data, \
                      like `gpg --dearmor`. Headers are skipped, the CRC-24 checksum is checked when present, and \
                      the text part of a cleartext-signed message is skipped in favour of its signature.",
        args: &[],
        input: Kind::Text,
        output: Kind::Bytes,
        run: Runner::Sync(pgp_dearmour),
    },
];

/// The OpenPGP CRC-24 (RFC 9580 section 6.1).
fn crc24(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xB7_04CE;
    for &b in data {
        crc ^= u32::from(b) << 16;
        for _ in 0..8 {
            crc <<= 1;
            if crc & 0x100_0000 != 0 {
                crc ^= 0x186_4CFB;
            }
        }
    }
    crc & 0xFF_FFFF
}

fn label(kind: &str) -> &'static str {
    match kind {
        "public_key" => "PGP PUBLIC KEY BLOCK",
        "private_key" => "PGP PRIVATE KEY BLOCK",
        "signature" => "PGP SIGNATURE",
        _ => "PGP MESSAGE",
    }
}

fn pgp_armour(v: Value, a: &Args) -> Result<Value> {
    let data = v.into_bytes();
    let label = label(a.str("type"));
    let mut out = format!("-----BEGIN {label}-----\n");
    let comment = a.str("comment");
    if comment.contains(['\n', '\r']) {
        return Err(Error::Arg("the comment must be one line".into()));
    }
    if !comment.is_empty() {
        out.push_str(&format!("Comment: {comment}\n"));
    }
    out.push('\n');
    let b64 = BASE64.encode(&data);
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        out.push('\n');
    }
    if a.bool("checksum") {
        out.push('=');
        out.push_str(&BASE64.encode(&crc24(&data).to_be_bytes()[1..]));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    Ok(Value::Text(out))
}

fn pgp_dearmour(v: Value, _: &Args) -> Result<Value> {
    let text = v.into_text()?;
    let mut lines = text.lines().map(str::trim_end);
    let label = loop {
        let Some(line) = lines.next() else {
            return Err(Error::op("no ASCII-armoured OpenPGP block (-----BEGIN PGP ...-----) found"));
        };
        if let Some(l) = line.strip_prefix("-----BEGIN ").and_then(|l| l.strip_suffix("-----")) {
            // The text of a cleartext-signed message isn't base64; its signature follows.
            if l.starts_with("PGP") && l != "PGP SIGNED MESSAGE" {
                break l.to_string();
            }
        }
    };
    let end = format!("-----END {label}-----");
    let mut b64 = String::new();
    let mut checksum = None;
    let mut in_headers = true;
    let mut ended = false;
    for line in lines.by_ref() {
        if line == end {
            ended = true;
            break;
        }
        if in_headers {
            in_headers = false;
            // Headers are "Key: value" lines, ended by a blank line. Some
            // tools write neither, starting the base64 straight away.
            if line.is_empty() {
                continue;
            }
            if line.contains(": ") {
                in_headers = true;
                continue;
            }
        }
        if let Some(sum) = line.strip_prefix('=').filter(|s| s.len() == 4) {
            checksum = Some(sum.to_string());
            continue;
        }
        b64.push_str(line.trim());
    }
    if !ended {
        return Err(Error::op(format!("the armoured block has no {end} line")));
    }
    let data = BASE64.decode(b64.as_bytes()).map_err(|e| Error::op(format!("invalid base64 in the armour: {e}")))?;
    if let Some(sum) = checksum {
        let want = BASE64
            .decode(sum.as_bytes())
            .ok()
            .filter(|b| b.len() == 3)
            .ok_or_else(|| Error::op(format!("invalid armour checksum line ={sum}")))?;
        let got = crc24(&data);
        if got.to_be_bytes()[1..] != want[..] {
            return Err(Error::op("armour checksum mismatch: the data is corrupt"));
        }
    }
    Ok(Value::Bytes(data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::test_util::{op, try_op};

    #[test]
    fn crc24_check_value() {
        assert_eq!(crc24(b"123456789"), 0x21CF02);
        assert_eq!(crc24(b""), 0xB704CE);
    }

    // Made with `gpg --armor --export` of a throwaway Ed25519 key, then
    // checked against `gpg --dearmor`.
    const KEY: &str = include_str!("testdata/pgp/key.asc");
    const KEY_BIN: &[u8] = include_bytes!("testdata/pgp/key.gpg");

    #[test]
    fn matches_gpg() {
        assert_eq!(op("pgp_dearmour", KEY, &[]), Value::Bytes(KEY_BIN.to_vec()));
        let armoured = op("pgp_armour", KEY_BIN.to_vec(), &[("type", "public_key".into())]);
        assert_eq!(armoured, Value::from(KEY));
    }

    #[test]
    fn headers_comments_and_cleartext() {
        let data = b"\x01\x02\x03 hello".to_vec();
        let a = op("pgp_armour", data.clone(), &[("type", "signature".into()), ("comment", "made by bb".into())]);
        let Value::Text(t) = &a else { panic!() };
        assert!(t.starts_with("-----BEGIN PGP SIGNATURE-----\nComment: made by bb\n\n"), "{t}");
        assert_eq!(op("pgp_dearmour", a.clone(), &[]), Value::Bytes(data.clone()));
        let cleartext = format!("-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\nhi there\n{t}trailing\n");
        assert_eq!(op("pgp_dearmour", cleartext, &[]), Value::Bytes(data.clone()));
        // No headers and no blank line, no checksum, CRLF line ends.
        let bare = op("pgp_armour", data.clone(), &[("checksum", Value::Bool(false))]);
        let Value::Text(bare) = bare else { panic!() };
        let bare = bare.replace("\n\n", "\n").replace('\n', "\r\n");
        assert_eq!(op("pgp_dearmour", bare, &[]), Value::Bytes(data));
    }

    #[test]
    fn errors() {
        assert!(try_op("pgp_dearmour", "hello", &[]).is_err());
        assert!(try_op("pgp_dearmour", "-----BEGIN PGP MESSAGE-----\n\nAAAA\n", &[]).is_err());
        let corrupt = "-----BEGIN PGP MESSAGE-----\n\nAQID\n=AAAA\n-----END PGP MESSAGE-----\n";
        let err = try_op("pgp_dearmour", corrupt, &[]).unwrap_err().to_string();
        assert!(err.contains("checksum mismatch"), "{err}");
        assert!(try_op("pgp_armour", "x", &[("comment", "a\nb".into())]).is_err());
    }
}
