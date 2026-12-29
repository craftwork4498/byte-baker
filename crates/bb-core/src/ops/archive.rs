//! Archives as lists of entries: zip and tar, read and written.
//!
//! Hand-written on `flate2` and `crc32fast`. Both formats give the same entry
//! maps (see [`Entry`]), so a recipe can turn one into the other.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use jiff::{Timestamp, civil::DateTime, tz::TimeZone};

use super::prelude::*;

const MAX_MB: ArgSpec =
    ArgSpec::int("max_mb", 1024, "Fail if the unpacked files take more than this many MiB in total (zip bombs)");

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "unzip",
        category: Category::Compression,
        description: "Unpack a zip archive (also .jar, .docx, .apk, …) into a list with a map per entry: name, type \
            (file, dir or symlink), data (bytes), size, modified (local time, or UTC with a Z if the archive has it), \
            mode (Unix permissions such as 0644, if stored) and link (a symlink's target). An entry that can't be \
            unpacked (encrypted, damaged, or compressed with a method other than store, deflate, bzip2, LZMA or xz) has \
            error instead of data, and the others still unpack. Handles zip64, self-extracting archives and old DOS names. Names are given as \
            stored, so they may contain ../ or start with /. Example: unzip | filter (get(\"name\") | \
            ends_with(\".xml\")) | map { get(\"data\") }.",
        args: &[MAX_MB],
        input: Kind::Bytes,
        output: Kind::List,
        run: Runner::Sync(|v, a| to_list(unzip(&v.into_bytes(), limit(a)?)?)),
    },
    OpDef {
        name: "zip",
        category: Category::Compression,
        description: "Pack a list of entries into a zip archive, compressed with deflate. Each entry is a map with \
            name and data (text or bytes), and optionally modified (such as 2026-12-21T10:00:00, or with a Z for \
            UTC), mode (such as 0755), type (file, dir or symlink) and link: the maps unzip and untar give. Without \
            modified the date is 1980-01-01, so the same entries always give the same archive. A name ending in / is \
            a directory.",
        args: &[ArgSpec::int("level", 6, "Compression level 0-9 (0 stores files as they are)")],
        input: Kind::List,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| zip(entries(v)?, a.int("level").clamp(0, 9) as u32).map(Value::Bytes)),
    },
    OpDef {
        name: "untar",
        category: Category::Compression,
        description: "Unpack a tar archive into a list with a map per entry: name, type (file, dir, symlink, hardlink \
            or other), data (bytes, for files), size, modified (UTC), mode (Unix permissions such as 0644), and link \
            (what a link points to). Reads the ustar, GNU and pax formats, with long names. For .tar.gz or .tgz, use \
            gunzip | untar (bunzip2, unxz or unlz4 for .tar.bz2, .tar.xz and .tar.lz4). A sparse file has error instead of data. Names are given as stored, so they may contain \
            ../ or start with /.",
        args: &[],
        input: Kind::Bytes,
        output: Kind::List,
        run: Runner::Sync(|v, _| to_list(untar(&v.into_bytes())?)),
    },
    OpDef {
        name: "tar",
        category: Category::Compression,
        description: "Pack a list of entries into a tar archive (ustar, with pax headers for long or non-ASCII names). \
            Entries are maps as for zip: name and data, and optionally modified, mode, type (file, dir, symlink or \
            hardlink) and link. Files belong to user and group 0, and without modified the date is 1970-01-01. For a \
            .tar.gz, use tar | gzip.",
        args: &[],
        input: Kind::List,
        output: Kind::Bytes,
        run: Runner::Sync(|v, _| tar(entries(v)?).map(Value::Bytes)),
    },
];

fn limit(a: &Args) -> Result<u64> {
    let mb = u64::try_from(a.int("max_mb")).map_err(|_| Error::Arg("max_mb can't be negative".into()))?;
    Ok(mb.saturating_mul(1 << 20))
}

/// An archive entry, as the ops' maps describe it.
#[derive(Debug, Default)]
struct Entry {
    name: String,
    kind: &'static str,
    data: Option<Vec<u8>>,
    size: u64,
    modified: Option<String>,
    mode: Option<u32>,
    link: Option<String>,
    error: Option<String>,
}

const KINDS: [&str; 5] = ["file", "dir", "symlink", "hardlink", "other"];

fn to_list(entries: Vec<Entry>) -> Result<Value> {
    Ok(Value::List(entries.into_iter().map(Entry::into_value).collect()))
}

impl Entry {
    fn into_value(self) -> Value {
        let mut m = BTreeMap::new();
        let mut put = |k: &str, v: Option<Value>| {
            if let Some(v) = v {
                m.insert(k.to_string(), v);
            }
        };
        put("name", Some(Value::Text(self.name)));
        put("type", Some(Value::Text(self.kind.into())));
        put("size", Some(Value::Int(i64::try_from(self.size).unwrap_or(i64::MAX))));
        put("data", self.data.map(Value::Bytes));
        put("modified", self.modified.map(Value::Text));
        put("mode", self.mode.map(|m| Value::Text(format!("{m:04o}"))));
        put("link", self.link.map(Value::Text));
        put("error", self.error.map(Value::Text));
        Value::Map(m)
    }

