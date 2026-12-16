use md5::Md5;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

use super::prelude::*;

const OUT: ArgSpec = ArgSpec::choice("output", &["hex", "bytes"], "hex", "Hex text or raw digest bytes");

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
];

fn finish(digest: Vec<u8>, a: &Args) -> Result<Value> {
    Ok(if a.str("output") == "bytes" {
        Value::Bytes(digest)
    } else {
        Value::Text(data_encoding::HEXLOWER.encode(&digest))
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_util::op;
    use crate::Value;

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
}
