//! SSH keys: OpenSSH public keys, authorized_keys and known_hosts lines,
//! certificates, RFC 4716 public keys and OpenSSH private key headers.
//!
//! The wire format (RFC 4251) is length-prefixed strings; it is read here by
//! hand. Private keys are described, never printed.

use std::collections::BTreeMap;

use data_encoding::{BASE64, BASE64_NOPAD};

use super::prelude::*;
use super::x509::iso_utc;

pub static OPS: &[OpDef] = &[OpDef {
    name: "ssh_key_parse",
    category: Category::Crypto,
    description: "Read SSH keys into maps: OpenSSH public keys (`id_ed25519.pub`), authorized_keys lines (with \
                  their options) and known_hosts lines (with hosts, hashed or not, and @cert-authority / @revoked \
                  markers), OpenSSH certificates, RFC 4716 `---- BEGIN SSH2 PUBLIC KEY ----` blocks and OpenSSH \
                  private keys. Each key gives {type, bits, comment, fingerprint (SHA256:..., as `ssh-keygen -l` \
                  prints it), md5}, plus curve for ECDSA, and for a certificate {cert_type, serial, key_id, \
                  principals, valid_after, valid_before, critical_options, extensions, signing_key}. A private key \
                  gives its public key's details and {encrypted, cipher, kdf, rounds}; the secret is never \
                  returned. Blank lines and # comments are skipped. One key gives a map; several give a list. Also \
                  known as SSH host key or fingerprint.",
    args: &[],
    input: Kind::Text,
    output: Kind::Any,
    run: Runner::Sync(ssh_key_parse),
}];

/// A cursor over SSH wire-format data.
struct Wire<'a>(&'a [u8]);

impl<'a> Wire<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(head)
    }
    fn u32(&mut self) -> Option<u32> {
        self.bytes(4).map(|b| u32::from_be_bytes(b.try_into().expect("4 bytes")))
    }
    fn u64(&mut self) -> Option<u64> {
        self.bytes(8).map(|b| u64::from_be_bytes(b.try_into().expect("8 bytes")))
    }
    fn string(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()? as usize;
        self.bytes(n)
    }
    fn text(&mut self) -> Option<String> {
        self.string().map(|b| String::from_utf8_lossy(b).into_owned())
    }
}

/// Bits in a big-endian unsigned (mpint) value.
fn mpint_bits(b: &[u8]) -> i64 {
    let b: Vec<u8> = b.iter().copied().skip_while(|&x| x == 0).collect();
    match b.first() {
        Some(&top) => (b.len() as i64 - 1) * 8 + (8 - top.leading_zeros() as i64),
        None => 0,
    }
}

/// The public fields of a key of type `t` (without the "-cert-v01" part).
/// Returns the wire bytes they span, and the key's details.
fn read_public(t: &str, w: &mut Wire) -> Option<(Vec<u8>, BTreeMap<String, Value>)> {
    let start = w.0;
    let mut m = BTreeMap::new();
    match t {
        "ssh-rsa" => {
            let _e = w.string()?;
            m.insert("bits".into(), Value::Int(mpint_bits(w.string()?)));
        }
        "ssh-dss" => {
            m.insert("bits".into(), Value::Int(mpint_bits(w.string()?)));
            w.string()?;
            w.string()?;
            w.string()?;
        }
        "ssh-ed25519" | "sk-ssh-ed25519@openssh.com" => {
            if w.string()?.len() != 32 {
                return None;
            }
            m.insert("bits".into(), Value::Int(256));
        }
        _ if t.starts_with("ecdsa-sha2-") || t.starts_with("sk-ecdsa-sha2-") => {
            let curve = w.text()?;
            w.string()?;
            let bits = match curve.as_str() {
                "nistp256" => 256,
                "nistp384" => 384,
                "nistp521" => 521,
                _ => return None,
            };
            m.insert("bits".into(), Value::Int(bits));
            m.insert("curve".into(), Value::Text(curve));
        }
        _ => return None,
    }
    if t.starts_with("sk-") {
        m.insert("application".into(), Value::Text(w.text()?));
    }
    let used = start.len() - w.0.len();
    Some((start[..used].to_vec(), m))
}

fn fingerprints(m: &mut BTreeMap<String, Value>, plain_blob: &[u8]) {
    use md5::{Digest, Md5};
    use sha2::Sha256;
    m.insert("fingerprint".into(), Value::Text(format!("SHA256:{}", BASE64_NOPAD.encode(&Sha256::digest(plain_blob)))));
    let md5 = Md5::digest(plain_blob).iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":");
    m.insert("md5".into(), Value::Text(format!("MD5:{md5}")));
}