    fn from_value(v: Value) -> Result<Entry> {
        let mut m = v.into_map()?;
        let mut text = |k: &str| match m.remove(k) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v.into_text().map(Some),
        };
        let name = text("name")?.filter(|n| !n.is_empty()).ok_or_else(|| Error::op("no name"))?;
        let link = text("link")?;
        let kind = match text("type")? {
            Some(k) => *KINDS
                .iter()
                .find(|x| **x == k)
                .ok_or_else(|| Error::op(format!("unknown type {k:?} (expected file, dir, symlink or hardlink)")))?,
            None if name.ends_with('/') => "dir",
            None => "file",
        };
        let modified = text("modified")?;
        let mode = text("mode")?
            .map(|s| u32::from_str_radix(&s, 8).ok().filter(|m| *m <= 0o7777).ok_or(s))
            .transpose()
            .map_err(|s| Error::op(format!("bad mode {s:?} (expected octal, such as 0644)")))?;
        let error = text("error")?;
        let data = m.remove("data").map(Value::into_bytes);
        if kind == "file" && data.is_none() {
            return Err(Error::op(match error {
                Some(e) => format!("no data ({e})"),
                None => "no data".into(),
            }));
        }
        if matches!(kind, "symlink" | "hardlink") && link.is_none() {
            return Err(Error::op(format!("a {kind} needs a link (its target)")));
        }
        let data = if kind == "file" { data } else { None };
        Ok(Entry { size: data.as_ref().map_or(0, |d| d.len() as u64), name, kind, data, modified, mode, link, error })
    }

    fn permissions(&self) -> u32 {
        self.mode.unwrap_or(match self.kind {
            "dir" => 0o755,
            "symlink" => 0o777,
            _ => 0o644,
        })
    }

    /// The name, with the trailing slash archives give directories.
    fn stored_name(&self) -> String {
        if self.kind == "dir" && !self.name.ends_with('/') { format!("{}/", self.name) } else { self.name.clone() }
    }
}

fn entries(v: Value) -> Result<Vec<Entry>> {
    v.into_list()?
        .into_iter()
        .enumerate()
        .map(|(i, v)| Entry::from_value(v).map_err(|e| Error::op(format!("entry {i}: {e}"))))
        .collect()
}

/// `modified` as Unix seconds if it names an instant, and as a civil time.
fn parse_modified(s: &str) -> Result<(Option<i64>, DateTime)> {
    if let Ok(ts) = s.parse::<Timestamp>() {
        return Ok((Some(ts.as_second()), TimeZone::UTC.to_datetime(ts)));
    }
    s.parse::<DateTime>()
        .map(|dt| (None, dt))
        .map_err(|_| Error::op(format!("bad modified {s:?} (expected a date and time such as 2026-12-21T10:00:00)")))
}

fn utc(seconds: i64) -> Option<String> {
    Timestamp::from_second(seconds).ok().map(|t| t.to_string())
}

/// `len` bytes at `at`, if they're all there.
fn slice(b: &[u8], at: u64, len: u64) -> Option<&[u8]> {
    let start = usize::try_from(at).ok()?;
    b.get(start..start.checked_add(usize::try_from(len).ok()?)?)
}

fn le(b: &[u8], at: usize, n: usize) -> u64 {
    b[at..at + n].iter().rev().fold(0, |acc, &x| acc << 8 | u64::from(x))
}

// ---------- zip ----------

const UTF8_NAME: u64 = 1 << 11;
const ENCRYPTED: u64 = 1;
const S_IFMT: u32 = 0o170000;
const S_IFLNK: u32 = 0o120000;
const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;

/// Code page 437, for names from before zip had UTF-8: 0x80 to 0xff.
const CP437: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";

fn zip_name(raw: &[u8]) -> String {
    match std::str::from_utf8(raw) {
        // Plenty of tools write UTF-8 without setting the flag that says so.
        Ok(s) => s.to_string(),
        Err(_) => raw
            .iter()
            .map(|&b| if b < 0x80 { b as char } else { CP437.chars().nth(usize::from(b) - 0x80).unwrap_or('\u{fffd}') })
            .collect(),
    }
}

