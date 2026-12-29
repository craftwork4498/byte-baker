use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::{DeflateDecoder, MultiGzDecoder, ZlibDecoder};
use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};

use super::prelude::*;

const LEVEL: ArgSpec = ArgSpec::int("level", 6, "Compression level 0-9");
const BZ_LEVEL: ArgSpec = ArgSpec::int("level", 9, "Compression level 1-9 (the block size, in 100 KB)");

/// The most memory an LZMA or xz decoder may take, so a header that asks for
/// a 4 GiB dictionary fails instead of allocating it. `xz -9` needs 65 MiB.
pub(super) const LZMA_MEM_LIMIT_KB: u32 = 256 << 10;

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
    OpDef {
        name: "bzip2",
        category: Category::Compression,
        description: "Compress bytes with bzip2, as the `bzip2` command does (a .bz2 file). The level sets the \
                      block size (1-9, in 100 KB); 9 is the default, as for `bzip2`. `bunzip2` is the reverse.",
        args: &[BZ_LEVEL],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| {
            let level = bzip2::Compression::new(a.int("level").clamp(1, 9) as u32);
            compress(bzip2::write::BzEncoder::new(Vec::new(), level), v)
        }),
    },
    OpDef {
        name: "bunzip2",
        category: Category::Compression,
        description: "Decompress bzip2 data (a .bz2 file), including files of several streams as `pbzip2` \
                      writes. Also known as bzip2 decompress or bzcat.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| decompress(bzip2::read::MultiBzDecoder::new(&v.into_bytes()[..]))),
    },
    OpDef {
        name: "xz",
        category: Category::Compression,
        description: "Compress bytes into the .xz format (LZMA2, with a CRC-64 check), as the `xz` command does at \
                      the same level (0-9, default 6). `unxz` is the reverse; `lzma` writes the older .lzma \
                      format.",
        args: &[LEVEL],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(xz),
    },
    OpDef {
        name: "unxz",
        category: Category::Compression,
        description: "Decompress .xz data (LZMA2), including files of several streams, checking the CRC-32, \
                      CRC-64 or SHA-256 check they carry. Also known as xz decompress or xzcat. Files whose \
                      dictionary needs more than 256 MiB are refused.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| {
            let b = v.into_bytes();
            decompress(lzma_rust2::XzReader::new_mem_limit(&b[..], true, LZMA_MEM_LIMIT_KB))
        }),
    },
    OpDef {
        name: "lzma",
        category: Category::Compression,
        description: "Compress bytes into the legacy .lzma format (LZMA \"alone\": a 13-byte header with the \
                      properties, dictionary size and length), as `xz --format=lzma` or `lzma` does, at level \
                      0-9 (default 6). `unlzma` is the reverse; prefer `xz` for new files.",
        args: &[LEVEL],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(lzma),
    },
    OpDef {
        name: "unlzma",
        category: Category::Compression,
        description: "Decompress the legacy .lzma format (LZMA \"alone\"), as `unlzma` or `xz --format=lzma -d` \
                      does; the length in the header may be known or unknown (-1, with an end marker). Also \
                      known as LZMA decompress. Files whose dictionary needs more than 256 MiB are refused.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| {
            let b = v.into_bytes();
            let r = lzma_rust2::LzmaReader::new_mem_limit(&b[..], LZMA_MEM_LIMIT_KB, None)
                .map_err(|e| Error::op(format!("decompression failed: {e}")))?;
            decompress(r)
        }),
    },
    OpDef {
        name: "lz4",
        category: Category::Compression,
        description: "Compress bytes into the LZ4 frame format, as the `lz4` command writes (a .lz4 file), with \
                      a checksum of the content. LZ4 is very fast and compresses less than gzip; there are no \
                      levels. `unlz4` is the reverse.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| {
            let mut info = lz4_flex::frame::FrameInfo::new();
            info.content_checksum = true;
            compress(lz4_flex::frame::FrameEncoder::with_frame_info(info, Vec::new()), v)
        }),
    },
    OpDef {
        name: "unlz4",
        category: Category::Compression,
        description: "Decompress LZ4 frames (a .lz4 file, as the `lz4` command writes), checking any checksums; \
                      several frames one after another (and skippable frames) are read as `lz4 -d` does. \
                      Raw LZ4 blocks without a frame aren't supported. Also known as LZ4 decompress.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| unlz4(&v.into_bytes()).map(Value::Bytes)),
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

impl Finish for bzip2::write::BzEncoder<Vec<u8>> {
    fn done(self) -> std::io::Result<Vec<u8>> {
        self.finish()
    }
}
impl Finish for lz4_flex::frame::FrameEncoder<Vec<u8>> {
    fn done(self) -> std::io::Result<Vec<u8>> {
        self.finish().map_err(std::io::Error::other)
    }
}

fn xz(v: Value, a: &Args) -> Result<Value> {
    let options = lzma_rust2::XzOptions::with_preset(a.int("level").clamp(0, 9) as u32);
    let mut w = lzma_rust2::XzWriter::new(Vec::new(), options).map_err(Error::op)?;
    w.write_all(&v.into_bytes()).map_err(Error::op)?;
    w.finish().map(Value::Bytes).map_err(Error::op)
}

fn lzma(v: Value, a: &Args) -> Result<Value> {
    let b = v.into_bytes();
    let options = lzma_rust2::LzmaOptions::with_preset(a.int("level").clamp(0, 9) as u32);
    let mut w =
        lzma_rust2::LzmaWriter::new_use_header(Vec::new(), &options, Some(b.len() as u64)).map_err(Error::op)?;
    w.write_all(&b).map_err(Error::op)?;
    w.finish().map(Value::Bytes).map_err(Error::op)
}

/// Every LZ4 frame in `b`, one after another. The decoder reads exactly
/// one frame, so a fresh one starts where it stopped.
fn unlz4(b: &[u8]) -> Result<Vec<u8>> {
    let mut rest = b;
    let mut out = Vec::new();
    while !rest.is_empty() {
        // Skippable frames (magic 0x184D2A50 to 0x184D2A5F, then a length).
        if let [m0, m1, m2, m3, l0, l1, l2, l3, ..] = *rest
            && (0x184D_2A50..=0x184D_2A5F).contains(&u32::from_le_bytes([m0, m1, m2, m3]))
        {
            let len = u32::from_le_bytes([l0, l1, l2, l3]) as usize;
            rest =
                rest.get(8 + len..).ok_or_else(|| Error::op("decompression failed: a skippable frame is cut off"))?;
            continue;
        }
        let before = rest.len();
        lz4_flex::frame::FrameDecoder::new(&mut rest)
            .read_to_end(&mut out)
            .map_err(|e| Error::op(format!("decompression failed: {e}")))?;
        if rest.len() == before {
            break;
        }
    }
    Ok(out)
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

    // Made by bzip2, xz and python-lz4; see testdata/compress/README.md.
    #[test]
    fn reads_what_the_tools_wrote() {
        let nums: String = (1..=300).map(|i| format!("{i}\n")).collect();
        for (d, data) in [
            ("bunzip2", &include_bytes!("testdata/compress/nums.bz2")[..]),
            ("unxz", include_bytes!("testdata/compress/nums.xz")),
            ("unlzma", include_bytes!("testdata/compress/nums.lzma")),
            ("unlz4", include_bytes!("testdata/compress/nums.lz4")),
        ] {
            assert_eq!(op(d, data.to_vec(), &[]), Value::Bytes(nums.clone().into_bytes()), "{d}");
        }
        // A header that asks for a 4 GiB dictionary is refused, not allocated.
        let mut huge = include_bytes!("testdata/compress/nums.lzma").to_vec();
        huge[1..5].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(try_op("unlzma", huge, &[]).is_err());
    }

    #[test]
    fn roundtrip() {
        for (c, d) in [
            ("gzip", "gunzip"),
            ("zlib_deflate", "zlib_inflate"),
            ("raw_deflate", "raw_inflate"),
            ("bzip2", "bunzip2"),
            ("xz", "unxz"),
            ("lzma", "unlzma"),
            ("lz4", "unlz4"),
        ] {
            let z = op(c, "hello hello hello", &[]);
            assert_eq!(op(d, z, &[]), Value::Bytes(b"hello hello hello".to_vec()));
        }
        for d in ["gunzip", "bunzip2", "unxz", "unlzma", "unlz4"] {
            assert!(try_op(d, "not compressed data", &[]).is_err(), "{d}");
        }
    }
}
