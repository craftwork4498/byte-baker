//! Password hashes: making, checking and describing the strings that
//! password databases store. Argon2 (PHC strings), bcrypt, scrypt, PBKDF2
//! (passlib, PHC, Django and Werkzeug styles) and the crypt(3) family
//! (sha512-crypt, sha256-crypt, md5-crypt and Apache's apr1).
//!
//! bcrypt and the crypt family are written here from their specifications;
//! Argon2 uses the `argon2` crate and bcrypt's key setup `blowfish`'s.

use std::collections::BTreeMap;

use data_encoding::{BASE64, BASE64_NOPAD, Encoding, HEXLOWER, Specification};
use subtle::ConstantTimeEq;

use super::prelude::*;

const ALGORITHMS: &[&str] = &[
    "argon2id",
    "argon2i",
    "argon2d",
    "bcrypt",
    "scrypt",
    "pbkdf2-sha256",
    "pbkdf2-sha512",
    "sha512-crypt",
    "sha256-crypt",
    "md5-crypt",
    "apr1",
];

const fn int_or_default(name: &'static str, help: &'static str) -> ArgSpec {
    ArgSpec { name, kind: crate::registry::ArgKind::Int, default: Dflt::Null, help }
}

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "password_hash",
        category: Category::Crypto,
        description: "Hash a password for storage, giving the whole string a password database keeps, with a \
                      random salt. `argon2id` (the default; OWASP's first choice) gives a PHC string such as \
                      `$argon2id$v=19$m=19456,t=2,p=1$...`; `bcrypt` gives `$2b$12$...`; `scrypt` a PHC string \
                      `$scrypt$ln=17,r=8,p=1$...`; `pbkdf2-sha256`/`-sha512` passlib's `$pbkdf2-sha256$...`; \
                      and `sha512-crypt` (`$6$`, Linux /etc/shadow), `sha256-crypt` (`$5$`), `md5-crypt` (`$1$`) \
                      and `apr1` (Apache htpasswd) the crypt(3) forms. Parameters left empty take each \
                      algorithm's default: Argon2 memory=19456 KiB, iterations=2, parallelism=1; bcrypt \
                      cost=12; scrypt cost=17 (log2 of N), parallelism=1; PBKDF2 iterations=600000 (SHA-256) or \
                      210000 (SHA-512); sha-crypt iterations=5000 (its rounds). md5-crypt and apr1 are weak \
                      and only for old systems. A salt given as text is used as it is, for reproducible \
                      results (bcrypt needs exactly 16 bytes, the crypt forms at most 16 or 8 characters of \
                      ./0-9A-Za-z). bcrypt uses only the first 72 bytes of the password. `password_verify` \
                      checks a password against the result.",
        args: &[
            ArgSpec::choice("algorithm", ALGORITHMS, "argon2id", "Which hash to make"),
            int_or_default("cost", "bcrypt cost (4-20), or scrypt's log2 of N"),
            int_or_default("iterations", "Argon2 passes (t), PBKDF2 iterations, or sha-crypt rounds"),
            int_or_default("memory", "Argon2 memory in KiB (m)"),
            int_or_default("parallelism", "Argon2 lanes (p) or scrypt p"),
            ArgSpec::text("salt", "", "A fixed salt (random when empty)"),
        ],
        input: Kind::Bytes,
        output: Kind::Text,
        run: Runner::Sync(password_hash),
    },
    OpDef {
        name: "password_verify",
        category: Category::Crypto,
        description: "Check a password (the input) against a stored password hash, giving true or false. Reads \
                      Argon2 PHC strings (`$argon2id$`, `$argon2i$`, `$argon2d$`, and Django's `argon2$...`), \
                      bcrypt (`$2a$`, `$2b$`, `$2y$`), scrypt PHC strings (`$scrypt$`, RustCrypto's and \
                      passlib's), PBKDF2 (passlib's `$pbkdf2-sha256$`, `$pbkdf2-sha512$` and `$pbkdf2$`, \
                      RustCrypto's PHC form, Django's `pbkdf2_sha256$`, Werkzeug's `pbkdf2:sha256:N$` and \
                      `scrypt:N:r:p$`), and crypt(3) strings (`$6$`, `$5$`, `$1$`, `$apr1$`). The comparison \
                      takes the same time whether it matches or not. Costs beyond sane limits (Argon2 over 1 \
                      GiB, bcrypt cost over 20...) are refused, so a hostile hash can't hang the run. \
                      `password_hash_parse` describes a hash without a password.",
        args: &[ArgSpec::text_req("hash", "The stored hash string")],
        input: Kind::Bytes,
        output: Kind::Bool,
        run: Runner::Sync(password_verify),
    },
    OpDef {
        name: "password_hash_parse",
        category: Category::Crypto,
        description: "Describe a password hash string (the formats `password_verify` reads): {algorithm, \
                      params, salt, hash_length}, plus `version` for Argon2 and bcrypt. `params` holds the cost \
                      settings by their usual names (m, t, p for Argon2; cost for bcrypt; n, r, p for scrypt; \
                      iterations for PBKDF2; rounds for the crypt forms) and `salt` is the salt as written. \
                      Useful for auditing a password database: weak algorithms, low costs, reused salts. The \
                      hash itself isn't repeated.",
        args: &[],
        input: Kind::Text,
        output: Kind::Map,
        run: Runner::Sync(password_hash_parse),
    },
];

