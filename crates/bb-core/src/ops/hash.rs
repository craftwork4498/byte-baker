use md5::Md5;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

use super::prelude::*;

const OUT: ArgSpec = ArgSpec::choice("output", &["hex", "bytes"], "hex", "Hex text or raw digest bytes");

/// Algorithms for `hash` and `all_hashes`.
const HASHES: &[&str] = &[
    "md4",
    "md5",
    "sha1",
    "sha224",
    "sha256",
    "sha384",
    "sha512",
    "sha512-224",
    "sha512-256",
    "sha3-224",
    "sha3-256",
    "sha3-384",
    "sha3-512",
    "keccak-224",
    "keccak-256",
    "keccak-384",
    "keccak-512",
    "blake2b-256",
    "blake2b-512",
    "blake2s-256",
    "blake3",
    "ripemd-160",
    "whirlpool",
    "sm3",
];

/// Algorithms for `hmac`: every hash except BLAKE3, which has its own keyed mode.
const HMAC_HASHES: &[&str] = &[
    "md4",
    "md5",
    "sha1",
    "sha224",
    "sha256",
    "sha384",
    "sha512",
    "sha512-224",
    "sha512-256",
    "sha3-224",
    "sha3-256",
    "sha3-384",
    "sha3-512",
    "keccak-224",
    "keccak-256",
    "keccak-384",
    "keccak-512",
    "blake2b-256",
    "blake2b-512",
    "blake2s-256",
    "ripemd-160",
    "whirlpool",
    "sm3",
];

const CHECKSUMS: &[&str] = &[
    "adler32",
    "fletcher16",
    "fletcher32",
    "fletcher64",
    "crc8",
    "crc16",
    "crc16-ccitt",
    "crc16-xmodem",
    "crc16-kermit",
    "crc16-modbus",
    "crc32",
    "crc32c",
    "crc64-xz",
    "crc64-ecma",
];

macro_rules! hash_op {
    ($name:literal, $desc:literal, $f:expr) => {
        OpDef {
            name: $name,
            category: Category::Hashing,
            description: $desc,
            args: &[OUT],
            input: Kind::Bytes,
            output: Kind::Any,
            run: Runner::Sync(|v, a| finish($f(&v.into_bytes()), a)),
        }
    };
}

pub static OPS: &[OpDef] = &[
    hash_op!("md5", "MD5 digest (not collision resistant).", |b: &[u8]| Md5::digest(b).to_vec()),
    hash_op!("sha1", "SHA-1 digest (not collision resistant).", |b: &[u8]| Sha1::digest(b).to_vec()),
    hash_op!("sha256", "SHA-256 digest.", |b: &[u8]| Sha256::digest(b).to_vec()),
    hash_op!("sha512", "SHA-512 digest.", |b: &[u8]| Sha512::digest(b).to_vec()),
    hash_op!("crc32", "CRC-32 (IEEE) checksum.", |b: &[u8]| crc32fast::hash(b).to_be_bytes().to_vec()),
    OpDef {
        name: "hash",
        category: Category::Hashing,
        description: "Digest with any supported algorithm: MD4/5, SHA-1, SHA-2, SHA-3, Keccak (as in Ethereum), BLAKE2, BLAKE3, RIPEMD-160, Whirlpool or SM3.",
        args: &[ArgSpec::choice("algorithm", HASHES, "sha256", "Hash algorithm"), OUT],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(|v, a| finish(digest(a.str("algorithm"), &v.into_bytes())?, a)),
    },
    OpDef {
        name: "all_hashes",
        category: Category::Hashing,
        description: "Every supported digest of the input, as a map from algorithm to hex. Handy for identifying an unknown hash.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Map,
        run: Runner::Sync(|v, _| {
            let b = v.into_bytes();
            HASHES
                .iter()
                .map(|&name| Ok((name.to_string(), Value::Text(hex(&digest(name, &b)?)))))
                .collect::<Result<_>>()
                .map(Value::Map)
        }),
    },
    OpDef {
        name: "shake",
        category: Category::Hashing,
        description: "SHAKE128 or SHAKE256: SHA-3 with output of any length.",
        args: &[
            ArgSpec::choice("variant", &["128", "256"], "256", "Security strength in bits"),
            ArgSpec::int("length", 32, "Output length in bytes"),
            OUT,
        ],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(shake),
    },
    OpDef {
        name: "hmac",
        category: Category::Hashing,
        description: "Keyed-hash message authentication code (RFC 2104) with any hash except BLAKE3.",
        args: &[
            ArgSpec::text_req("key", "Secret key"),
            ArgSpec::choice("key_format", &["text", "hex"], "text", "How the key is written"),
            ArgSpec::choice("algorithm", HMAC_HASHES, "sha256", "Hash algorithm"),
            OUT,
        ],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(hmac),
    },
    OpDef {
        name: "checksum",
        category: Category::Hashing,
        description: "Non-cryptographic checksums: Adler-32, Fletcher and CRCs (crc16 is CRC-16/ARC, crc16-ccitt is CCITT-FALSE, crc32c is iSCSI).",
        args: &[
            ArgSpec::choice("algorithm", CHECKSUMS, "crc32", "Checksum algorithm"),
            ArgSpec::choice("output", &["hex", "bytes", "int"], "hex", "Hex text, big-endian bytes, or a number"),
        ],
        input: Kind::Bytes,
        output: Kind::Any,
        run: Runner::Sync(checksum),
    },
    OpDef {
        name: "ntlm",
        category: Category::Hashing,
        description: "NT (NTLM) password hash: MD4 of the UTF-16LE text.",
        args: &[OUT],
        input: Kind::Text,
        output: Kind::Any,
        run: Runner::Sync(|v, a| {
            let utf16: Vec<u8> = v.into_text()?.encode_utf16().flat_map(u16::to_le_bytes).collect();
            finish(md4::Md4::digest(utf16).to_vec(), a)
        }),
    },
];