fn unzip(b: &[u8], limit: u64) -> Result<Vec<Entry>> {
    let damaged = || Error::op("damaged zip archive: the list of files is cut off");
    // The end record is last, before a comment of up to 64 KiB.
    let from = b.len().saturating_sub(22 + 0xffff);
    let end = (from..b.len().saturating_sub(21))
        .rev()
        .find(|&i| b[i..].starts_with(b"PK\x05\x06") && i + 22 + le(b, i + 20, 2) as usize <= b.len())
        .ok_or_else(|| {
            Error::op(if b.starts_with(b"PK\x03\x04") {
                "damaged zip archive: the end is missing"
            } else {
                "not a zip archive"
            })
        })?;
    let (mut size, mut offset) = (le(b, end + 12, 4), le(b, end + 16, 4));
    let mut dir_end = end as u64;
    // zip64: a locator just before the end record points to a bigger one.
    if end >= 20 && b[end - 20..].starts_with(b"PK\x06\x07") {
        // Data before the archive shifts the recorded position; the record
        // is normally right before its locator, so look there too.
        let at = [le(b, end - 12, 8), (end as u64 - 20).saturating_sub(56)];
        let (pos, rec) = at
            .into_iter()
            .find_map(|p| slice(b, p, 56).filter(|r| r.starts_with(b"PK\x06\x06")).map(|r| (p, r)))
            .ok_or_else(damaged)?;
        (size, offset) = (le(rec, 40, 8), le(rec, 48, 8));
        dir_end = pos;
    }
    // Self-extracting archives have a program in front, so real positions are
    // later than recorded ones by its length.
    let dir_start = dir_end.checked_sub(size).ok_or_else(damaged)?;
    let shift = dir_start.checked_sub(offset).ok_or_else(damaged)?;

    let mut dir = slice(b, dir_start, size).ok_or_else(damaged)?;
    let mut left = limit;
    let mut out = vec![];
    while dir.starts_with(b"PK\x01\x02") {
        let head = dir.get(..46).ok_or_else(damaged)?;
        let (n, x, c) = (le(head, 28, 2), le(head, 30, 2), le(head, 32, 2));
        let name = slice(dir, 46, n).ok_or_else(damaged)?;
        let extra = slice(dir, 46 + n, x).ok_or_else(damaged)?;
        out.push(zip_entry(b, head, name, extra, shift, &mut left, limit)?);
        dir = dir.get((46 + n + x + c) as usize..).ok_or_else(damaged)?;
    }
    Ok(out)
}

/// Read one entry, given its record in the central directory.
fn zip_entry(
    b: &[u8],
    head: &[u8],
    name: &[u8],
    extra: &[u8],
    shift: u64,
    left: &mut u64,
    limit: u64,
) -> Result<Entry> {
    let (flags, method, crc) = (le(head, 8, 2), le(head, 10, 2), le(head, 16, 4) as u32);
    let (mut packed, mut size, mut offset) = (le(head, 20, 4), le(head, 24, 4), le(head, 42, 4));
    let mut modified = dos_time(le(head, 12, 2), le(head, 14, 2)).map(|t| t.to_string());
    let mut rest = extra;
    while rest.len() >= 4 {
        let (id, len) = (le(rest, 0, 2), le(rest, 2, 2) as usize);
        let Some(field) = rest.get(4..4 + len) else { break };
        match id {
            // zip64: the values that didn't fit in 32 bits, in this order.
            1 => {
                let mut words = field.as_chunks::<8>().0.iter().map(|w| le(w, 0, 8));
                for v in [&mut size, &mut packed, &mut offset] {
                    if *v == 0xffff_ffff
                        && let Some(w) = words.next()
                    {
                        *v = w;
                    }
                }
            }
            // Unix time, in UTC.
            0x5455 if len >= 5 && field[0] & 1 != 0 => modified = utc(i64::from(le(field, 1, 4) as u32 as i32)),
            _ => {}
        }
        rest = &rest[4 + len..];
    }
    let name = zip_name(name);
    let unix = (le(head, 38, 4) >> 16) as u32;
    let kind = match unix & S_IFMT {
        S_IFLNK => "symlink",
        S_IFDIR => "dir",
        _ if name.ends_with('/') => "dir",
        _ => "file",
    };
    let mut e = Entry { name, kind, size, modified, mode: (unix != 0).then_some(unix & 0o7777), ..Default::default() };
    if kind == "dir" {
        return Ok(e);
    }
    // The file's own header repeats the name, with extra data of its own length.
    let data = shift.checked_add(offset).and_then(|at| {
        let h = slice(b, at, 30).filter(|h| h.starts_with(b"PK\x03\x04"))?;
        slice(b, at + 30 + le(h, 26, 2) + le(h, 28, 2), packed)
    });
    let unpacked = match data {
        _ if flags & ENCRYPTED != 0 => Err("encrypted".to_string()),
        None => Err("damaged: its data is missing".into()),
        Some(d) => inflate(d, method, flags, size, *left).map_err(|e| e.to_string()),
    };
    match unpacked {
        Ok(d) if d.len() as u64 > *left => {
            return Err(Error::op(format!("the files take more than {} MiB unpacked (see max_mb)", limit >> 20)));
        }
        Ok(d) => {
            *left -= d.len() as u64;
            let mut hash = crc32fast::Hasher::new();
            hash.update(&d);
            if hash.finalize() != crc {
                e.error = Some("damaged: the checksum doesn't match".into());
            } else if kind == "symlink" {
                e.link = Some(zip_name(&d));
            } else {
                e.data = Some(d);
            }
        }
        Err(msg) => e.error = Some(msg),
    }
    Ok(e)
}