// ---------- encodings ----------

/// crypt(3)'s alphabet, used least significant bits first.
const ITOA64: &[u8] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn bcrypt_b64() -> Encoding {
    let mut spec = Specification::new();
    spec.symbols.push_str("./ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789");
    spec.check_trailing_bits = false;
    spec.encoding().expect("valid bcrypt alphabet")
}

/// PHC's base64 (no padding), also reading passlib's variant, which writes
/// `.` for `+`.
fn phc_b64_decode(s: &str) -> Option<Vec<u8>> {
    let t = s.replace('.', "+");
    BASE64_NOPAD.decode(t.trim_end_matches('=').as_bytes()).ok()
}

fn ab64(b: &[u8]) -> String {
    BASE64_NOPAD.encode(b).replace('+', ".")
}

/// crypt(3) base64: `n` characters for the 24 bits `b2 b1 b0`.
fn crypt64(out: &mut String, b2: u8, b1: u8, b0: u8, n: usize) {
    let mut w = u32::from(b2) << 16 | u32::from(b1) << 8 | u32::from(b0);
    for _ in 0..n {
        out.push(ITOA64[(w & 0x3f) as usize] as char);
        w >>= 6;
    }
}

fn random_salt(n: usize) -> Result<Vec<u8>> {
    let mut b = vec![0; n];
    getrandom::fill(&mut b).map_err(|e| Error::op(format!("no randomness for the salt: {e}")))?;
    Ok(b)
}

fn random_crypt_salt(n: usize) -> Result<String> {
    Ok(random_salt(n)?.iter().map(|b| ITOA64[usize::from(b & 0x3f)] as char).collect())
}

// ---------- the crypt(3) family ----------

/// SHA-crypt (Ulrich Drepper's specification): `$5$` and `$6$`.
fn sha_crypt<D: sha2::Digest>(pw: &[u8], salt: &[u8], rounds: u32) -> Vec<u8> {
    let h = |parts: &[&[u8]]| {
        let mut d = D::new();
        parts.iter().for_each(|p| d.update(p));
        d.finalize().to_vec()
    };
    let repeat = |block: &[u8], len: usize| block.iter().copied().cycle().take(len).collect::<Vec<u8>>();
    let b = h(&[pw, salt, pw]);
    let mut a = D::new();
    a.update(pw);
    a.update(salt);
    a.update(repeat(&b, pw.len()));
    let mut n = pw.len();
    while n > 0 {
        if n & 1 == 1 {
            a.update(&b);
        } else {
            a.update(pw);
        }
        n >>= 1;
    }
    let a = a.finalize().to_vec();
    let p = repeat(&h(&[&pw.repeat(pw.len())]), pw.len());
    let s = repeat(&h(&[&salt.repeat(16 + usize::from(a[0]))]), salt.len());
    let mut c = a;
    for i in 0..rounds {
        let mut d = D::new();
        d.update(if i & 1 == 1 { &p[..] } else { &c[..] });
        if i % 3 != 0 {
            d.update(&s);
        }
        if i % 7 != 0 {
            d.update(&p);
        }
        d.update(if i & 1 == 1 { &c[..] } else { &p[..] });
        c = d.finalize().to_vec();
    }
    c
}

const SHA512_ORDER: [(usize, usize, usize); 21] = [
    (0, 21, 42),
    (22, 43, 1),
    (44, 2, 23),
    (3, 24, 45),
    (25, 46, 4),
    (47, 5, 26),
    (6, 27, 48),
    (28, 49, 7),
    (50, 8, 29),
    (9, 30, 51),
    (31, 52, 10),
    (53, 11, 32),
    (12, 33, 54),
    (34, 55, 13),
    (56, 14, 35),
    (15, 36, 57),
    (37, 58, 16),
    (59, 17, 38),
    (18, 39, 60),
    (40, 61, 19),
    (62, 20, 41),
];

const SHA256_ORDER: [(usize, usize, usize); 10] = [
    (0, 10, 20),
    (21, 1, 11),
    (12, 22, 2),
    (3, 13, 23),
    (24, 4, 14),
    (15, 25, 5),
    (6, 16, 26),
    (27, 7, 17),
    (18, 28, 8),
    (9, 19, 29),
];

/// A `$5$`/`$6$` string. `rounds` is written only when it isn't the default.
fn sha_crypt_string(sha512: bool, pw: &[u8], salt: &str, rounds: Option<u32>) -> String {
    let salt: String = salt.chars().take(16).collect();
    let r = rounds.unwrap_or(5000).clamp(1000, 999_999_999);
    let d = if sha512 {
        sha_crypt::<sha2::Sha512>(pw, salt.as_bytes(), r)
    } else {
        sha_crypt::<sha2::Sha256>(pw, salt.as_bytes(), r)
    };
    let mut out = String::from(if sha512 { "$6$" } else { "$5$" });
    if rounds.is_some() {
        out.push_str(&format!("rounds={r}$"));
    }
    out.push_str(&salt);
    out.push('$');
    if sha512 {
        for (x, y, z) in SHA512_ORDER {
            crypt64(&mut out, d[x], d[y], d[z], 4);
        }
        crypt64(&mut out, 0, 0, d[63], 2);
    } else {
        for (x, y, z) in SHA256_ORDER {
            crypt64(&mut out, d[x], d[y], d[z], 4);
        }
        crypt64(&mut out, 0, d[31], d[30], 3);
    }
    out
}

