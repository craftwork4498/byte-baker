//! Key derivation: PBKDF2 (RFC 8018), HKDF (RFC 5869), scrypt (RFC 7914)
//! and OpenSSL's EVP_BytesToKey. PBKDF2 and HKDF are written over the shared
//! HMAC table, so they take every hash `hmac` does.

use std::collections::BTreeMap;

use data_encoding::{BASE64, HEXLOWER};

use super::digests::{HMAC_HASHES, with_digest};
use super::keys::{KEY_FORMATS, key_bytes};
use super::prelude::*;

const OUTPUT: ArgSpec = ArgSpec::choice("output", &["hex", "bytes", "base64"], "hex", "How to give the derived key");
const SALT: ArgSpec = ArgSpec::text("salt", "", "The salt");
const SALT_FORMAT: ArgSpec = ArgSpec::choice("salt_format", KEY_FORMATS, "hex", "How the salt is written");

/// The longest key the KDFs make (HKDF's own limit is 255 hash lengths).
const MAX_LEN: i64 = 1 << 20;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "pbkdf2",
        category: Category::Crypto,
        description: "Derive a key from a password with PBKDF2 (RFC 8018, PKCS #5) using HMAC with any hash \
                      `hmac` offers. The input is the password; the salt, iteration count, hash and key length \
                      must match whatever made the key you want to reproduce. The default of 600,000 \
                      iterations of SHA-256 is OWASP's advice for new password storage. Gives the key as hex, \
                      bytes or base64. Python's `hashlib.pbkdf2_hmac` and `openssl kdf PBKDF2` give the same \
                      result. For storing passwords, `password_hash` writes the whole hash string.",
        args: &[
            SALT,
            SALT_FORMAT,
            ArgSpec::int("iterations", 600_000, "Iteration count"),
            ArgSpec::choice("hash", HMAC_HASHES, "sha256", "Hash for HMAC"),
            ArgSpec::int("length", 32, "Key length in bytes"),
            OUTPUT,
        ],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(pbkdf2_op),
    },
    OpDef {
        name: "hkdf",
        category: Category::Crypto,
        description: "Derive keys from a secret with HKDF (RFC 5869): extract a pseudorandom key from the input \
                      with the salt, then expand it with the info to the length asked for, using HMAC with any \
                      hash `hmac` offers. `mode` can run just one stage: `extract` gives the pseudorandom key \
                      (one hash long), and `expand` treats the input as that key already. An empty salt means \
                      a hash length of zeros, as the RFC says. The length is at most 255 times the hash \
                      length. Used in TLS 1.3, Signal, Noise and WebCrypto's deriveKey.",
        args: &[
            SALT,
            SALT_FORMAT,
            ArgSpec::text("info", "", "Context and application specific information"),
            ArgSpec::choice("info_format", KEY_FORMATS, "text", "How the info is written"),
            ArgSpec::choice("hash", HMAC_HASHES, "sha256", "Hash for HMAC"),
            ArgSpec::int("length", 32, "Key length in bytes (ignored for mode=extract)"),
            ArgSpec::choice(
                "mode",
                &["extract_and_expand", "extract", "expand"],
                "extract_and_expand",
                "Which stages to run",
            ),
            OUTPUT,
        ],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(hkdf_op),
    },
    OpDef {
        name: "scrypt",
        category: Category::Crypto,
        description: "Derive a key from a password with scrypt (RFC 7914), the memory-hard KDF. `n` is the \
                      CPU and memory cost (a power of two), `r` the block size and `p` the parallelism; memory \
                      use is 128 x n x r bytes (16 MiB for the defaults n=16384, r=8), and more than 1 GiB is \
                      refused. Python's `hashlib.scrypt` and `openssl kdf SCRYPT` give the same result. For \
                      storing passwords, `password_hash` writes the whole hash string.",
        args: &[
            SALT,
            SALT_FORMAT,
            ArgSpec::int("n", 16_384, "CPU/memory cost: a power of two"),
            ArgSpec::int("r", 8, "Block size"),
            ArgSpec::int("p", 1, "Parallelism"),
            ArgSpec::int("length", 32, "Key length in bytes"),
            OUTPUT,
        ],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(scrypt_op),
    },
    OpDef {
        name: "evp_bytes_to_key",
        category: Category::Crypto,
        description: "Derive a key and IV from a password as OpenSSL's EVP_BytesToKey does, which `openssl enc` \
                      used before `-pbkdf2` (and still does without it), as do CryptoJS's passphrase mode and \
                      many old tools. Repeatedly hashes the previous block, the password and the 8-byte salt \
                      (none when empty). Gives {key, iv} in the output format. The defaults (MD5, one \
                      iteration, a 32-byte key and 16-byte IV) match `openssl enc -aes-256-cbc -md md5`; \
                      OpenSSL 1.1 and later use SHA-256. The salt is the 8 bytes after `Salted__` at the start \
                      of `openssl enc` output. Weak by design; use it only to read old data.",
        args: &[
            SALT,
            SALT_FORMAT,
            ArgSpec::choice("hash", HMAC_HASHES, "md5", "Hash (OpenSSL 1.1+ uses sha256)"),
            ArgSpec::int("iterations", 1, "Iteration count"),
            ArgSpec::int("key_length", 32, "Key length in bytes"),
            ArgSpec::int("iv_length", 16, "IV length in bytes (0 for none)"),
            OUTPUT,
        ],
        input: Kind::Bytes,
        output: Kind::Map,
        run: Runner::Sync(evp_op),
    },
];