/// Flag bit 1 on an LZMA entry: the data ends with an end marker, so its
/// size isn't needed.
const LZMA_EOS: u64 = 2;

/// Unpack one entry of `size` bytes, giving up after `limit` + 1 bytes.
fn inflate(d: &[u8], method: u64, flags: u64, size: u64, limit: u64) -> Result<Vec<u8>> {
    let mut out = vec![];
    let damaged = |e: std::io::Error| Error::op(format!("damaged: {e}"));
    let mut read = |r: &mut dyn Read| r.take(limit.saturating_add(1)).read_to_end(&mut out).map_err(damaged);
    match method {
        0 if d.len() as u64 > limit => out.resize(limit as usize + 1, 0),
        0 => out.extend_from_slice(d),
        8 => {
            read(&mut flate2::read::DeflateDecoder::new(d))?;
        }
        12 => {
            read(&mut bzip2::read::BzDecoder::new(d))?;
        }
        14 => {
            // A 2-byte version, the length of the properties (5), then the
            // properties byte and dictionary size, as in a .lzma header.
            let props_len = d.get(2..4).map_or(0, |l| u16::from_le_bytes([l[0], l[1]]) as usize);
            let (props, dict, stream) = match (d.get(4..4 + props_len), d.get(4 + props_len..)) {
                (Some(p), Some(stream)) if props_len >= 5 => {
                    (p[0], u32::from_le_bytes([p[1], p[2], p[3], p[4]]), stream)
                }
                _ => return Err(Error::op("damaged: bad LZMA header")),
            };
            let need = lzma_rust2::lzma_get_memory_usage_by_props(dict, props).map_err(damaged)?;
            if need > super::compress::LZMA_MEM_LIMIT_KB {
                return Err(Error::op("its LZMA dictionary needs more than 256 MiB"));
            }
            let known = if flags & LZMA_EOS != 0 { u64::MAX } else { size };
            let mut r = lzma_rust2::LzmaReader::new_with_props(stream, known, props, dict, None).map_err(damaged)?;
            read(&mut r)?;
        }
        95 => {
            read(&mut lzma_rust2::XzReader::new_mem_limit(d, false, super::compress::LZMA_MEM_LIMIT_KB))?;
        }
        m => {
            let name = match m {
                9 => "deflate64",
                93 => "Zstandard",
                98 => "PPMd",
                _ => "unknown",
            };
            return Err(Error::op(format!("unsupported compression method {m} ({name})")));
        }
    }
    Ok(out)
}

fn dos_time(time: u64, date: u64) -> Option<DateTime> {
    let part = |v: u64, shift: u32, bits: u32| (v >> shift & ((1 << bits) - 1)) as i8;
    let year = 1980 + (date >> 9) as i16;
    DateTime::new(
        year,
        part(date, 5, 4),
        part(date, 0, 5),
        part(time, 11, 5),
        part(time, 5, 6),
        part(time, 0, 5) * 2,
        0,
    )
    .ok()
}