/// SSH strings packed in a string (certificate principals).
fn string_list(b: &[u8]) -> Option<Vec<Value>> {
    let mut w = Wire(b);
    let mut out = vec![];
    while !w.0.is_empty() {
        out.push(Value::Text(w.text()?));
    }
    Some(out)
}

/// Certificate options: (name, data) pairs; the data is a string inside a
/// string when present.
fn cert_options(b: &[u8]) -> Option<Value> {
    let mut w = Wire(b);
    let mut out = BTreeMap::new();
    while !w.0.is_empty() {
        let name = w.text()?;
        let data = w.string()?;
        let value = if data.is_empty() { Value::Bool(true) } else { Value::Text(Wire(data).text()?) };
        out.insert(name, value);
    }
    Some(Value::Map(out))
}

fn cert_time(t: u64) -> Value {
    match i64::try_from(t) {
        Ok(t) if t < 253_402_300_800 => Value::Text(iso_utc(t)),
        _ => Value::Text("forever".into()),
    }
}

/// A public key or certificate blob.
fn parse_blob(blob: &[u8]) -> Option<BTreeMap<String, Value>> {
    let mut w = Wire(blob);
    let t = w.text()?;
    if let Some(base) = t.strip_suffix("-cert-v01@openssh.com") {
        w.string()?; // nonce
        let (fields, mut m) = read_public(base, &mut w)?;
        let mut plain = Vec::new();
        plain.extend((base.len() as u32).to_be_bytes());
        plain.extend(base.as_bytes());
        plain.extend(fields);
        fingerprints(&mut m, &plain);
        let mut c = BTreeMap::new();
        c.insert("serial".into(), Value::Text(w.u64()?.to_string()));
        let kind = match w.u32()? {
            1 => "user",
            2 => "host",
            _ => "unknown",
        };
        c.insert("cert_type".into(), Value::Text(kind.into()));
        c.insert("key_id".into(), Value::Text(w.text()?));
        c.insert("principals".into(), Value::List(string_list(w.string()?)?));
        c.insert("valid_after".into(), cert_time(w.u64()?));
        c.insert("valid_before".into(), cert_time(w.u64()?));
        c.insert("critical_options".into(), cert_options(w.string()?)?);
        c.insert("extensions".into(), cert_options(w.string()?)?);
        w.string()?; // reserved
        let ca = parse_blob(w.string()?)?;
        let mut signing = BTreeMap::new();
        for k in ["type", "fingerprint"] {
            signing.insert(k.to_string(), ca.get(k).cloned().unwrap_or(Value::Null));
        }
        c.insert("signing_key".into(), Value::Map(signing));
        m.insert("certificate".into(), Value::Map(c));
        m.insert("type".into(), Value::Text(t));
        return Some(m);
    }
    let (_, mut m) = read_public(&t, &mut w)?;
    if !w.0.is_empty() {
        return None;
    }
    fingerprints(&mut m, blob);
    m.insert("type".into(), Value::Text(t));
    Some(m)
}

/// Split a line into fields at spaces, keeping "quoted strings" (which may
/// hold spaces or commas) inside their field.
fn fields(line: &str) -> Vec<&str> {
    let mut out = vec![];
    let (mut start, mut quoted) = (None, false);
    for (i, c) in line.char_indices() {
        match c {
            '"' => {
                quoted = !quoted;
                start.get_or_insert(i);
            }
            ' ' | '\t' if !quoted => {
                if let Some(s) = start.take() {
                    out.push(&line[s..i]);
                }
            }
            _ => {
                start.get_or_insert(i);
            }
        }
    }
    if let Some(s) = start {
        out.push(&line[s..]);
    }
    out
}

/// Split authorized_keys options at commas outside quotes.
fn split_options(s: &str) -> Vec<Value> {
    let mut out = vec![];
    let (mut cur, mut quoted) = (String::new(), false);
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            ',' if !quoted => out.push(Value::Text(std::mem::take(&mut cur))),
            _ => cur.push(c),
        }
    }
    out.push(Value::Text(cur));
    out
}

const OPTION_WORDS: &[&str] = &[
    "agent-forwarding",
    "cert-authority",
    "no-agent-forwarding",
    "no-port-forwarding",
    "no-pty",
    "no-user-rc",
    "no-x11-forwarding",
    "port-forwarding",
    "pty",
    "no-touch-required",
    "verify-required",
    "restrict",
    "user-rc",
    "x11-forwarding",
];

