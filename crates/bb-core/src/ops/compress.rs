use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::{DeflateDecoder, MultiGzDecoder, ZlibDecoder};
use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};

use super::prelude::*;

const LEVEL: ArgSpec = ArgSpec::int("level", 6, "Compression level 0-9");

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "gzip",
        category: Category::Compression,
        description: "Gzip-compress bytes.",
        args: &[LEVEL],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| compress(GzEncoder::new(Vec::new(), level(a)), v)),
    },
    OpDef {
        name: "gunzip",
        category: Category::Compression,
        description: "Decompress gzip data (supports multiple members).",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| decompress(MultiGzDecoder::new(&v.into_bytes()[..]))),
    },
    OpDef {
        name: "zlib_deflate",
        category: Category::Compression,
        description: "Compress with zlib framing.",
        args: &[LEVEL],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| compress(ZlibEncoder::new(Vec::new(), level(a)), v)),
    },
    OpDef {
        name: "zlib_inflate",
        category: Category::Compression,
        description: "Decompress zlib-framed data.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| decompress(ZlibDecoder::new(&v.into_bytes()[..]))),
    },
    OpDef {
        name: "raw_deflate",
        category: Category::Compression,
        description: "Compress with raw DEFLATE (no header).",
        args: &[LEVEL],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| compress(DeflateEncoder::new(Vec::new(), level(a)), v)),
    },
    OpDef {
        name: "raw_inflate",
        category: Category::Compression,
        description: "Decompress raw DEFLATE data (no header).",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| decompress(DeflateDecoder::new(&v.into_bytes()[..]))),
    },
];

fn level(a: &Args) -> Compression {
    Compression::new(a.int("level").clamp(0, 9) as u32)
}

trait Finish: Write {
    fn done(self) -> std::io::Result<Vec<u8>>;
}
impl Finish for GzEncoder<Vec<u8>> {
    fn done(self) -> std::io::Result<Vec<u8>> {
        self.finish()
    }
}
impl Finish for ZlibEncoder<Vec<u8>> {
    fn done(self) -> std::io::Result<Vec<u8>> {
        self.finish()
    }
}
impl Finish for DeflateEncoder<Vec<u8>> {
    fn done(self) -> std::io::Result<Vec<u8>> {
        self.finish()
    }
}

fn compress(mut enc: impl Finish, v: Value) -> Result<Value> {
    enc.write_all(&v.into_bytes()).map_err(Error::op)?;
    enc.done().map(Value::Bytes).map_err(Error::op)
}

fn decompress(mut dec: impl Read) -> Result<Value> {
    let mut out = Vec::new();
    dec.read_to_end(&mut out).map_err(|e| Error::op(format!("decompression failed: {e}")))?;
    Ok(Value::Bytes(out))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use crate::Value;

    #[test]
    fn roundtrip() {
        for (c, d) in [("gzip", "gunzip"), ("zlib_deflate", "zlib_inflate"), ("raw_deflate", "raw_inflate")] {
            let z = op(c, "hello hello hello", &[]);
            assert_eq!(op(d, z, &[]), Value::Bytes(b"hello hello hello".to_vec()));
        }
        assert!(try_op("gunzip", "not gzip", &[]).is_err());
    }
}