fn zip(entries: Vec<Entry>, level: u32) -> Result<Vec<u8>> {
    let too_big = || Error::op("zip archives over 4 GiB or 65,535 entries aren't supported");
    let count = u16::try_from(entries.len()).ok().filter(|n| *n != u16::MAX).ok_or_else(too_big)?;
    let (mut out, mut dir) = (vec![], vec![]);
    for (i, e) in entries.iter().enumerate() {
        let at = |err: Error| Error::op(format!("entry {i}: {err}"));
        if !matches!(e.kind, "file" | "dir" | "symlink") {
            return Err(at(Error::op(format!("zip archives can't hold a {}", e.kind))));
        }
        let name = e.stored_name();
        let name_len = u16::try_from(name.len()).map_err(|_| at(Error::op("the name is too long")))?;
        let data = match e.kind {
            "symlink" => e.link.as_deref().unwrap_or_default().as_bytes(),
            _ => e.data.as_deref().unwrap_or_default(),
        };
        let packed = if level == 0 || data.is_empty() {
            None
        } else {
            let mut z = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::new(level));
            z.write_all(data).map_err(Error::op)?;
            Some(z.finish().map_err(Error::op)?).filter(|z| z.len() < data.len())
        };
        let (method, body): (u16, &[u8]) = packed.as_deref().map_or((0, data), |z| (8, z));
        let (unix, civil) = match &e.modified {
            Some(s) => parse_modified(s).map_err(at)?,
            None => (None, DateTime::constant(1980, 1, 1, 0, 0, 0, 0)),
        };
        let unix = unix.and_then(|s| i32::try_from(s).ok());
        let (time, date) = to_dos_time(civil);
        let mut crc = crc32fast::Hasher::new();
        crc.update(data);

        // The fields that both headers share.
        let mut common = vec![];
        common.extend(if method == 8 { 20u16 } else { 10 }.to_le_bytes());
        common.extend(if name.is_ascii() { 0 } else { UTF8_NAME as u16 }.to_le_bytes());
        common.extend(method.to_le_bytes());
        common.extend(time.to_le_bytes());
        common.extend(date.to_le_bytes());
        common.extend(crc.finalize().to_le_bytes());
        for n in [body.len(), data.len()] {
            common.extend(u32::try_from(n).ok().filter(|n| *n != u32::MAX).ok_or_else(too_big)?.to_le_bytes());
        }
        common.extend(name_len.to_le_bytes());
        let extra = match unix {
            Some(t) => [&b"UT\x05\x00\x01"[..], &t.to_le_bytes()].concat(),
            None => vec![],
        };
        common.extend((extra.len() as u16).to_le_bytes());

        let offset = u32::try_from(out.len()).map_err(|_| too_big())?;
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(&extra);
        out.extend(body);

        let file_type = match e.kind {
            "dir" => S_IFDIR,
            "symlink" => S_IFLNK,
            _ => S_IFREG,
        };
        // Made on Unix, so readers use the permissions; bit 4 is DOS's directory flag.
        let attributes = (file_type | e.permissions()) << 16 | if e.kind == "dir" { 0x10 } else { 0 };
        dir.extend(b"PK\x01\x02\x14\x03");
        dir.extend(&common);
        dir.extend([0; 6]); // comment length, disk number, internal attributes
        dir.extend(attributes.to_le_bytes());
        dir.extend(offset.to_le_bytes());
        dir.extend(name.as_bytes());
        dir.extend(&extra);
    }
    let offset = u32::try_from(out.len()).ok().filter(|n| *n != u32::MAX).ok_or_else(too_big)?;
    let size = u32::try_from(dir.len()).map_err(|_| too_big())?;
    out.extend(dir);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend(offset.to_le_bytes());
    out.extend([0, 0]);
    Ok(out)
}

/// DOS time and date: two-second steps, from 1980 to 2107 (others are clamped).
fn to_dos_time(t: DateTime) -> (u16, u16) {
    if t.year() < 1980 {
        return (0, 1 << 5 | 1);
    }
    if t.year() > 2107 {
        return (23 << 11 | 59 << 5 | 29, 127 << 9 | 12 << 5 | 31);
    }
    let time = (t.hour() as u16) << 11 | (t.minute() as u16) << 5 | (t.second() as u16 / 2);
    (time, ((t.year() - 1980) as u16) << 9 | (t.month() as u16) << 5 | t.day() as u16)
}

// ---------- tar ----------

const BLOCK: usize = 512;

/// Values that override the next header's (or every one, for a global header).
#[derive(Default, Clone)]
struct Overrides {
    path: Option<String>,
    link: Option<String>,
    size: Option<u64>,
    mtime: Option<i64>,
    sparse: bool,
}

