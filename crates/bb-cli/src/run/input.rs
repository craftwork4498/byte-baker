//! Input sources: files and stdin, read whole or split into records.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use anyhow::{Context, Result};
use bb_core::{Prefilter, Value};
use futures::Stream;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, BufReader};

/// One record read from an input.
pub(super) struct Item {
    pub(super) file_idx: usize,
    pub(super) line: Option<usize>,
    pub(super) index: usize,
    pub(super) value: Value,
}

pub(super) fn display_name(p: &Path) -> String {
    if p == Path::new("-") { "<stdin>".into() } else { p.display().to_string() }
}

/// What `-` reads.
pub(super) enum Stdin {
    Real,
    /// Given data instead, for `bytebaker check --test`.
    Data(Vec<u8>),
}

impl Stdin {
    fn sync_reader(&mut self) -> Box<dyn std::io::Read + Send> {
        match self {
            Stdin::Real => Box::new(std::io::stdin()),
            Stdin::Data(d) => Box::new(std::io::Cursor::new(std::mem::take(d))),
        }
    }

    fn async_reader(&mut self) -> Pin<Box<dyn AsyncRead>> {
        match self {
            Stdin::Real => Box::pin(tokio::io::stdin()),
            Stdin::Data(d) => Box::pin(std::io::Cursor::new(std::mem::take(d))),
        }
    }
}

/// An open input being split into records.
struct OpenInput {
    idx: usize,
    name: String,
    reader: Pin<Box<dyn AsyncBufRead>>,
    line: usize,
}

/// Lazily reads records: whole files, or delimiter-separated records.
pub(super) struct Source {
    queue: VecDeque<(usize, PathBuf)>,
    cur: Option<OpenInput>,
    delim: Option<u8>,
    index: usize,
    stdin: Stdin,
}

impl Source {
    /// Read `inputs` (`-` is stdin) in order: split at `delim`, or each
    /// input whole when it's `None`.
    pub(super) fn new(inputs: &[PathBuf], delim: Option<u8>, stdin: Stdin) -> Source {
        Source { queue: inputs.iter().cloned().enumerate().collect(), cur: None, delim, index: 0, stdin }
    }

    /// The same inputs, read with std I/O instead (nothing read yet).
    /// Records without `prefilter`'s string are skipped unread.
    pub(super) fn into_sync(self, prefilter: Option<Prefilter>) -> SyncSource {
        SyncSource { queue: self.queue, cur: None, delim: self.delim, index: 0, stdin: self.stdin, prefilter }
    }

    async fn next(&mut self) -> Option<Result<Item>> {
        loop {
            if let (Some(OpenInput { idx, name, reader, line }), Some(d)) = (&mut self.cur, self.delim) {
                let mut buf = Vec::new();
                match reader.read_until(d, &mut buf).await {
                    Ok(0) => {
                        self.cur = None;
                        continue;
                    }
                    Ok(_) => {
                        if buf.last() == Some(&d) {
                            buf.pop();
                        }
                        if d == b'\n' && buf.last() == Some(&b'\r') {
                            buf.pop();
                        }
                        *line += 1;
                        self.index += 1;
                        let value = record_value(buf);
                        return Some(Ok(Item { file_idx: *idx, line: Some(*line), index: self.index, value }));
                    }
                    Err(e) => return Some(Err(anyhow::Error::new(e).context(format!("reading {name}")))),
                }
            }
            let (idx, path) = self.queue.pop_front()?;
            let name = display_name(&path);
            if self.delim.is_some() {
                let reader: Pin<Box<dyn AsyncBufRead>> = if path == Path::new("-") {
                    Box::pin(BufReader::new(self.stdin.async_reader()))
                } else {
                    match tokio::fs::File::open(&path).await {
                        Ok(f) => Box::pin(BufReader::with_capacity(1 << 16, f)),
                        Err(e) => return Some(Err(anyhow::Error::new(e).context(format!("opening {name}")))),
                    }
                };
                self.cur = Some(OpenInput { idx, name, reader, line: 0 });
                continue;
            }
            let data = if path == Path::new("-") {
                let mut buf = Vec::new();
                tokio::io::AsyncReadExt::read_to_end(&mut self.stdin.async_reader(), &mut buf).await.map(|_| buf)
            } else {
                tokio::fs::read(&path).await
            };
            self.index += 1;
            return Some(
                data.map(|d| Item { file_idx: idx, line: None, index: self.index, value: Value::Bytes(d) })
                    .with_context(|| format!("reading {name}")),
            );
        }
    }

    pub(super) fn into_stream(self) -> impl Stream<Item = Result<Item>> {
        futures::stream::unfold(self, |mut s| async move { s.next().await.map(|item| (item, s)) })
    }
}

fn record_value(buf: Vec<u8>) -> Value {
    match String::from_utf8(buf) {
        Ok(s) => Value::Text(s),
        Err(e) => Value::Bytes(e.into_bytes()),
    }
}

/// The next record when it's all in the reader's buffer: copied out once,
/// at its exact size plus one byte, so writing it back with a newline needs
/// no reallocation. `None` when the buffer has no delimiter (the caller
/// falls back to `read_until`).
fn read_record(reader: &mut impl std::io::BufRead, delim: u8) -> std::io::Result<Option<Vec<u8>>> {
    let buf = reader.fill_buf()?;
    let Some(end) = memchr::memchr(delim, buf) else { return Ok(None) };
    let mut rec = Vec::with_capacity(end + 2);
    rec.extend_from_slice(&buf[..=end]);
    reader.consume(end + 1);
    Ok(Some(rec))
}