fn hex(b: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(b)
}

fn finish(digest: Vec<u8>, a: &Args) -> Result<Value> {
    Ok(if a.str("output") == "bytes" { Value::Bytes(digest) } else { Value::Text(hex(&digest)) })
}

/// Run `$body` with `$D` bound to the digest type named by `$name`, or
/// evaluate `$other` for names that aren't RustCrypto digests.
macro_rules! with_digest {
    ($name:expr, $D:ident => $body:expr, $other:pat => $fallback:expr) => {
        match $name {
            "md4" => {
                type $D = md4::Md4;
                $body
            }
            "md5" => {
                type $D = Md5;
                $body
            }
            "sha1" => {
                type $D = Sha1;
                $body
            }
            "sha224" => {
                type $D = sha2::Sha224;
                $body
            }
            "sha256" => {
                type $D = Sha256;
                $body
            }
            "sha384" => {
                type $D = sha2::Sha384;
                $body
            }
            "sha512" => {
                type $D = Sha512;
                $body
            }
            "sha512-224" => {
                type $D = sha2::Sha512_224;
                $body
            }
            "sha512-256" => {
                type $D = sha2::Sha512_256;
                $body
            }
            "sha3-224" => {
                type $D = sha3::Sha3_224;
                $body
            }
            "sha3-256" => {
                type $D = sha3::Sha3_256;
                $body
            }
            "sha3-384" => {
                type $D = sha3::Sha3_384;
                $body
            }
            "sha3-512" => {
                type $D = sha3::Sha3_512;
                $body
            }
            "keccak-224" => {
                type $D = sha3::Keccak224;
                $body
            }
            "keccak-256" => {
                type $D = sha3::Keccak256;
                $body
            }
            "keccak-384" => {
                type $D = sha3::Keccak384;
                $body
            }
            "keccak-512" => {
                type $D = sha3::Keccak512;
                $body
            }
            "blake2b-256" => {
                type $D = blake2::Blake2b256;
                $body
            }
            "blake2b-512" => {
                type $D = blake2::Blake2b512;
                $body
            }
            "blake2s-256" => {
                type $D = blake2::Blake2s256;
                $body
            }
            "ripemd-160" => {
                type $D = ripemd::Ripemd160;
                $body
            }
            "whirlpool" => {
                type $D = whirlpool::Whirlpool;
                $body
            }
            "sm3" => {
                type $D = sm3::Sm3;
                $body
            }
            $other => $fallback,
        }
    };
}

fn digest(name: &str, b: &[u8]) -> Result<Vec<u8>> {
    with_digest!(name, D => Ok(D::digest(b).to_vec()), other => match other {
        "blake3" => Ok(blake3::hash(b).as_bytes().to_vec()),
        _ => Err(Error::Arg(format!("unknown hash algorithm {other:?}"))),
    })
}

fn shake(v: Value, a: &Args) -> Result<Value> {
    use shake::{ExtendableOutput, Update, XofReader};
    let len = match a.int("length") {
        n @ 1..=1_048_576 => n as usize,
        n => return Err(Error::Arg(format!("length must be between 1 and 1048576, not {n}"))),
    };
    let b = v.into_bytes();
    let mut out = vec![0u8; len];
    if a.str("variant") == "128" {
        let mut h = shake::Shake128::default();
        h.update(&b);
        h.finalize_xof().read(&mut out);
    } else {
        let mut h = shake::Shake256::default();
        h.update(&b);
        h.finalize_xof().read(&mut out);
    }
    finish(out, a)
}