fn untar(b: &[u8]) -> Result<Vec<Entry>> {
    let mut out = vec![];
    let mut at = 0usize;
    let (mut global, mut next) = (Overrides::default(), Overrides::default());
    // Blocks of zeros end the archive; some writers just stop.
    while let Some(h) = b.get(at..at.saturating_add(BLOCK)).filter(|h| h.iter().any(|&x| x != 0)) {
        if !checksum_ok(h) {
            return Err(Error::op(if at == 0 {
                "not a tar archive (for .tar.gz, use gunzip first)".to_string()
            } else {
                format!("damaged tar archive: bad header at byte {at}")
            }));
        }
        let damaged = || Error::op(format!("damaged tar archive: the entry at byte {at} is cut off"));
        let flag = h[156];
        // Overrides are for the entry they precede, not for the headers that hold them.
        let special = matches!(flag, b'x' | b'g' | b'L' | b'K');
        let over = if special { Overrides::default() } else { std::mem::take(&mut next) };
        let size = match over.size.or(if special { None } else { global.size }) {
            Some(s) => s,
            None => number(&h[124..136]).and_then(|n| u64::try_from(n).ok()).ok_or_else(damaged)?,
        };
        // Links and directories have no data, whatever size they give.
        let stored = if matches!(flag, b'1'..=b'6') { 0 } else { size };
        let data = slice(b, at as u64 + BLOCK as u64, stored).ok_or_else(damaged)?;
        at += BLOCK + data.len().next_multiple_of(BLOCK);
        match flag {
            b'x' => {
                pax(data, &mut next)?;
                continue;
            }
            b'g' => {
                pax(data, &mut global)?;
                continue;
            }
            b'L' => {
                next.path = Some(c_str(data));
                continue;
            }
            b'K' => {
                next.link = Some(c_str(data));
                continue;
            }
            _ => {}
        }
        let name = over.path.or_else(|| global.path.clone()).unwrap_or_else(|| {
            let prefix = if h[257..].starts_with(b"ustar\0") { c_str(&h[345..500]) } else { String::new() };
            let name = c_str(&h[..100]);
            if prefix.is_empty() { name } else { format!("{prefix}/{name}") }
        });
        let link = over.link.or_else(|| global.link.clone()).unwrap_or_else(|| c_str(&h[157..257]));
        let kind = match flag {
            b'1' => "hardlink",
            b'2' => "symlink",
            b'5' => "dir",
            b'0' | 0 | b'7' if name.ends_with('/') => "dir",
            b'0' | 0 | b'7' | b'S' => "file",
            _ => "other",
        };
        let sparse = over.sparse || flag == b'S';
        let is_file = kind == "file";
        out.push(Entry {
            size: if is_file { size } else { 0 },
            modified: over.mtime.or(global.mtime).or_else(|| number(&h[136..148])).and_then(utc),
            mode: number(&h[100..108]).map(|m| (m & 0o7777) as u32),
            link: matches!(kind, "hardlink" | "symlink").then_some(link),
            error: sparse.then(|| "sparse files aren't supported".into()),
            data: (is_file && !sparse).then(|| data.to_vec()),
            name,
            kind,
        });
    }
    if at == 0 && !(b.len() >= BLOCK && b.iter().all(|&x| x == 0)) {
        return Err(Error::op("not a tar archive (too short)"));
    }
    if b.len() - at.min(b.len()) < BLOCK && b[at.min(b.len())..].iter().any(|&x| x != 0) {
        return Err(Error::op(format!("damaged tar archive: the header at byte {at} is cut off")));
    }
    Ok(out)
}

/// The header's checksum: the sum of its bytes, with the checksum as spaces.
/// Some old writers summed them as signed.
fn checksum_ok(h: &[u8]) -> bool {
    let bytes = || h.iter().enumerate().map(|(i, &x)| if (148..156).contains(&i) { b' ' } else { x });
    let unsigned: i64 = bytes().map(i64::from).sum();
    let signed: i64 = bytes().map(|x| i64::from(x as i8)).sum();
    number(&h[148..156]).is_some_and(|n| n == unsigned || n == signed)
}

/// An octal number, or GNU's base-256 form for ones that don't fit.
fn number(f: &[u8]) -> Option<i64> {
    if f[0] & 0x80 != 0 {
        let first = if f[0] & 0x40 != 0 { -1 } else { 0 }; // negative
        let first = first << 6 | i64::from(f[0] & 0x3f);
        return f[1..].iter().try_fold(first, |n, &x| n.checked_mul(256)?.checked_add(i64::from(x)));
    }
    let s = c_str(f);
    match s.trim() {
        "" => Some(0),
        s => i64::from_str_radix(s, 8).ok(),
    }
}

/// Text up to the first NUL.
fn c_str(f: &[u8]) -> String {
    let end = f.iter().position(|&x| x == 0).unwrap_or(f.len());
    String::from_utf8_lossy(&f[..end]).into_owned()
}

/// Pax records: `LENGTH KEY=VALUE\n`, where LENGTH counts the whole record.
fn pax(mut d: &[u8], over: &mut Overrides) -> Result<()> {
    let bad = || Error::op("damaged tar archive: bad pax header");
    while !d.is_empty() && d[0] != 0 {
        let space = d.iter().position(|&x| x == b' ').ok_or_else(bad)?;
        let len: usize = std::str::from_utf8(&d[..space]).ok().and_then(|s| s.parse().ok()).ok_or_else(bad)?;
        let record = d.get(space + 1..len).and_then(|r| r.strip_suffix(b"\n")).ok_or_else(bad)?;
        let eq = record.iter().position(|&x| x == b'=').ok_or_else(bad)?;
        let value = String::from_utf8_lossy(&record[eq + 1..]).into_owned();
        match &record[..eq] {
            b"path" => over.path = Some(value),
            b"linkpath" => over.link = Some(value),
            b"size" => over.size = Some(value.parse().map_err(|_| bad())?),
            // Seconds, maybe with a fraction; round down like the header would.
            b"mtime" => {
                let (whole, fraction) = value.split_once('.').unwrap_or((&value, ""));
                let whole: i64 = whole.parse().map_err(|_| bad())?;
                let down = value.starts_with('-') && fraction.bytes().any(|c| c != b'0');
                over.mtime = Some(whole.saturating_sub(i64::from(down)));
            }
            k if k.starts_with(b"GNU.sparse.") => over.sparse = true,
            _ => {}
        }
        d = &d[len..];
    }
    Ok(())
}