fn encode(b: Vec<u8>, a: &Args) -> Value {
    match a.str("output") {
        "bytes" => Value::Bytes(b),
        "base64" => Value::Text(BASE64.encode(&b)),
        _ => Value::Text(HEXLOWER.encode(&b)),
    }
}

fn length(a: &Args, name: &str) -> Result<usize> {
    let n = a.int(name);
    if (1..=MAX_LEN).contains(&n) {
        Ok(n as usize)
    } else {
        Err(Error::Arg(format!("{name} must be from 1 to {MAX_LEN}, got {n}")))
    }
}

/// PBKDF2 with HMAC over the hash called `name`.
pub(super) fn pbkdf2(name: &str, password: &[u8], salt: &[u8], iterations: u32, out: &mut [u8]) -> Result<()> {
    use hmac::{KeyInit, Mac, SimpleHmac};
    with_digest!(name, D => {
        // The keyed state is set up once and cloned for each block.
        let keyed = <SimpleHmac<D> as KeyInit>::new_from_slice(password).expect("HMAC takes keys of any length");
        let hlen = <SimpleHmac<D> as hmac::digest::OutputSizeUser>::output_size();
        for (i, chunk) in out.chunks_mut(hlen).enumerate() {
            let mut mac = keyed.clone();
            mac.update(salt);
            mac.update(&(i as u32 + 1).to_be_bytes());
            let mut u = mac.finalize().into_bytes();
            let mut t = u;
            for _ in 1..iterations {
                let mut mac = keyed.clone();
                mac.update(&u);
                u = mac.finalize().into_bytes();
                t.iter_mut().zip(u.iter()).for_each(|(a, b)| *a ^= b);
            }
            chunk.copy_from_slice(&t[..chunk.len()]);
        }
        Ok(())
    }, other => Err(Error::Arg(format!("unsupported hash {other:?}"))))
}

fn pbkdf2_op(v: Value, a: &Args) -> Result<Value> {
    let it = a.int("iterations");
    let iterations = u32::try_from(it)
        .ok()
        .filter(|&i| i >= 1)
        .ok_or_else(|| Error::Arg(format!("iterations must be at least 1, got {it}")))?;
    let mut out = vec![0; length(a, "length")?];
    pbkdf2(a.str("hash"), &v.into_bytes(), &key_bytes(a, "salt", "salt_format")?, iterations, &mut out)?;
    Ok(encode(out, a))
}

fn hkdf_op(v: Value, a: &Args) -> Result<Value> {
    use hmac::{KeyInit, Mac, SimpleHmac};
    let ikm = v.into_bytes();
    let salt = key_bytes(a, "salt", "salt_format")?;
    let info = key_bytes(a, "info", "info_format")?;
    let mode = a.str("mode");
    let len = length(a, "length")?;
    let out = with_digest!(a.str("hash"), D => {
        let mac = |key: &[u8], parts: &[&[u8]]| {
            let mut m = <SimpleHmac<D> as KeyInit>::new_from_slice(key).expect("HMAC takes keys of any length");
            parts.iter().for_each(|p| m.update(p));
            m.finalize().into_bytes().to_vec()
        };
        let hlen = <SimpleHmac<D> as hmac::digest::OutputSizeUser>::output_size();
        let prk = if mode == "expand" {
            ikm
        } else {
            let salt = if salt.is_empty() { vec![0; hlen] } else { salt };
            mac(&salt, &[&ikm])
        };
        if mode == "extract" {
            prk
        } else {
            if len > 255 * hlen {
                return Err(Error::Arg(format!("HKDF can make at most {} bytes with this hash", 255 * hlen)));
            }
            let mut okm = Vec::with_capacity(len);
            let mut t: Vec<u8> = Vec::new();
            for i in 1..=len.div_ceil(hlen) {
                t = mac(&prk, &[&t, &info, &[i as u8]]);
                okm.extend_from_slice(&t);
            }
            okm.truncate(len);
            okm
        }
    }, other => return Err(Error::Arg(format!("unsupported hash {other:?}"))));
    Ok(encode(out, a))
}

