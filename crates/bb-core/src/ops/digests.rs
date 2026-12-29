//! The one table from hash names to digest implementations, shared by
//! `hash`, `hmac`, the JWT ops and RSA/ECDSA, so they offer the same set
//! under the same names.

use super::prelude::*;

/// Every hash `hash` and `all_hashes` offer.
pub(super) const HASHES: &[&str] = &[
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

/// Hashes for HMAC: all but BLAKE3, which has its own keyed mode.
pub(super) const HMAC_HASHES: &[&str] = &[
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

/// Hashes for RSA and ECDSA: the standard ones with an OID (which PKCS#1
/// v1.5 signatures need), as listed in `with_signature_digest!`.
pub(super) const SIGNATURE_HASHES: &[&str] = &[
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
];

/// `SIGNATURE_HASHES` plus `auto` (the curve's own hash), for ECDSA.
pub(super) const ECDSA_HASHES: &[&str] = &[
    "auto",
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
];

/// Run `$body` with `$D` bound to the digest named by `$name`, for the names
/// in `SIGNATURE_HASHES`; evaluate `$fallback` for any other name.
macro_rules! with_signature_digest {
    ($name:expr, $D:ident => $body:expr, $other:pat => $fallback:expr) => {
        match $name {
            "sha1" => {
                type $D = sha1::Sha1;
                $body
            }
            "sha224" => {
                type $D = sha2::Sha224;
                $body
            }
            "sha256" => {
                type $D = sha2::Sha256;
                $body
            }
            "sha384" => {
                type $D = sha2::Sha384;
                $body
            }
            "sha512" => {
                type $D = sha2::Sha512;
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
            $other => $fallback,
        }
    };
}

/// Like `with_signature_digest!`, for every RustCrypto digest in `HASHES`
/// (all but BLAKE3).
macro_rules! with_digest {
    ($name:expr, $D:ident => $body:expr, $other:pat => $fallback:expr) => {
        match $name {
            "md4" => {
                type $D = md4::Md4;
                $body
            }
            "md5" => {
                type $D = md5::Md5;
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
            name => $crate::ops::digests::with_signature_digest!(name, $D => $body, $other => $fallback),
        }
    };
}

pub(crate) use {with_digest, with_signature_digest};

/// The digest of `data` with the hash called `name` (any of `HASHES`).
pub(super) fn digest(name: &str, data: &[u8]) -> Result<Vec<u8>> {
    use sha2::Digest;
    with_digest!(name, D => Ok(D::digest(data).to_vec()), other => match other {
        "blake3" => Ok(blake3::hash(data).as_bytes().to_vec()),
        _ => Err(Error::Arg(format!("unknown hash algorithm {other:?}"))),
    })
}

/// HMAC (RFC 2104) of `data` under `key` with the hash called `name` (any of
/// `HMAC_HASHES`).
pub(super) fn hmac(name: &str, key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    use hmac::{KeyInit, Mac, SimpleHmac};
    with_digest!(name, D => {
        let mut mac = <SimpleHmac<D> as KeyInit>::new_from_slice(key).expect("HMAC takes keys of any length");
        mac.update(data);
        Ok(mac.finalize().into_bytes().to_vec())
    }, other => Err(Error::Arg(format!("unsupported HMAC algorithm {other:?}"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_agree_with_the_table() {
        for name in HASHES {
            assert!(digest(name, b"").is_ok(), "{name}");
        }
        for name in HMAC_HASHES {
            assert!(hmac(name, b"k", b"").is_ok(), "{name}");
        }
        assert_eq!(HMAC_HASHES.len(), HASHES.len() - 1);
        for name in SIGNATURE_HASHES {
            assert!(
                with_signature_digest!(*name, D => { let _ = std::marker::PhantomData::<D>; true }, _ => false),
                "{name}"
            );
            assert!(HASHES.contains(name));
        }
        assert_eq!(&ECDSA_HASHES[1..], SIGNATURE_HASHES);
    }
}