/// md5-crypt (Poul-Henning Kamp's `$1$`), or Apache's `$apr1$`, which differs
/// only in the magic string.
fn md5_crypt_string(magic: &str, pw: &[u8], salt: &str) -> String {
    use md5::Digest;
    let salt: String = salt.chars().take(8).collect();
    let s = salt.as_bytes();
    let alt = md5::Md5::digest([pw, s, pw].concat());
    let mut ctx = md5::Md5::new();
    ctx.update(pw);
    ctx.update(magic.as_bytes());
    ctx.update(s);
    let mut left = pw.len();
    while left > 0 {
        ctx.update(&alt[..left.min(16)]);
        left = left.saturating_sub(16);
    }
    let mut i = pw.len();
    while i > 0 {
        ctx.update(if i & 1 == 1 { &[0u8][..] } else { &pw[..pw.len().min(1)] });
        i >>= 1;
    }
    let mut f = ctx.finalize().to_vec();
    for i in 0..1000 {
        let mut c = md5::Md5::new();
        c.update(if i & 1 == 1 { pw } else { &f[..] });
        if i % 3 != 0 {
            c.update(s);
        }
        if i % 7 != 0 {
            c.update(pw);
        }
        c.update(if i & 1 == 1 { &f[..] } else { pw });
        f = c.finalize().to_vec();
    }
    let mut out = format!("{magic}{salt}$");
    for (x, y, z) in [(0, 6, 12), (1, 7, 13), (2, 8, 14), (3, 9, 15), (4, 10, 5)] {
        crypt64(&mut out, f[x], f[y], f[z], 4);
    }
    crypt64(&mut out, 0, 0, f[11], 2);
    out
}

// ---------- bcrypt ----------

const MAX_BCRYPT_COST: u32 = 20;

/// The 23 bytes of a bcrypt hash (Provos and Mazières, as OpenBSD does it).
fn bcrypt_raw(cost: u32, salt: &[u8; 16], password: &[u8]) -> [u8; 23] {
    // The password with its NUL terminator, cut to 72 bytes.
    let mut key: Vec<u8> = password.to_vec();
    key.push(0);
    key.truncate(72);
    let mut state = blowfish::Blowfish::bc_init_state();
    state.salted_expand_key(salt, &key);
    for _ in 0..1u64 << cost {
        state.bc_expand_key(&key);
        state.bc_expand_key(salt);
    }
    let mut ctext = [0x4f72_7068u32, 0x6561_6e42, 0x6568_6f6c, 0x6465_7253, 0x6372_7944, 0x6f75_6274];
    for i in (0..6).step_by(2) {
        for _ in 0..64 {
            let [l, r] = state.bc_encrypt([ctext[i], ctext[i + 1]]);
            ctext[i] = l;
            ctext[i + 1] = r;
        }
    }
    let mut out = [0u8; 23];
    let bytes: Vec<u8> = ctext.iter().flat_map(|w| w.to_be_bytes()).collect();
    out.copy_from_slice(&bytes[..23]);
    out
}

fn bcrypt_string(version: &str, cost: u32, salt: &[u8; 16], pw: &[u8]) -> String {
    let b64 = bcrypt_b64();
    format!("${version}${cost:02}${}{}", b64.encode(salt), b64.encode(&bcrypt_raw(cost, salt, pw)))
}

// ---------- parsing ----------

/// A password hash string, parsed.
struct Parsed {
    algorithm: String,
    version: Option<Value>,
    params: BTreeMap<String, Value>,
    salt: String,
    hash_len: usize,
    kind: Kind2,
}

/// What `password_verify` needs to recompute a hash.
enum Kind2 {
    Argon2 { alg: argon2::Algorithm, version: argon2::Version, m: u32, t: u32, p: u32, salt: Vec<u8>, hash: Vec<u8> },
    Bcrypt { version: String, cost: u32, salt: [u8; 16], full: String },
    Scrypt { n: i64, r: i64, p: i64, salt: Vec<u8>, hash: Vec<u8> },
    Pbkdf2 { hash_name: String, iterations: u32, salt: Vec<u8>, hash: Vec<u8> },
    Crypt { full: String, rounds: Option<u32> },
}

fn bad(s: &str, why: &str) -> Error {
    let shown: String = s.chars().take(20).collect();
    Error::op(format!("not a password hash this op reads ({why}): {shown}..."))
}

/// `a=1,b=2` into a map.
fn phc_params(s: &str) -> BTreeMap<&str, &str> {
    s.split(',').filter_map(|kv| kv.split_once('=')).collect()
}

fn num<T: std::str::FromStr>(m: &BTreeMap<&str, &str>, k: &str, s: &str) -> Result<T> {
    m.get(k).and_then(|v| v.parse().ok()).ok_or_else(|| bad(s, &format!("missing or bad {k}")))
}