/// Whether the field before a key is authorized_keys options (else hosts).
fn is_options(s: &str) -> bool {
    // Hashed hosts (`|1|salt|hash`) end in base64 padding, not an option's `=`.
    if s.starts_with("|1|") {
        return false;
    }
    split_options(s).iter().any(|o| {
        let Value::Text(o) = o else { return false };
        o.contains('=') || OPTION_WORDS.contains(&o.to_ascii_lowercase().as_str())
    })
}

/// One key line: `[@marker] [options|hosts] type base64 [comment]`.
fn parse_line(line: &str) -> Result<Value> {
    let f = fields(line);
    let bad = || Error::op(format!("not an SSH public key line: {}", line.chars().take(60).collect::<String>()));
    // The key is the first field followed by base64 whose blob starts with it.
    let at = (0..f.len().saturating_sub(1))
        .find(|&i| BASE64.decode(f[i + 1].as_bytes()).ok().is_some_and(|b| Wire(&b).string() == Some(f[i].as_bytes())))
        .ok_or_else(bad)?;
    let blob = BASE64.decode(f[at + 1].as_bytes()).map_err(|_| bad())?;
    let mut m =
        parse_blob(&blob).ok_or_else(|| Error::op(format!("unsupported or corrupt SSH key of type {}", f[at])))?;
    let comment = f[at + 2..].join(" ");
    m.insert("comment".into(), if comment.is_empty() { Value::Null } else { Value::Text(comment) });
    let mut before = &f[..at];
    if let Some(marker) = before.first().and_then(|s| s.strip_prefix('@')) {
        m.insert("marker".into(), Value::Text(marker.into()));
        before = &before[1..];
    }
    match before {
        [] => {}
        [one] if m.contains_key("marker") || !is_options(one) => {
            let hosts = one.split(',').map(|h| Value::Text(h.into())).collect();
            m.insert("hosts".into(), Value::List(hosts));
            m.insert("hashed".into(), Value::Bool(one.starts_with("|1|")));
        }
        [one] => {
            m.insert("options".into(), Value::List(split_options(one)));
        }
        _ => return Err(bad()),
    }
    Ok(Value::Map(m))
}

/// An RFC 4716 block's lines (between the BEGIN and END lines).
fn parse_rfc4716(lines: &[&str]) -> Result<Value> {
    let mut b64 = String::new();
    let mut comment = None;
    let mut it = lines.iter().map(|l| l.trim());
    while let Some(l) = it.next() {
        // Headers are `Name: value`, continued with a trailing backslash.
        if let Some((name, value)) = l.split_once(':').filter(|_| !l.contains(' ') || l.find(':') < l.find(' ')) {
            let mut value = value.trim().to_string();
            while value.ends_with('\\') {
                value.pop();
                value.push_str(it.next().unwrap_or_default());
            }
            if name.eq_ignore_ascii_case("comment") {
                comment = Some(value.trim_matches('"').to_string());
            }
        } else {
            b64.push_str(l);
        }
    }
    let blob = BASE64.decode(b64.as_bytes()).map_err(|_| Error::op("bad base64 in an SSH2 public key block"))?;
    let mut m = parse_blob(&blob).ok_or_else(|| Error::op("unsupported or corrupt SSH2 public key"))?;
    m.insert("comment".into(), comment.map(Value::Text).unwrap_or(Value::Null));
    m.insert("format".into(), Value::Text("rfc4716".into()));
    Ok(Value::Map(m))
}

/// An OpenSSH private key ("openssh-key-v1"): the header and public key.
fn parse_private(b64: &str) -> Result<Value> {
    let bad = || Error::op("corrupt OpenSSH private key");
    let data = BASE64.decode(b64.as_bytes()).map_err(|_| bad())?;
    let rest = data.strip_prefix(b"openssh-key-v1\0").ok_or_else(bad)?;
    let mut w = Wire(rest);
    let cipher = w.text().ok_or_else(bad)?;
    let kdf = w.text().ok_or_else(bad)?;
    let kdf_options = w.string().ok_or_else(bad)?;
    let count = w.u32().ok_or_else(bad)?;
    if count != 1 {
        return Err(Error::op(format!("OpenSSH private key files hold one key; this says {count}")));
    }
    let public = w.string().ok_or_else(bad)?;
    let mut m = parse_blob(public).ok_or_else(|| Error::op("unsupported key type in an OpenSSH private key"))?;
    m.insert("format".into(), Value::Text("openssh-key-v1".into()));
    m.insert("encrypted".into(), Value::Bool(cipher != "none"));
    m.insert("cipher".into(), Value::Text(cipher));
    if kdf == "bcrypt" {
        let mut o = Wire(kdf_options);
        o.string().ok_or_else(bad)?;
        m.insert("rounds".into(), Value::Int(i64::from(o.u32().ok_or_else(bad)?)));
    }
    m.insert("kdf".into(), Value::Text(kdf));
    Ok(Value::Map(m))
}