fn hmac(v: Value, a: &Args) -> Result<Value> {
    use hmac::{KeyInit, Mac, SimpleHmac};
    let key = match a.str("key_format") {
        "hex" => data_encoding::HEXLOWER_PERMISSIVE
            .decode(a.str("key").replace([' ', ':'], "").as_bytes())
            .map_err(|e| Error::Arg(format!("invalid hex key: {e}")))?,
        _ => a.str("key").as_bytes().to_vec(),
    };
    let b = v.into_bytes();
    let tag = with_digest!(a.str("algorithm"), D => {
        let mut mac = <SimpleHmac<D> as KeyInit>::new_from_slice(&key).expect("HMAC takes keys of any length");
        mac.update(&b);
        mac.finalize().into_bytes().to_vec()
    }, other => return Err(Error::Arg(format!("unsupported HMAC algorithm {other:?}"))));
    finish(tag, a)
}

/// Fletcher checksum over little-endian words of `W` bytes (the last word
/// zero-padded), as described on Wikipedia.
fn fletcher<const W: usize>(b: &[u8]) -> u64 {
    let modulus: u64 = (1 << (8 * W)) - 1;
    let (mut lo, mut hi) = (0u64, 0u64);
    for chunk in b.chunks(W) {
        let mut word = [0u8; 8];
        word[..chunk.len()].copy_from_slice(chunk);
        lo = (lo + u64::from_le_bytes(word)) % modulus;
        hi = (hi + lo) % modulus;
    }
    hi << (8 * W) | lo
}