fn parse(s: &str) -> Result<Parsed> {
    let s = s.trim();
    // Django prefixes its own algorithm name: "argon2$argon2id$...".
    if let Some(rest) = s.strip_prefix("argon2$") {
        return parse(&format!("${rest}"));
    }
    if let Some(rest) = s.strip_prefix("pbkdf2_") {
        // Django: pbkdf2_sha256$870000$salt$base64hash
        let parts: Vec<&str> = rest.split('$').collect();
        let [hash_name, it, salt, hash] = parts[..] else { return Err(bad(s, "Django PBKDF2 needs four fields")) };
        let hash = BASE64.decode(hash.as_bytes()).map_err(|_| bad(s, "hash isn't base64"))?;
        return pbkdf2_parsed(s, hash_name, it, salt.as_bytes().to_vec(), salt, hash);
    }
    if let Some(rest) = s.strip_prefix("pbkdf2:") {
        // Werkzeug: pbkdf2:sha256:600000$salt$hexhash
        let (method, rest) = rest.split_once('$').ok_or_else(|| bad(s, "no $"))?;
        let (salt, hash) = rest.split_once('$').ok_or_else(|| bad(s, "no hash"))?;
        let (hash_name, it) = method.split_once(':').ok_or_else(|| bad(s, "Werkzeug PBKDF2 needs its iterations"))?;
        let hash = HEXLOWER.decode(hash.as_bytes()).map_err(|_| bad(s, "hash isn't hex"))?;
        return pbkdf2_parsed(s, hash_name, it, salt.as_bytes().to_vec(), salt, hash);
    }
    if let Some(rest) = s.strip_prefix("scrypt:") {
        // Werkzeug: scrypt:32768:8:1$salt$hexhash
        let (method, rest) = rest.split_once('$').ok_or_else(|| bad(s, "no $"))?;
        let (salt, hash) = rest.split_once('$').ok_or_else(|| bad(s, "no hash"))?;
        let nums: Vec<i64> =
            method.split(':').map(|x| x.parse().map_err(|_| bad(s, "bad scrypt parameters"))).collect::<Result<_>>()?;
        let [n, r, p] = nums[..] else { return Err(bad(s, "Werkzeug scrypt needs N:r:p")) };
        let hash = HEXLOWER.decode(hash.as_bytes()).map_err(|_| bad(s, "hash isn't hex"))?;
        return Ok(scrypt_parsed(n, r, p, salt.as_bytes().to_vec(), salt, hash));
    }
    let fields: Vec<&str> = s.split('$').collect();
    if fields.len() < 3 || !fields[0].is_empty() {
        return Err(bad(s, "unknown format"));
    }
    let id = fields[1];
    match id {
        "argon2id" | "argon2i" | "argon2d" => {
            // $argon2id$v=19$m=..,t=..,p=..$salt$hash (v= may be missing: version 16).
            let (version, rest) = match fields[2].strip_prefix("v=") {
                Some(v) => (v.parse::<u32>().map_err(|_| bad(s, "bad version"))?, &fields[3..]),
                None => (16, &fields[2..]),
            };
            let [params, salt, hash] = rest[..] else { return Err(bad(s, "Argon2 needs params, salt and hash")) };
            let pm = phc_params(params);
            let (m, t, p): (u32, u32, u32) = (num(&pm, "m", s)?, num(&pm, "t", s)?, num(&pm, "p", s)?);
            let salt_b = phc_b64_decode(salt).ok_or_else(|| bad(s, "salt isn't base64"))?;
            let hash_b = phc_b64_decode(hash).ok_or_else(|| bad(s, "hash isn't base64"))?;
            let alg = match id {
                "argon2i" => argon2::Algorithm::Argon2i,
                "argon2d" => argon2::Algorithm::Argon2d,
                _ => argon2::Algorithm::Argon2id,
            };
            let ver = if version == 16 { argon2::Version::V0x10 } else { argon2::Version::V0x13 };
            Ok(Parsed {
                algorithm: id.to_string(),
                version: Some(Value::Int(i64::from(version))),
                params: BTreeMap::from([
                    ("m".into(), Value::Int(i64::from(m))),
                    ("t".into(), Value::Int(i64::from(t))),
                    ("p".into(), Value::Int(i64::from(p))),
                ]),
                salt: salt.to_string(),
                hash_len: hash_b.len(),
                kind: Kind2::Argon2 { alg, version: ver, m, t, p, salt: salt_b, hash: hash_b },
            })
        }
        "2a" | "2b" | "2y" | "2x" => {
            let [_, _, cost, rest] = fields[..] else { return Err(bad(s, "bcrypt needs cost and salt+hash")) };
            if id == "2x" {
                return Err(bad(s, "$2x$ is the buggy pre-2011 crypt_blowfish variant, which isn't supported"));
            }
            let cost: u32 = cost.parse().map_err(|_| bad(s, "bad cost"))?;
            if rest.len() != 53 {
                return Err(bad(s, "bcrypt's salt and hash are 53 characters"));
            }
            let salt_v = bcrypt_b64().decode(&rest.as_bytes()[..22]).map_err(|_| bad(s, "bad salt"))?;
            let salt: [u8; 16] = salt_v.try_into().map_err(|_| bad(s, "bad salt"))?;
            Ok(Parsed {
                algorithm: "bcrypt".into(),
                version: Some(Value::Text(id.into())),
                params: BTreeMap::from([("cost".into(), Value::Int(i64::from(cost)))]),
                salt: rest[..22].to_string(),
                hash_len: 23,
                kind: Kind2::Bcrypt { version: id.into(), cost, salt, full: s.to_string() },
            })
        }
        "scrypt" => {
            let [_, _, params, salt, hash] = fields[..] else {
                return Err(bad(s, "scrypt needs params, salt and hash"));
            };
            let pm = phc_params(params);
            let ln: u32 = num(&pm, "ln", s)?;
            if ln >= 63 {
                return Err(bad(s, "ln is too large"));
            }
            let salt_b = phc_b64_decode(salt).ok_or_else(|| bad(s, "salt isn't base64"))?;
            let hash_b = phc_b64_decode(hash).ok_or_else(|| bad(s, "hash isn't base64"))?;
            Ok(scrypt_parsed(1 << ln, num(&pm, "r", s)?, num(&pm, "p", s)?, salt_b, salt, hash_b))
        }
        "pbkdf2" | "pbkdf2-sha1" | "pbkdf2-sha256" | "pbkdf2-sha512" => {
            let [_, _, params, salt, hash] = fields[..] else {
                return Err(bad(s, "PBKDF2 needs rounds, salt and hash"));
            };
            let hash_name = match id {
                "pbkdf2-sha256" => "sha256",
                "pbkdf2-sha512" => "sha512",
                _ => "sha1",
            };
            // passlib writes the rounds alone; RustCrypto's PHC form "i=N,l=L".
            let it = if params.contains('=') {
                phc_params(params).get("i").map(|v| v.to_string()).ok_or_else(|| bad(s, "missing i"))?
            } else {
                params.to_string()
            };
            let salt_b = phc_b64_decode(salt).ok_or_else(|| bad(s, "salt isn't base64"))?;
            let hash_b = phc_b64_decode(hash).ok_or_else(|| bad(s, "hash isn't base64"))?;
            pbkdf2_parsed(s, hash_name, &it, salt_b, salt, hash_b)
        }
        "5" | "6" => {
            let (rounds, salt, hash) = match fields[2].strip_prefix("rounds=") {
                Some(r) => {
                    let r: u32 = r.parse().map_err(|_| bad(s, "bad rounds"))?;
                    (Some(r), *fields.get(3).ok_or_else(|| bad(s, "no salt"))?, fields.get(4).copied())
                }
                None => (None, fields[2], fields.get(3).copied()),
            };
            let hash = hash.ok_or_else(|| bad(s, "no hash"))?;
            crypt_hash_check(s, hash, if id == "6" { 86 } else { 43 })?;
            Ok(Parsed {
                algorithm: if id == "6" { "sha512-crypt" } else { "sha256-crypt" }.into(),
                version: None,
                params: BTreeMap::from([(
                    "rounds".into(),
                    Value::Int(i64::from(rounds.unwrap_or(5000).clamp(1000, 999_999_999))),
                )]),
                salt: salt.to_string(),
                hash_len: hash.len() * 6 / 8,
                kind: Kind2::Crypt { full: s.to_string(), rounds },
            })
        }
        "1" | "apr1" => {
            let hash = fields.get(3).ok_or_else(|| bad(s, "no hash"))?;
            crypt_hash_check(s, hash, 22)?;
            Ok(Parsed {
                algorithm: if id == "1" { "md5-crypt" } else { "apr1" }.into(),
                version: None,
                params: BTreeMap::from([("rounds".into(), Value::Int(1000))]),
                salt: fields[2].to_string(),
                hash_len: hash.len() * 6 / 8,
                kind: Kind2::Crypt { full: s.to_string(), rounds: None },
            })
        }
        "y" | "gy" | "7" => Err(bad(s, "yescrypt and $7$ scrypt aren't supported")),
        "sha1" | "md5" | "3" => Err(bad(s, "this crypt variant isn't supported")),
        _ => Err(bad(s, "unknown format")),
    }
}