/// The most memory scrypt may use.
const SCRYPT_MAX_MEM: u64 = 1 << 30;

pub(super) fn scrypt(password: &[u8], salt: &[u8], n: i64, r: i64, p: i64, out: &mut [u8]) -> Result<()> {
    if n < 2 || n.count_ones() != 1 {
        return Err(Error::Arg(format!("n must be a power of two above 1, got {n}")));
    }
    let (r, p) = match (u32::try_from(r), u32::try_from(p)) {
        (Ok(r), Ok(p)) if r >= 1 && p >= 1 && u64::from(r) * u64::from(p) < 1 << 30 => (r, p),
        _ => return Err(Error::Arg(format!("r and p must be at least 1, with r x p below 2^30 (got {r} and {p})"))),
    };
    let mem = 128u64.saturating_mul(n as u64).saturating_mul(u64::from(r));
    if mem > SCRYPT_MAX_MEM {
        return Err(Error::Arg(format!("n={n}, r={r} needs {} MiB; at most 1024 MiB is allowed", mem >> 20)));
    }
    let params = scrypt::Params::new(n.trailing_zeros() as u8, r, p).map_err(|e| Error::Arg(e.to_string()))?;
    scrypt::scrypt(password, salt, &params, out).map_err(|e| Error::Arg(e.to_string()))
}

fn scrypt_op(v: Value, a: &Args) -> Result<Value> {
    let mut out = vec![0; length(a, "length")?];
    scrypt(&v.into_bytes(), &key_bytes(a, "salt", "salt_format")?, a.int("n"), a.int("r"), a.int("p"), &mut out)?;
    Ok(encode(out, a))
}