fn checksum(v: Value, a: &Args) -> Result<Value> {
    use crc::{Algorithm, Crc};
    fn crc16(alg: &'static Algorithm<u16>, b: &[u8]) -> u64 {
        Crc::<u16>::new(alg).checksum(b) as u64
    }
    let b = v.into_bytes();
    // The checksum and its width in bytes.
    let (n, width): (u64, usize) = match a.str("algorithm") {
        "adler32" => (adler2::adler32_slice(&b) as u64, 4),
        "fletcher16" => (fletcher::<1>(&b), 2),
        "fletcher32" => (fletcher::<2>(&b), 4),
        "fletcher64" => (fletcher::<4>(&b), 8),
        "crc8" => (Crc::<u8>::new(&crc::CRC_8_SMBUS).checksum(&b) as u64, 1),
        "crc16" => (crc16(&crc::CRC_16_ARC, &b), 2),
        "crc16-ccitt" => (crc16(&crc::CRC_16_IBM_3740, &b), 2),
        "crc16-xmodem" => (crc16(&crc::CRC_16_XMODEM, &b), 2),
        "crc16-kermit" => (crc16(&crc::CRC_16_KERMIT, &b), 2),
        "crc16-modbus" => (crc16(&crc::CRC_16_MODBUS, &b), 2),
        "crc32" => (crc32fast::hash(&b) as u64, 4),
        "crc32c" => (Crc::<u32>::new(&crc::CRC_32_ISCSI).checksum(&b) as u64, 4),
        "crc64-xz" => (Crc::<u64>::new(&crc::CRC_64_XZ).checksum(&b), 8),
        "crc64-ecma" => (Crc::<u64>::new(&crc::CRC_64_ECMA_182).checksum(&b), 8),
        other => return Err(Error::Arg(format!("unknown checksum {other:?}"))),
    };
    let bytes = n.to_be_bytes()[8 - width..].to_vec();
    Ok(match a.str("output") {
        // Wider than i64 can hold: keep 64-bit results as text.
        "int" => i64::try_from(n).map(Value::Int).unwrap_or_else(|_| Value::Text(n.to_string())),
        "bytes" => Value::Bytes(bytes),
        _ => Value::Text(hex(&bytes)),
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_util::op;
    use crate::Value;

    fn arg(name: &'static str, v: &str) -> (&'static str, Value) {
        (name, Value::from(v))
    }

    #[test]
    fn vectors() {
        assert_eq!(op("md5", "abc", &[]), Value::from("900150983cd24fb0d6963f7d28e17f72"));
        assert_eq!(op("sha1", "abc", &[]), Value::from("a9993e364706816aba3e25717850c26c9cd0d89d"));
        assert_eq!(
            op("sha256", "abc", &[]),
            Value::from("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(op("crc32", "123456789", &[]), Value::from("cbf43926"));
        assert_eq!(op("crc32", "123456789", &[("output", "bytes".into())]), Value::Bytes(vec![0xcb, 0xf4, 0x39, 0x26]));
    }

    #[test]
    fn algorithms() {
        let h = |alg: &str, input: &str| op("hash", input, &[arg("algorithm", alg)]);
        // md4: RFC 1320 / openssl; keccak, blake3: published vectors; the
        // rest from Python's hashlib.
        assert_eq!(h("md4", "abc"), Value::from("a448017aaf21d8525fc10ae87aa6729d"));
        assert_eq!(
            h("sha3-256", "abc"),
            Value::from("3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532")
        );
        assert_eq!(
            h("keccak-256", ""),
            Value::from("c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470")
        );
        assert_eq!(h("blake3", ""), Value::from("af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"));
        assert_eq!(h("blake3", "abc"), Value::from("6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"));
        assert_eq!(h("ripemd-160", "abc"), Value::from("8eb208f7e05d987a9b044a8e98c6b087f15a0bfc"));
        assert_eq!(
            h("blake2s-256", "abc"),
            Value::from("508c5e8c327c14e2e1a72ba34eeb452f37458b209ed63a294d999b4c86675982")
        );
        assert_eq!(h("sm3", "abc"), Value::from("66c7f0f462eeedd9d1f2d46bdc10e4e24167c4875cf2f7a2297da02b8f4ba8e0"));
        assert_eq!(
            h("whirlpool", ""),
            Value::from(
                "19fa61d75522a4669b44e39c1d2e1726c530232130d407f89afee0964997f7a73e83be698b288febcf88e3e03c4f0757ea8964e59b63d93708b138cc42a66eb3"
            )
        );
        let Value::Map(all) = op("all_hashes", "abc", &[]) else { panic!() };
        assert_eq!(all.len(), super::HASHES.len());
        assert_eq!(all["sha256"], op("sha256", "abc", &[]));
    }

    #[test]
    fn keyed_and_xof() {
        // RFC 4231 test case 2.
        assert_eq!(
            op("hmac", "what do ya want for nothing?", &[arg("key", "Jefe")]),
            Value::from("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843")
        );
        assert_eq!(
            op(
                "hmac",
                "what do ya want for nothing?",
                &[arg("key", "4a 65 66 65"), arg("key_format", "hex"), arg("algorithm", "md5")]
            ),
            Value::from("750c783e6ab0b503eaa86e310a5db738")
        );
        // FIPS 202 examples (empty input).
        assert_eq!(
            op("shake", "", &[arg("variant", "128")]),
            Value::from("7f9c2ba4e88f827d616045507605853ed73b8093f6efbc88eb1a6eacfa66ef26")
        );
        assert_eq!(op("shake", "", &[("length", 4i64.into())]), Value::from("46b9dd2b"));
        assert_eq!(op("ntlm", "password", &[]), Value::from("8846f7eaee8fb117ad06bdd830b7586c"));
    }

    #[test]
    fn checksums() {
        let c = |alg: &str, input: &str| op("checksum", input, &[arg("algorithm", alg)]);
        // Catalogue check values for "123456789".
        for (alg, want) in [
            ("crc8", "f4"),
            ("crc16", "bb3d"),
            ("crc16-ccitt", "29b1"),
            ("crc16-xmodem", "31c3"),
            ("crc16-kermit", "2189"),
            ("crc16-modbus", "4b37"),
            ("crc32", "cbf43926"),
            ("crc32c", "e3069283"),
            ("crc64-xz", "995dc9bbdf1939fa"),
            ("crc64-ecma", "6c40df5f0b497347"),
        ] {
            assert_eq!(c(alg, "123456789"), Value::from(want), "{alg}");
        }
        assert_eq!(c("adler32", "Wikipedia"), Value::from("11e60398"));
        // Wikipedia's Fletcher examples.
        assert_eq!(c("fletcher16", "abcde"), Value::from("c8f0"));
        assert_eq!(c("fletcher32", "abcde"), Value::from("f04fc729"));
        assert_eq!(c("fletcher64", "abcde"), Value::from("c8c6c527646362c6"));
        assert_eq!(
            op("checksum", "Wikipedia", &[arg("algorithm", "adler32"), arg("output", "int")]),
            Value::Int(0x11E60398)
        );
        assert_eq!(
            op("checksum", "123456789", &[arg("algorithm", "crc64-xz"), arg("output", "int")]),
            Value::from("11051210869376104954")
        );
    }
}
