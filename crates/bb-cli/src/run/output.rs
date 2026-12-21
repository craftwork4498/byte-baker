//! Output: rendering a record's result, writing results in order, and
//! writing files for --in-place and --out-dir.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result};
use bb_core::{Outcome, Value};

use super::input::Item;

/// Write replacing `path` atomically, optionally keeping a backup.
pub(super) fn write_in_place(path: &Path, data: &[u8], backup: Option<&str>) -> Result<()> {
    if let Some(suffix) = backup {
        let mut b = path.as_os_str().to_owned();
        b.push(suffix);
        std::fs::copy(path, &b).with_context(|| format!("backing up {}", path.display()))?;
    }
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{file_name}.bb-tmp-{}", std::process::id()));
    std::fs::write(&tmp, data).with_context(|| format!("writing {}", tmp.display()))?;
    if let Ok(meta) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

pub(super) enum Sink {
    Stdout { out: std::io::BufWriter<std::io::StdoutLock<'static>>, flush_each: bool },
    Files(Vec<Vec<u8>>),
}

impl Sink {
    /// Returns false if stdout was closed (e.g. `| head`).
    pub(super) fn write(&mut self, file_idx: usize, data: &[u8]) -> Result<bool> {
        match self {
            Sink::Stdout { out, flush_each } => {
                let res = out.write_all(data).and_then(|()| if *flush_each { out.flush() } else { Ok(()) });
                match res {
                    Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(false),
                    r => r.map(|()| true).map_err(Into::into),
                }
            }
            Sink::Files(bufs) => {
                bufs[file_idx].extend_from_slice(data);
                Ok(true)
            }
        }
    }

    pub(super) fn flush(&mut self) -> Result<()> {
        if let Sink::Stdout { out, .. } = self {
            match out.flush() {
                Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }
}

/// How results are written; the same for every thread.
#[derive(Clone, Copy)]
pub(super) struct Render {
    pub(super) jsonl: bool,
    pub(super) json: bool,
    pub(super) record_mode: bool,
    pub(super) sep: &'static [u8],
    /// Keep results as values for the steps after `collect`, instead of writing them.
    pub(super) collect: bool,
    /// Keep one result per record (for `-m`, which counts them).
    pub(super) per_record: bool,
}

/// A record's result, ready to write: rendering happens on the thread that
/// ran the record, so the writer only copies bytes.
pub(super) struct Rendered {
    pub(super) file_idx: usize,
    /// Output bytes, or the JSONL line (which can accompany an error).
    pub(super) out: Option<Vec<u8>>,
    /// Results kept for the steps after `collect`.
    pub(super) values: Vec<Value>,
    /// The record's error, prefixed with its location.
    pub(super) error: Option<String>,
    /// An input that couldn't be read: stops the run.
    pub(super) fatal: Option<anyhow::Error>,
    /// The record ran `stop`: end the run after it.
    pub(super) stop: bool,
}

impl Render {
    pub(super) fn record(
        &self,
        item: &Item,
        file: &str,
        input: Option<serde_json::Value>,
        outcome: Outcome,
    ) -> Rendered {
        let mut r =
            Rendered { file_idx: item.file_idx, out: None, values: Vec::new(), error: None, fatal: None, stop: false };
        if let Err(e) = &outcome {
            r.error = Some(match item.line {
                Some(l) => format!("{file}:{l}: {e}"),
                None => format!("{file}: {e}"),
            });
        }
        if self.collect {
            if let Ok(Some(v)) = outcome {
                r.values.push(v);
            }
            return r;
        }
        if self.jsonl {
            // Skipped records produce no JSONL line.
            if !outcome.as_ref().is_ok_and(Option::is_none) {
                let mut rec = serde_json::Map::new();
                rec.insert("source".into(), file.into());
                if let Some(l) = item.line {
                    rec.insert("line".into(), l.into());
                }
                if let Some(i) = input {
                    rec.insert("input".into(), i);
                }
                match &outcome {
                    Ok(Some(v)) => {
                        rec.insert("output".into(), v.to_json());
                    }
                    Ok(None) => {}
                    Err(e) => {
                        rec.insert("error".into(), e.to_string().into());
                    }
                }
                r.out = Some(format!("{}\n", serde_json::Value::Object(rec)).into_bytes());
            }
            return r;
        }
        if let Ok(Some(v)) = outcome {
            // Text and bytes hand over their buffer rather than being copied.
            let is_bytes = matches!(v, Value::Bytes(_));
            let mut bytes = match v {
                _ if self.json => v.render_json(false).into_bytes(),
                Value::Text(s) => s.into_bytes(),
                Value::Bytes(b) => b,
                v => v.render_record(self.sep),
            };
            if self.record_mode || self.json {
                bytes.extend_from_slice(self.sep);
            } else if !is_bytes && !bytes.ends_with(b"\n") {
                bytes.push(b'\n');
            }
            r.out = Some(bytes);
        }
        r
    }
}

/// Writes results in order and tracks failures.
pub(super) struct Out {
    pub(super) sink: Sink,
    pub(super) failed_files: Vec<bool>,
    pub(super) failed: usize,
    pub(super) keep_going: bool,
    /// Keep error messages here instead of printing them (`check --test`).
    pub(super) errors: Option<Vec<String>>,
    /// Results gathered for the steps after `collect`, in input order.
    pub(super) collected: Vec<Value>,
    /// `-m`: records with output to allow, and how many there have been.
    pub(super) max_count: Option<u64>,
    pub(super) produced: u64,
    /// A record ran `stop`, or `-m` was reached: read no more records.
    pub(super) stopped: bool,
    /// The last input file a record came from (later ones weren't read).
    pub(super) reached: usize,
}

impl Out {
    /// Write one result. `Some(code)` means stop now and exit with `code`.
    pub(super) fn handle(&mut self, r: Rendered) -> Result<Option<ExitCode>> {
        if let Some(e) = r.fatal {
            return Err(e);
        }
        self.reached = self.reached.max(r.file_idx);
        let produced = r.error.is_none() && (r.out.is_some() || !r.values.is_empty());
        self.collected.extend(r.values);
        if let Some(bytes) = r.out
            && !self.sink.write(r.file_idx, &bytes)?
        {
            return Ok(Some(ExitCode::SUCCESS)); // stdout closed
        }
        if let Some(e) = r.error {
            self.failed += 1;
            self.failed_files[r.file_idx] = true;
            self.sink.flush()?;
            match &mut self.errors {
                Some(errors) => errors.push(e),
                None => eprintln!("bytebaker: {e}"),
            }
            if !self.keep_going {
                return Ok(Some(ExitCode::FAILURE));
            }
        }
        if produced {
            self.produced += 1;
        }
        if r.stop || self.max_count.is_some_and(|m| self.produced >= m) {
            self.stopped = true;
        }
        Ok(None)
    }
}