fn ssh_key_parse(v: Value, _: &Args) -> Result<Value> {
    let text = v.into_text()?;
    let lines: Vec<&str> = text.lines().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        i += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("---- BEGIN SSH2 PUBLIC KEY ----") {
            let end = lines[i..]
                .iter()
                .position(|l| l.trim().starts_with("---- END SSH2 PUBLIC KEY ----"))
                .ok_or_else(|| Error::op("no ---- END SSH2 PUBLIC KEY ---- line"))?;
            out.push(parse_rfc4716(&lines[i..i + end])?);
            i += end + 1;
        } else if line.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----") {
            let end = lines[i..]
                .iter()
                .position(|l| l.trim().starts_with("-----END OPENSSH PRIVATE KEY-----"))
                .ok_or_else(|| Error::op("no -----END OPENSSH PRIVATE KEY----- line"))?;
            out.push(parse_private(&lines[i..i + end].iter().map(|l| l.trim()).collect::<String>())?);
            i += end + 1;
        } else if line.starts_with("-----BEGIN") {
            return Err(Error::op("this is a PEM key, not an OpenSSH one: use key_parse"));
        } else {
            out.push(parse_line(line)?);
        }
    }
    match out.len() {
        0 => Err(Error::op("no SSH key found")),
        1 => Ok(out.remove(0)),
        _ => Ok(Value::List(out)),
    }
}

#[cfg(test)]
mod tests {
    use crate::ops::test_util::{op, try_op};
    use crate::value::Value;

    macro_rules! td {
        ($f:literal) => {
            include_str!(concat!("testdata/ssh/", $f))
        };
    }

    fn get(v: &Value, k: &str) -> Value {
        v.clone().into_map().unwrap()[k].clone()
    }

    #[test]
    fn fingerprints_match_ssh_keygen() {
        // testdata/ssh/expected.txt: ssh-keygen -l -E sha256 / -E md5.
        for (file, bits, sha, md5, comment) in [
            (
                td!("id_ed25519.pub"),
                256,
                "uBHDtp1CFBEfQER1kGa0bfwzZiuQDwRULLAlZESJ6tY",
                "c6:a2:2a:c7:39:3f:a6:64:f8:67:9a:c0:90:44:9a:5e",
                "alice@example.com",
            ),
            (
                td!("id_rsa.pub"),
                2048,
                "VwnYYlOzquhXAIKNQkAbY9lWGV+5eCEo9chZZWF4ggo",
                "b6:81:8d:80:70:d4:53:97:03:4a:ab:22:15:3b:78:72",
                "rsa key",
            ),
            (
                td!("id_ecdsa256.pub"),
                256,
                "1map2BmIFUjl4U7C77ScF9vy8LM/40Xw7vuo+Zxb7PM",
                "24:5b:e0:84:49:d6:3d:4a:08:6c:4d:e1:79:4e:92:a6",
                "ecdsa 256",
            ),
            (
                td!("id_ecdsa384.pub"),
                384,
                "mruop9oZmBWP+tSBxR9Soe7zsfZLgPMu4DnvC2cPWsg",
                "bd:01:82:fe:60:0a:0e:84:9f:41:9e:5d:84:f8:49:52",
                "ecdsa 384",
            ),
            (
                td!("id_ecdsa521.pub"),
                521,
                "DRYGVjrJyLGeQC7PH0c7zrK8sY99Jc9jwlwDK4UWRTc",
                "77:a0:12:1d:aa:8c:19:7a:ba:96:97:20:17:42:6d:49",
                "ecdsa 521",
            ),
            (
                td!("id_ed25519-cert.pub"),
                256,
                "uBHDtp1CFBEfQER1kGa0bfwzZiuQDwRULLAlZESJ6tY",
                "c6:a2:2a:c7:39:3f:a6:64:f8:67:9a:c0:90:44:9a:5e",
                "alice@example.com",
            ),
        ] {
            let v = op("ssh_key_parse", file, &[]);
            assert_eq!(get(&v, "bits"), Value::Int(bits), "{file}");
            assert_eq!(get(&v, "fingerprint"), Value::from(format!("SHA256:{sha}")), "{file}");
            assert_eq!(get(&v, "md5"), Value::from(format!("MD5:{md5}")), "{file}");
            assert_eq!(get(&v, "comment"), Value::from(comment), "{file}");
        }
        assert_eq!(get(&op("ssh_key_parse", td!("id_ecdsa384.pub"), &[]), "curve"), Value::from("nistp384"));
        // The RFC 4716 export of the RSA key is the same key.
        let r = op("ssh_key_parse", td!("id_rsa.rfc4716"), &[]);
        assert_eq!(get(&r, "fingerprint"), Value::from("SHA256:VwnYYlOzquhXAIKNQkAbY9lWGV+5eCEo9chZZWF4ggo"));
        assert_eq!(get(&r, "format"), Value::from("rfc4716"));
    }