/// (input index, display name, reader, current line number)
type SyncInput = (usize, String, std::io::BufReader<Box<dyn std::io::Read + Send>>, usize);

/// Synchronous counterpart of [`Source`] using std I/O, for recipes without
/// async ops. Avoids the async runtime's per-read overhead.
pub(super) struct SyncSource {
    queue: VecDeque<(usize, PathBuf)>,
    cur: Option<SyncInput>,
    delim: Option<u8>,
    index: usize,
    stdin: Stdin,
    /// Only records containing this can pass the recipe's first step.
    prefilter: Option<Prefilter>,
}

/// Skip the whole records in `reader`'s buffer that come before the next
/// occurrence of `p`'s string, and return how many were skipped. Stops at
/// the line holding the match, or at the last part-record in the buffer,
/// which the caller reads as usual.
fn skip_to_match(reader: &mut impl std::io::BufRead, delim: u8, p: &Prefilter) -> std::io::Result<usize> {
    let mut skipped = 0;
    loop {
        let buf = reader.fill_buf()?;
        let Some(last) = memchr::memrchr(delim, buf) else { return Ok(skipped) };
        let whole = &buf[..=last];
        let (upto, done) = match p.find(whole) {
            Some(at) => (memchr::memrchr(delim, &whole[..at]).map_or(0, |i| i + 1), true),
            None => (whole.len(), false),
        };
        // Records the prefilter can't skip (see `Prefilter::skips`) are read as usual.
        let can = p.skips(&whole[..upto], delim);
        let (upto, done) = if can < upto { (can, true) } else { (upto, done) };
        skipped += memchr::memchr_iter(delim, &whole[..upto]).count();
        reader.consume(upto);
        if done {
            return Ok(skipped);
        }
    }
}

impl Iterator for SyncSource {
    type Item = Result<Item>;

    fn next(&mut self) -> Option<Result<Item>> {
        use std::io::BufRead as _;
        loop {
            if let (Some((idx, name, reader, line)), Some(d)) = (&mut self.cur, self.delim) {
                if let Some(p) = &self.prefilter {
                    match skip_to_match(reader, d, p) {
                        Ok(n) => {
                            *line += n;
                            self.index += n;
                        }
                        Err(e) => return Some(Err(anyhow::Error::new(e).context(format!("reading {name}")))),
                    }
                }
                let mut buf = match read_record(reader, d) {
                    Ok(Some(buf)) => buf,
                    Ok(None) => Vec::new(),
                    Err(e) => return Some(Err(anyhow::Error::new(e).context(format!("reading {name}")))),
                };
                match if buf.is_empty() { reader.read_until(d, &mut buf) } else { Ok(buf.len()) } {
                    Ok(0) => {
                        self.cur = None;
                        continue;
                    }
                    Ok(_) => {
                        if buf.last() == Some(&d) {
                            buf.pop();
                        }
                        if d == b'\n' && buf.last() == Some(&b'\r') {
                            buf.pop();
                        }
                        *line += 1;
                        self.index += 1;
                        let item =
                            Item { file_idx: *idx, line: Some(*line), index: self.index, value: record_value(buf) };
                        return Some(Ok(item));
                    }
                    Err(e) => return Some(Err(anyhow::Error::new(e).context(format!("reading {name}")))),
                }
            }
            let (idx, path) = self.queue.pop_front()?;
            let name = display_name(&path);
            if self.delim.is_some() {
                let reader: Box<dyn std::io::Read + Send> = if path == Path::new("-") {
                    self.stdin.sync_reader()
                } else {
                    match std::fs::File::open(&path) {
                        Ok(f) => Box::new(f),
                        Err(e) => return Some(Err(anyhow::Error::new(e).context(format!("opening {name}")))),
                    }
                };
                self.cur = Some((idx, name, std::io::BufReader::with_capacity(1 << 16, reader), 0));
                continue;
            }
            let data = if path == Path::new("-") {
                let mut buf = Vec::new();
                std::io::Read::read_to_end(&mut self.stdin.sync_reader(), &mut buf).map(|_| buf)
            } else {
                std::fs::read(&path)
            };
            self.index += 1;
            return Some(
                data.map(|d| Item { file_idx: idx, line: None, index: self.index, value: Value::Bytes(d) })
                    .with_context(|| format!("reading {name}")),
            );
        }
    }
}

impl SyncSource {
    /// Whether the next record can be read without waiting on the OS. When it
    /// can't, the parallel reader hands over what it has, so slow streams
    /// (`tail -f | bytebaker run ...`) aren't held back waiting for a full batch.
    pub(super) fn has_buffered(&self) -> bool {
        self.cur.as_ref().is_some_and(|(_, _, r, _)| !r.buffer().is_empty())
    }
}

pub(super) fn read_file_list(path: &Path, delim: u8) -> Result<Vec<PathBuf>> {
    let data = if path == Path::new("-") {
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut std::io::stdin(), &mut buf)?;
        buf
    } else {
        std::fs::read(path).with_context(|| format!("reading {}", path.display()))?
    };
    Ok(data
        .split(|&b| b == delim)
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .filter(|l| !l.is_empty())
        .map(|l| PathBuf::from(String::from_utf8_lossy(l).into_owned()))
        .collect())
}