fn tar(entries: Vec<Entry>) -> Result<Vec<u8>> {
    let mut out = vec![];
    for (i, e) in entries.iter().enumerate() {
        let at = |err: Error| Error::op(format!("entry {i}: {err}"));
        let flag = match e.kind {
            "file" => b'0',
            "hardlink" => b'1',
            "symlink" => b'2',
            "dir" => b'5',
            _ => return Err(at(Error::op("can't write an entry of type other"))),
        };
        let mtime = match &e.modified {
            None => 0,
            Some(s) => match parse_modified(s).map_err(at)? {
                (Some(unix), _) => unix,
                // No zone given: take it as UTC.
                (None, civil) => civil.to_zoned_datetime(TimeZone::UTC).map_err(Error::op)?.timestamp().as_second(),
            },
        };
        let name = e.stored_name();
        let link = e.link.as_deref().unwrap_or_default();
        let data = e.data.as_deref().unwrap_or_default();
        // What doesn't fit the classic header goes in a pax one before it.
        let mut records = vec![];
        let fits = |s: &str| s.len() <= 100 && s.is_ascii() && !s.contains('\0');
        if !fits(&name) {
            records.extend(pax_record("path", &name));
        }
        if !fits(link) {
            records.extend(pax_record("linkpath", link));
        }
        let max = 0o77_777_777_777; // 11 octal digits
        if data.len() as u64 > max {
            records.extend(pax_record("size", &data.len().to_string()));
        }
        if !(0..=max as i64).contains(&mtime) {
            records.extend(pax_record("mtime", &mtime.to_string()));
        }
        if !records.is_empty() {
            tar_header(&mut out, "PaxHeader", b'x', 0o644, records.len() as u64, 0, "");
            tar_data(&mut out, &records);
        }
        tar_header(&mut out, &name, flag, e.permissions(), data.len() as u64, mtime, link);
        tar_data(&mut out, data);
    }
    out.resize(out.len() + 2 * BLOCK, 0);
    Ok(out)
}

fn tar_data(out: &mut Vec<u8>, data: &[u8]) {
    out.extend(data);
    out.resize(out.len().next_multiple_of(BLOCK), 0);
}