/// A crypt(3) hash field is a fixed number of `./0-9A-Za-z` characters.
fn crypt_hash_check(s: &str, hash: &str, len: usize) -> Result<()> {
    if hash.len() == len && hash.bytes().all(|b| b == b'.' || b == b'/' || b.is_ascii_alphanumeric()) {
        Ok(())
    } else {
        Err(bad(s, &format!("the hash field should be {len} characters of ./0-9A-Za-z")))
    }
}

fn pbkdf2_parsed(s: &str, hash_name: &str, it: &str, salt: Vec<u8>, salt_text: &str, hash: Vec<u8>) -> Result<Parsed> {
    let iterations: u32 = it.parse().map_err(|_| bad(s, "bad iteration count"))?;
    if !matches!(hash_name, "sha1" | "sha256" | "sha512" | "sha224" | "sha384") {
        return Err(bad(s, &format!("unsupported PBKDF2 hash {hash_name:?}")));
    }
    Ok(Parsed {
        algorithm: format!("pbkdf2-{hash_name}"),
        version: None,
        params: BTreeMap::from([("iterations".into(), Value::Int(i64::from(iterations)))]),
        salt: salt_text.to_string(),
        hash_len: hash.len(),
        kind: Kind2::Pbkdf2 { hash_name: hash_name.to_string(), iterations, salt, hash },
    })
}