fn evp_op(v: Value, a: &Args) -> Result<Value> {
    let password = v.into_bytes();
    let salt = key_bytes(a, "salt", "salt_format")?;
    if !salt.is_empty() && salt.len() != 8 {
        return Err(Error::Arg(format!("the salt must be 8 bytes (or empty), got {}", salt.len())));
    }
    let it = a.int("iterations");
    if !(1..=10_000_000).contains(&it) {
        return Err(Error::Arg(format!("iterations must be from 1 to 10,000,000, got {it}")));
    }
    let key_len = length(a, "key_length")?;
    let iv_len = a.int("iv_length");
    if !(0..=1024).contains(&iv_len) {
        return Err(Error::Arg(format!("iv_length must be from 0 to 1024, got {iv_len}")));
    }
    let want = key_len + iv_len as usize;
    let hash = a.str("hash");
    let mut out = Vec::with_capacity(want);
    let mut prev: Vec<u8> = Vec::new();
    while out.len() < want {
        let mut d = super::digests::digest(hash, &[&prev[..], &password, &salt].concat())?;
        for _ in 1..it {
            d = super::digests::digest(hash, &d)?;
        }
        out.extend_from_slice(&d);
        prev = d;
    }
    let iv = out[key_len..want].to_vec();
    out.truncate(key_len);
    Ok(Value::Map(BTreeMap::from([("key".to_string(), encode(out, a)), ("iv".to_string(), encode(iv, a))])))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use super::*;

    fn args(pairs: &[(&'static str, &str)]) -> Vec<(&'static str, Value)> {
        pairs
            .iter()
            .map(|(k, v)| match v.parse::<i64>() {
                Ok(n) if !k.starts_with("salt") && *k != "info" => (*k, Value::Int(n)),
                _ => (*k, Value::Text(v.to_string())),
            })
            .collect()
    }

    // RFC 6070 (PBKDF2-HMAC-SHA1), and SHA-256/512 from Python's
    // hashlib.pbkdf2_hmac.
    #[test]
    fn pbkdf2_vectors() {
        for (pw, salt, it, len, hash, want) in [
            ("password", "salt", "1", "20", "sha1", "0c60c80f961f0e71f3a9b524af6012062fe037a6"),
            ("password", "salt", "4096", "20", "sha1", "4b007901b765489abead49d926f721d065a429c1"),
            (
                "passwordPASSWORDpassword",
                "saltSALTsaltSALTsaltSALTsaltSALTsalt",
                "4096",
                "25",
                "sha1",
                "3d2eec4fe41c849b80c8d83662c0e44a8b291a964cf2f07038",
            ),
            (
                "password",
                "salt",
                "1",
                "32",
                "sha256",
                "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b",
            ),
            (
                "password",
                "salt",
                "1000",
                "64",
                "sha512",
                "afe6c5530785b6cc6b1c6453384731bd5ee432ee549fd42fb6695779ad8a1c5bf59de69c48f774efc4007d5298f9033c0241d5ab69305e7b64eceeb8d834cfec",
            ),
        ] {
            let a =
                args(&[("salt", salt), ("salt_format", "text"), ("iterations", it), ("length", len), ("hash", hash)]);
            assert_eq!(op("pbkdf2", pw, &a), Value::from(want), "{pw} {it} {hash}");
        }
        assert!(try_op("pbkdf2", "x", &args(&[("iterations", "0")])).is_err());
        assert!(try_op("pbkdf2", "x", &args(&[("length", "0")])).is_err());
    }

    // RFC 5869 appendix A, test cases 1 and 3.
    #[test]
    fn hkdf_vectors() {
        let ikm = Value::Bytes(vec![0x0b; 22]);
        let a = args(&[
            ("salt", "000102030405060708090a0b0c"),
            ("info", "f0f1f2f3f4f5f6f7f8f9"),
            ("info_format", "hex"),
            ("length", "42"),
        ]);
        assert_eq!(
            op("hkdf", ikm.clone(), &a),
            Value::from("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865")
        );
        let mut extract = a.clone();
        extract.push(("mode", Value::from("extract")));
        let prk = op("hkdf", ikm.clone(), &extract);
        assert_eq!(prk, Value::from("077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5"));
        let expand =
            args(&[("info", "f0f1f2f3f4f5f6f7f8f9"), ("info_format", "hex"), ("length", "42"), ("mode", "expand")]);
        let prk_bytes = data_encoding::HEXLOWER.decode(prk.into_text().unwrap().as_bytes()).unwrap();
        assert_eq!(op("hkdf", Value::Bytes(prk_bytes), &expand), op("hkdf", ikm.clone(), &a));
        // Test case 3: no salt, no info.
        assert_eq!(
            op("hkdf", ikm, &args(&[("length", "42")])),
            Value::from("8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8")
        );
        assert!(try_op("hkdf", "x", &args(&[("length", "9000")])).is_err());
    }

    // RFC 7914 section 12.
    #[test]
    fn scrypt_vectors() {
        assert_eq!(
            op("scrypt", "", &args(&[("n", "16"), ("r", "1"), ("p", "1"), ("length", "64")])),
            Value::from(
                "77d6576238657b203b19ca42c18a0497f16b4844e3074ae8dfdffa3fede21442fcd0069ded0948f8326a753a0fc81f17e8d3e0fb2e0d3628cf35e20c38d18906"
            )
        );
        assert_eq!(
            op(
                "scrypt",
                "password",
                &args(&[
                    ("salt", "NaCl"),
                    ("salt_format", "text"),
                    ("n", "1024"),
                    ("r", "8"),
                    ("p", "16"),
                    ("length", "64")
                ])
            ),
            Value::from(
                "fdbabe1c9d3472007856e7190d01e9fe7c6ad7cbc8237830e77376634b3731622eaf30d92e22a3886ff109279d9830dac727afb94a83ee6d8360cbdfa2cc0640"
            )
        );
        assert!(try_op("scrypt", "x", &args(&[("n", "1000")])).is_err(), "not a power of two");
        assert!(try_op("scrypt", "x", &args(&[("n", "1048576"), ("r", "16")])).is_err(), "2 GiB");
    }

    // From `openssl enc -aes-256-cbc -md md5 -S 0102030405060708 -k secret -P`
    // and the same with -md sha256.
    #[test]
    fn evp_bytes_to_key_matches_openssl() {
        let m = op("evp_bytes_to_key", "secret", &args(&[("salt", "0102030405060708")])).into_map().unwrap();
        assert_eq!(m["key"], Value::from("c9e5a1bd216dbe1317e230cef48f38ee7f0e17ad64022144bccec4a1aa2879ab"));
        assert_eq!(m["iv"], Value::from("e24b32bbbc4ef02ecbcb6576523ad893"));
        let m = op("evp_bytes_to_key", "secret", &args(&[("salt", "0102030405060708"), ("hash", "sha256")]))
            .into_map()
            .unwrap();
        assert_eq!(m["key"], Value::from("03b375940cb96c16f84faa87f5ef39cc0bc7066ccd3e14456d9d74e438e35832"));
        assert_eq!(m["iv"], Value::from("904aebc6e588fdb49fd15806bb4fee6f"));
        assert!(try_op("evp_bytes_to_key", "x", &args(&[("salt", "0102")])).is_err());
    }
}