/// Append a ustar header. Values that don't fit are cut or zero; the caller
/// has put them in a pax header.
fn tar_header(out: &mut Vec<u8>, name: &str, flag: u8, mode: u32, size: u64, mtime: i64, link: &str) {
    let mut h = [0u8; BLOCK];
    let mut put = |at: usize, s: &[u8]| h[at..at + s.len()].copy_from_slice(s);
    let octal = |n: u64| if n > 0o77_777_777_777 { "00000000000".into() } else { format!("{n:011o}") };
    put(0, &name.as_bytes()[..name.len().min(100)]);
    put(100, format!("{mode:07o}").as_bytes());
    put(108, b"0000000\x000000000");
    put(124, octal(size).as_bytes());
    put(136, octal(u64::try_from(mtime).unwrap_or(0)).as_bytes());
    put(148, b"        ");
    put(156, &[flag]);
    put(157, &link.as_bytes()[..link.len().min(100)]);
    put(257, b"ustar\x0000");
    let sum: u32 = h.iter().map(|&x| u32::from(x)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    out.extend(h);
}

fn pax_record(key: &str, value: &str) -> Vec<u8> {
    let body = format!(" {key}={value}\n");
    // The length includes its own digits.
    let mut len = body.len();
    while len != body.len() + len.to_string().len() {
        len = body.len() + len.to_string().len();
    }
    format!("{len}{body}").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use crate::Value;

    /// Entries as (name, type, data or link, mode, modified).
    fn summary(v: Value) -> Vec<String> {
        let Value::List(entries) = v else { panic!("not a list: {v:?}") };
        entries
            .into_iter()
            .map(|e| {
                let mut m = e.into_map().unwrap();
                let mut get = |k: &str| m.remove(k).map(|v| v.into_bytes()).unwrap_or_default();
                let (name, kind, data, link) = (get("name"), get("type"), get("data"), get("link"));
                let (mode, modified) = (get("mode"), get("modified"));
                let s = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
                format!("{} {} {:?}{} {} {}", s(name), s(kind), data, s(link), s(mode), s(modified))
            })
            .collect()
    }

    // See testdata/archive/README.md.
    const ZIP: &[u8] = include_bytes!("testdata/archive/a.zip");
    const TAR: &[u8] = include_bytes!("testdata/archive/a.tar");

    #[test]
    fn reads_what_zip_and_gnu_tar_wrote() {
        // The zip has local times (made with TZ=UTC), the tar UTC ones.
        let want = |dir_time: &str, z: &str| {
            vec![
                format!("d/ dir [] 0755 {dir_time}"),
                format!("d/a.txt file [104, 101, 108, 108, 111, 10] 0755 2023-11-14T22:13:20{z}"),
                format!("d/l symlink []a.txt 0777 2023-11-14T22:13:20{z}"),
                format!("d/sub/ dir [] 0755 {dir_time}"),
                format!("d/sub/b.bin file [255, 0] 0644 2023-11-14T22:13:20{z}"),
            ]
        };
        let mut zip = summary(op("unzip", ZIP.to_vec(), &[]));
        let mut tar = summary(op("untar", TAR.to_vec(), &[]));
        zip.sort();
        tar.sort();
        // Only the directories' times differ: zip kept the real ones.
        let dir_time = |v: &[String]| v[0].rsplit(' ').next().unwrap().to_string();
        assert_eq!(zip, want(&dir_time(&zip), ""));
        assert_eq!(tar, want("2023-11-14T22:13:20Z", "Z"));
    }

    #[test]
    fn reads_other_zip_methods() {
        let nums: String = (1..=300).map(|i| format!("{i}\n")).collect();
        for fixture in [
            &include_bytes!("testdata/archive/methods.zip")[..],
            include_bytes!("testdata/archive/xz.zip"),
            include_bytes!("testdata/archive/lzma7.zip"),
        ] {
            for e in op("unzip", fixture.to_vec(), &[]).into_list().unwrap() {
                let m = e.into_map().unwrap();
                assert_eq!(m.get("error"), None, "{:?}", m["name"]);
                assert_eq!(m["data"], Value::Bytes(nums.clone().into_bytes()), "{:?}", m["name"]);
            }
        }
    }

    #[test]
    fn writes_what_it_reads() {
        for (unpack, pack, data) in [("unzip", "zip", ZIP), ("untar", "tar", TAR)] {
            let entries = op(unpack, data.to_vec(), &[]);
            let again = op(pack, entries.clone(), &[]);
            assert_eq!(op(unpack, again.clone(), &[]), entries, "{pack}");
            // The same entries always give the same archive.
            assert_eq!(op(pack, entries, &[]), again, "{pack}");
        }
        // zip and tar entries are interchangeable.
        let from_tar = op("tar", op("unzip", ZIP.to_vec(), &[]), &[]);
        assert_eq!(summary(op("untar", from_tar, &[])).len(), 5);
    }

    #[test]
    fn simple_entries_and_defaults() {
        let entries = Value::parse_json(
            r#"[{"name": "a.txt", "data": "hi"}, {"name": "dir/"}, {"name": "ü/long-name-", "data": "x"}]"#,
        )
        .unwrap();
        let long = |v: Value| {
            let Value::List(mut l) = v else { panic!() };
            if let Value::Map(m) = &mut l[2] {
                m.insert("name".into(), Value::Text(format!("ü/{}", "n".repeat(150))));
            }
            Value::List(l)
        };
        for (pack, unpack, time) in [("zip", "unzip", "1980-01-01T00:00:00"), ("tar", "untar", "1970-01-01T00:00:00Z")]
        {
            let got = summary(op(unpack, op(pack, long(entries.clone()), &[]), &[]));
            assert_eq!(got[0], format!("a.txt file [104, 105] 0644 {time}"));
            assert_eq!(got[1], format!("dir/ dir [] 0755 {time}"));
            assert!(got[2].starts_with(&format!("ü/{} file [120]", "n".repeat(150))), "{}", got[2]);
        }
    }

    #[test]
    fn bad_input_is_explained() {
        let err = |name: &str, input: Value| try_op(name, input, &[]).unwrap_err().to_string();
        assert!(err("unzip", Value::from("hello")).contains("not a zip archive"));
        assert!(err("unzip", Value::Bytes(ZIP[..ZIP.len() - 30].to_vec())).contains("damaged zip archive"));
        assert!(err("untar", Value::from("hello")).contains("not a tar archive"));
        assert!(err("untar", Value::Bytes(TAR[..700].to_vec())).contains("cut off"));
        assert!(err("zip", Value::parse_json(r#"[{"name": "a"}]"#).unwrap()).contains("entry 0: no data"));
        assert!(err("zip", Value::parse_json(r#"[{"data": "a"}]"#).unwrap()).contains("entry 0: no name"));
        assert!(
            err("tar", Value::parse_json(r#"[{"name": "a", "data": "", "mode": "9"}]"#).unwrap()).contains("bad mode")
        );
        assert!(
            err("tar", Value::parse_json(r#"[{"name": "l", "type": "symlink"}]"#).unwrap()).contains("needs a link")
        );
        let damaged = {
            let mut z = ZIP.to_vec();
            let at = z.windows(6).position(|w| w == b"hello\n").unwrap_or_else(|| {
                // Deflated: flip a byte in the first file's data instead.
                z.windows(4).position(|w| w == b"PK\x03\x04").unwrap() + 40
            });
            z[at] ^= 1;
            z
        };
        let entries = op("unzip", Value::Bytes(damaged), &[]);
        assert!(summary(entries).len() == 5, "the other entries still unpack");
    }
}