fn scrypt_parsed(n: i64, r: i64, p: i64, salt: Vec<u8>, salt_text: &str, hash: Vec<u8>) -> Parsed {
    Parsed {
        algorithm: "scrypt".into(),
        version: None,
        params: BTreeMap::from([("n".into(), Value::Int(n)), ("r".into(), Value::Int(r)), ("p".into(), Value::Int(p))]),
        salt: salt_text.to_string(),
        hash_len: hash.len(),
        kind: Kind2::Scrypt { n, r, p, salt, hash },
    }
}

// ---------- the ops ----------

/// Limits on what a hash string may ask for, so verifying a hostile one
/// can't take all the memory or hours of CPU.
const MAX_ARGON2_KIB: u32 = 1 << 20;
const MAX_ARGON2_PASSES: u32 = 1000;
const MAX_PBKDF2_ITERATIONS: u32 = 100_000_000;
const MAX_CRYPT_ROUNDS: u32 = 50_000_000;

fn argon2_hash(
    alg: argon2::Algorithm,
    version: argon2::Version,
    (m, t, p): (u32, u32, u32),
    pw: &[u8],
    salt: &[u8],
    len: usize,
) -> Result<Vec<u8>> {
    if m > MAX_ARGON2_KIB || t > MAX_ARGON2_PASSES {
        return Err(Error::op(format!("Argon2 m={m}, t={t} is beyond the limits (1 GiB, 1000 passes)")));
    }
    let params = argon2::Params::new(m, t, p, Some(len)).map_err(|e| Error::op(format!("Argon2: {e}")))?;
    let mut out = vec![0; len];
    argon2::Argon2::new(alg, version, params)
        .hash_password_into(pw, salt, &mut out)
        .map_err(|e| Error::op(format!("Argon2: {e}")))?;
    Ok(out)
}

fn opt(a: &Args, name: &str) -> Result<Option<u32>> {
    match a.get(name) {
        Value::Null => Ok(None),
        v => {
            let i = v.as_i64()?;
            u32::try_from(i).map(Some).map_err(|_| Error::Arg(format!("{name} must be from 0 to 2^32 - 1, got {i}")))
        }
    }
}

fn crypt_salt(given: &str, max: usize) -> Result<String> {
    if given.is_empty() {
        return random_crypt_salt(max);
    }
    if given.len() > max || !given.bytes().all(|b| ITOA64.contains(&b)) {
        return Err(Error::Arg(format!("this salt must be at most {max} characters of ./0-9A-Za-z")));
    }
    Ok(given.to_string())
}