    #[test]
    fn certificates_match_ssh_keygen_l() {
        // ssh-keygen -L (in expected.txt).
        let c = get(&op("ssh_key_parse", td!("id_ed25519-cert.pub"), &[]), "certificate");
        assert_eq!(
            c.to_json().to_string(),
            concat!(
                r#"{"cert_type":"user","critical_options":{},"extensions":{"permit-X11-forwarding":true,"#,
                r#""permit-agent-forwarding":true,"permit-port-forwarding":true,"permit-pty":true,"permit-user-rc":true},"#,
                r#""key_id":"alice-laptop","principals":["alice","admin"],"serial":"77","#,
                r#""signing_key":{"fingerprint":"SHA256:spyb9rGAuKW9hfJwNSC1efbssdEq0Tb/XUPVxnienA4","type":"ssh-ed25519"},"#,
                r#""valid_after":"2026-01-01T00:00:00Z","valid_before":"2027-01-01T00:00:00Z"}"#
            )
        );
    }

    #[test]
    fn authorized_keys_and_known_hosts() {
        let a = op("ssh_key_parse", td!("authorized_keys"), &[]).into_list().unwrap();
        assert_eq!(a.len(), 3);
        assert_eq!(
            get(&a[0], "options").to_json().to_string(),
            r#"["from=\"10.0.0.0/8,192.168.1.*\"","no-pty","command=\"echo 'hi, there'\""]"#
        );
        assert_eq!(get(&a[0], "comment"), Value::from("alice@example.com"));
        assert_eq!(get(&a[1], "options").to_json().to_string(), r#"["restrict"]"#);
        assert_eq!(get(&a[1], "comment"), Value::Null);
        assert_eq!(get(&a[2], "comment"), Value::from("user ca"));

        let k = op("ssh_key_parse", td!("known_hosts"), &[]).into_list().unwrap();
        assert_eq!(k.len(), 5);
        assert_eq!(get(&k[0], "hashed"), Value::Bool(true));
        assert_eq!(get(&k[0], "type"), Value::from("ecdsa-sha2-nistp256"));
        assert_eq!(get(&k[3], "marker"), Value::from("cert-authority"));
        assert_eq!(get(&k[3], "hosts").to_json().to_string(), r#"["*.example.com"]"#);
        assert_eq!(get(&k[4], "marker"), Value::from("revoked"));
        assert_eq!(get(&k[4], "hashed"), Value::Bool(false));
    }

    #[test]
    fn private_keys_are_described_not_printed() {
        let p = op("ssh_key_parse", td!("id_ecdsa521"), &[]);
        assert_eq!(get(&p, "encrypted"), Value::Bool(false));
        assert_eq!(get(&p, "fingerprint"), Value::from("SHA256:DRYGVjrJyLGeQC7PH0c7zrK8sY99Jc9jwlwDK4UWRTc"));
        let l = op("ssh_key_parse", td!("id_locked"), &[]);
        assert_eq!(
            (get(&l, "encrypted"), get(&l, "cipher"), get(&l, "kdf"), get(&l, "rounds")),
            (Value::Bool(true), Value::from("aes256-ctr"), Value::from("bcrypt"), Value::Int(24))
        );
        // Nothing in the output is longer than a fingerprint: no key material.
        let json = p.to_json().to_string();
        assert!(json.len() < 300, "{json}");
        for junk in ["", "# only a comment", "ssh-ed25519 AAAA", "ssh-rsa notbase64!"] {
            assert!(try_op("ssh_key_parse", junk, &[]).is_err(), "{junk}");
        }
        assert!(
            try_op("ssh_key_parse", include_str!("testdata/sig/rsa.pem"), &[])
                .unwrap_err()
                .to_string()
                .contains("key_parse")
        );
    }
}