fn password_hash(v: Value, a: &Args) -> Result<Value> {
    let pw = v.into_bytes();
    let alg = a.str("algorithm");
    let given = a.str("salt");
    let salt_bytes = |n: usize| if given.is_empty() { random_salt(n) } else { Ok(given.as_bytes().to_vec()) };
    let (cost, iterations, memory, parallelism) =
        (opt(a, "cost")?, opt(a, "iterations")?, opt(a, "memory")?, opt(a, "parallelism")?);
    let out = match alg {
        "argon2id" | "argon2i" | "argon2d" => {
            let algorithm = match alg {
                "argon2i" => argon2::Algorithm::Argon2i,
                "argon2d" => argon2::Algorithm::Argon2d,
                _ => argon2::Algorithm::Argon2id,
            };
            let (m, t, p) = (memory.unwrap_or(19_456), iterations.unwrap_or(2), parallelism.unwrap_or(1));
            let salt = salt_bytes(16)?;
            let hash = argon2_hash(algorithm, argon2::Version::V0x13, (m, t, p), &pw, &salt, 32)?;
            format!("${alg}$v=19$m={m},t={t},p={p}${}${}", BASE64_NOPAD.encode(&salt), BASE64_NOPAD.encode(&hash))
        }
        "bcrypt" => {
            let cost = cost.unwrap_or(12);
            if !(4..=MAX_BCRYPT_COST).contains(&cost) {
                return Err(Error::Arg(format!("bcrypt cost must be from 4 to {MAX_BCRYPT_COST}, got {cost}")));
            }
            let salt: [u8; 16] =
                salt_bytes(16)?.try_into().map_err(|_| Error::Arg("a bcrypt salt must be exactly 16 bytes".into()))?;
            bcrypt_string("2b", cost, &salt, &pw)
        }
        "scrypt" => {
            let (ln, p) = (cost.unwrap_or(17), parallelism.unwrap_or(1));
            if !(1..=40).contains(&ln) {
                return Err(Error::Arg(format!("scrypt cost (log2 of N) must be from 1 to 40, got {ln}")));
            }
            let salt = salt_bytes(16)?;
            let mut hash = vec![0; 32];
            super::kdf::scrypt(&pw, &salt, 1 << ln, 8, i64::from(p), &mut hash)?;
            format!("$scrypt$ln={ln},r=8,p={p}${}${}", BASE64_NOPAD.encode(&salt), BASE64_NOPAD.encode(&hash))
        }
        "pbkdf2-sha256" | "pbkdf2-sha512" => {
            let (name, default_it, len) =
                if alg == "pbkdf2-sha256" { ("sha256", 600_000, 32) } else { ("sha512", 210_000, 64) };
            let it = iterations.unwrap_or(default_it);
            if !(1..=MAX_PBKDF2_ITERATIONS).contains(&it) {
                return Err(Error::Arg(format!("iterations must be from 1 to {MAX_PBKDF2_ITERATIONS}")));
            }
            let salt = salt_bytes(16)?;
            let mut hash = vec![0; len];
            super::kdf::pbkdf2(name, &pw, &salt, it, &mut hash)?;
            format!("${alg}${it}${}${}", ab64(&salt), ab64(&hash))
        }
        "sha512-crypt" | "sha256-crypt" => {
            if iterations.is_some_and(|r| r > MAX_CRYPT_ROUNDS) {
                return Err(Error::Arg(format!("at most {MAX_CRYPT_ROUNDS} rounds")));
            }
            sha_crypt_string(alg == "sha512-crypt", &pw, &crypt_salt(given, 16)?, iterations)
        }
        "md5-crypt" => md5_crypt_string("$1$", &pw, &crypt_salt(given, 8)?),
        "apr1" => md5_crypt_string("$apr1$", &pw, &crypt_salt(given, 8)?),
        other => return Err(Error::Arg(format!("unknown algorithm {other:?}"))),
    };
    Ok(Value::Text(out))
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

fn password_verify(v: Value, a: &Args) -> Result<Value> {
    let pw = v.into_bytes();
    let stored = a.str("hash").trim();
    let p = parse(stored)?;
    let ok = match p.kind {
        Kind2::Argon2 { alg, version, m, t, p, salt, hash } => {
            let got = argon2_hash(alg, version, (m, t, p), &pw, &salt, hash.len())?;
            same(&got, &hash)
        }
        Kind2::Bcrypt { version, cost, salt, full } => {
            if !(4..=MAX_BCRYPT_COST).contains(&cost) {
                return Err(Error::op(format!("bcrypt cost {cost} is outside 4 to {MAX_BCRYPT_COST}")));
            }
            same(bcrypt_string(&version, cost, &salt, &pw).as_bytes(), full.as_bytes())
        }
        Kind2::Scrypt { n, r, p, salt, hash } => {
            let mut got = vec![0; hash.len().max(1)];
            super::kdf::scrypt(&pw, &salt, n, r, p, &mut got)?;
            same(&got, &hash)
        }
        Kind2::Pbkdf2 { hash_name, iterations, salt, hash } => {
            if !(1..=MAX_PBKDF2_ITERATIONS).contains(&iterations) || hash.is_empty() {
                return Err(Error::op(format!("PBKDF2 with {iterations} iterations is outside the limits")));
            }
            let mut got = vec![0; hash.len()];
            super::kdf::pbkdf2(&hash_name, &pw, &salt, iterations, &mut got)?;
            same(&got, &hash)
        }
        Kind2::Crypt { full, rounds } => {
            if rounds.is_some_and(|r| r > MAX_CRYPT_ROUNDS) {
                return Err(Error::op(format!("more than {MAX_CRYPT_ROUNDS} rounds")));
            }
            let salt = p.salt.as_str();
            let got = match p.algorithm.as_str() {
                "sha512-crypt" => sha_crypt_string(true, &pw, salt, rounds),
                "sha256-crypt" => sha_crypt_string(false, &pw, salt, rounds),
                "md5-crypt" => md5_crypt_string("$1$", &pw, salt),
                _ => md5_crypt_string("$apr1$", &pw, salt),
            };
            same(got.as_bytes(), full.as_bytes())
        }
    };
    Ok(Value::Bool(ok))
}

fn password_hash_parse(v: Value, _: &Args) -> Result<Value> {
    let p = parse(&v.into_text()?)?;
    let mut m = BTreeMap::from([
        ("algorithm".to_string(), Value::Text(p.algorithm)),
        ("params".to_string(), Value::Map(p.params)),
        ("salt".to_string(), Value::Text(p.salt)),
        ("hash_length".to_string(), Value::Int(p.hash_len as i64)),
    ]);
    if let Some(v) = p.version {
        m.insert("version".to_string(), v);
    }
    Ok(Value::Map(m))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use super::*;

    fn verify(pw: &str, hash: &str) -> bool {
        op("password_verify", pw, &[("hash", Value::from(hash))]) == Value::Bool(true)
    }

    // Each made by the reference tool named; see testdata/password/README.md.
    const KNOWN: &[(&str, &str)] = &[
        // openssl passwd -6 -salt saltsalt password
        (
            "password",
            "$6$saltsalt$qFmFH.bQmmtXzyBY0s9v7Oicd2z4XSIecDzlB5KiA2/jctKu9YterLp8wwnSq.qc.eoxqOmSuNp2xS0ktL3nh/",
        ),
        // Drepper's specification's test vectors (the first checked with openssl passwd -5)
        ("Hello world!", "$5$saltstring$5B8vYYiY.CVt1RlTTf8KbXBH3hsxY/GNooZaBBGWEc5"),
        ("Hello world!", "$5$rounds=10000$saltstringsaltst$3xv.VbSHBb41AL9AvLeujZkZRBAwqFMz2.opqey6IcA"),
        (
            "Hello world!",
            "$6$saltstring$svn8UoSVapNtMuq1ukKS4tPQd8iKwSMHWjl/O817G3uBnIFNjnQJuesI68u4OTLiBFdcbYEdFCoEOfaS35inz1",
        ),
        (
            "Hello world!",
            "$6$rounds=10000$saltstringsaltst$OW1/O6BYHV6BcXZu8QVeXbDWra3Oeqh0sbHbbMCVNSnCM/UrjmM0Dp8vOuZeHBy/YTBmSK6H9qs/y3RnOaw5v.",
        ),
        // openssl passwd -1 -salt saltsalt password; openssl passwd -apr1 -salt saltsalt password
        ("password", "$1$saltsalt$qjXMvbEw8oaL.CzflDtaK/"),
        ("password", "$apr1$saltsalt$yAAkm4libquA.ZWLHbSBq/"),
        // OpenBSD's bcrypt test vectors (checked with Python's bcrypt package)
        ("", "$2a$06$DCq7YPn5Rq63x1Lad4cll.TV4S6ytwfsfvkgY8jIucDrjc8deX1s."),
        ("abcdefghijklmnopqrstuvwxyz", "$2a$06$.rCVZVOThsIa97pEDOxvGuRRgzG64bvtJ0938xuqzv18d3ZpQhstC"),
        ("~!@#$%^&*()      ~!@#$%^&*()PNBFRD", "$2a$06$fPIsBO8qRqkjj273rfaOI.HtSV9jLDpTbZn782DC6/t7qT67P6FfO"),
        // argon2-cffi: hash_secret(b"password", b"somesalt", time_cost=2, memory_cost=65536, parallelism=4, type=ID)
        ("password", "$argon2id$v=19$m=65536,t=2,p=4$c29tZXNhbHQ$GpZ3sK/oH9p7VIiV56G/64Zo/8GaUw434IimaPqxwCo"),
        // Python passlib: pbkdf2_sha256.hash("password", rounds=1000, salt=b"saltsaltsaltsalt")
        ("password", "$pbkdf2-sha256$1000$c2FsdHNhbHRzYWx0c2FsdA$8nX7hwFEzIB8aPajJTYK8weHQc5Ngz0pFVAKvSu4jQA"),
    ];

    #[test]
    fn verifies_known_hashes() {
        for (pw, hash) in KNOWN {
            assert!(verify(pw, hash), "{hash}");
            assert!(!verify("wrong", hash), "{hash}");
        }
    }

    #[test]
    fn hashes_round_trip() {
        for alg in ALGORITHMS {
            let mut args = vec![("algorithm", Value::from(*alg))];
            match *alg {
                "argon2id" | "argon2i" | "argon2d" => args.push(("memory", Value::Int(64))),
                "bcrypt" => args.push(("cost", Value::Int(4))),
                "scrypt" => args.push(("cost", Value::Int(4))),
                "pbkdf2-sha256" | "pbkdf2-sha512" => args.push(("iterations", Value::Int(10))),
                _ => {}
            }
            let h = op("password_hash", "hunter2", &args).into_text().unwrap();
            assert!(verify("hunter2", &h), "{alg}: {h}");
            assert!(!verify("hunter3", &h), "{alg}: {h}");
            let parsed = op("password_hash_parse", h.as_str(), &[]).into_map().unwrap();
            assert_eq!(parsed["algorithm"], Value::from(*alg), "{h}");
            // Random salts: two hashes of the same password differ.
            assert_ne!(op("password_hash", "hunter2", &args).into_text().unwrap(), h, "{alg}");
        }
        // A fixed salt gives a fixed result, the same as openssl's.
        let fixed = [("algorithm", Value::from("sha512-crypt")), ("salt", Value::from("saltsalt"))];
        assert_eq!(op("password_hash", "password", &fixed), Value::from(KNOWN[0].1));
    }

    #[test]
    fn parses_and_refuses() {
        let p = op("password_hash_parse", KNOWN[10].1, &[]).into_map().unwrap();
        assert_eq!(p["version"], Value::Int(19));
        assert_eq!(p["params"].to_json().to_string(), r#"{"m":65536,"p":4,"t":2}"#);
        assert_eq!(p["salt"], Value::from("c29tZXNhbHQ"));
        assert_eq!(p["hash_length"], Value::Int(32));
        let p = op("password_hash_parse", "pbkdf2_sha256$870000$abc$aGFzaA==", &[]).into_map().unwrap();
        assert_eq!(p["params"].to_json().to_string(), r#"{"iterations":870000}"#);
        // Hostile costs are refused rather than run.
        for hash in [
            "$argon2id$v=19$m=4294967295,t=2,p=1$c29tZXNhbHQ$aGFzaGhhc2g",
            "$2b$31$DCq7YPn5Rq63x1Lad4cll.TV4S6ytwfsfvkgY8jIucDrjc8deX1s.",
            "$scrypt$ln=40,r=8,p=1$c2FsdA$aGFzaA",
            &format!("$6$rounds=999999999$salt${}", "x".repeat(86)),
        ] {
            assert!(try_op("password_verify", "x", &[("hash", Value::from(hash))]).is_err(), "{hash}");
        }
        // Non-ASCII where a fixed-width field is expected mustn't panic.
        let wide = format!("$2b$05${}", "é".repeat(26) + "x");
        for junk in ["", "plain", "$y$j9T$salt$hash", "$2x$05$abc", "$argon2id$m=1$x", &wide, "$6$日本$x", "$1$$"] {
            assert!(try_op("password_hash_parse", junk, &[]).is_err(), "{junk}");
        }
    }
}
