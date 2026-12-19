//! `bytebaker run`: stream records from files/stdin through a recipe.

use std::collections::{BTreeMap, VecDeque};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};

use anyhow::{Context, Result, bail};
use bb_core::{Ctx, Env, Options, Outcome, Plan, Recipe, RecordMeta, State, Value, dsl};
use futures::{Stream, StreamExt};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, BufReader};

#[derive(clap::Args)]
pub struct RunArgs {
    /// Inline recipe (instead of a recipe file).
    #[arg(short = 'e', long = "expr", value_name = "DSL")]
    pub expr: Option<String>,
    /// Recipe file (unless -e is given), followed by input files. `-` is stdin.
    #[arg(value_name = "RECIPE | INPUT")]
    pub args: Vec<PathBuf>,
    /// Set a variable for the recipe, like awk -v (repeatable): -v show_count=1
    #[arg(short = 'v', long = "var", value_name = "NAME=VALUE", value_parser = parse_var)]
    pub vars: Vec<(String, String)>,
    /// Treat each line of input as a separate record (streamed).
    #[arg(short, long)]
    pub lines: bool,
    /// NUL-separated records in and out (like find -print0 / xargs -0). Implies --lines.
    #[arg(short = '0', long = "null")]
    pub null: bool,
    /// Collect all records (lines, or whole files) into one list and run the recipe once.
    #[arg(short, long, conflicts_with_all = ["in_place", "out_dir"])]
    pub slurp: bool,
    /// Read input file names from FILE (`-` for stdin), one per line (NUL with -0).
    #[arg(short = 'f', long, value_name = "FILE")]
    pub files_from: Option<PathBuf>,
    /// Edit files in place, like sed -i. Files with any failing record are left untouched.
    #[arg(short = 'i', long)]
    pub in_place: bool,
    /// With --in-place, keep the original as FILE<SUFFIX>.
    #[arg(long, value_name = "SUFFIX", requires = "in_place")]
    pub backup: Option<String>,
    /// Write one output file per input into this directory.
    #[arg(short, long, value_name = "DIR", conflicts_with = "in_place")]
    pub out_dir: Option<PathBuf>,
    /// Extension appended to output file names with --out-dir.
    #[arg(long, default_value = ".out")]
    pub ext: String,
    /// Print each output as compact JSON instead of raw text.
    #[arg(long)]
    pub json: bool,
    /// Emit one JSON object per record: {source, line, input, output|error}.
    #[arg(long, conflicts_with = "json")]
    pub jsonl: bool,
    /// Records in flight at once for recipes with network or exec steps,
    /// and items in flight at once in such a `map` block (output order is
    /// preserved).
    #[arg(short, long, default_value_t = 8)]
    pub jobs: usize,
    /// Worker threads for other recipes (0: one per CPU; 1: no threads).
    /// Output order is preserved.
    #[arg(short = 't', long, default_value_t = 0)]
    pub threads: usize,
    /// Report per-record errors and continue (exit code 2 if any failed).
    #[arg(short, long)]
    pub keep_going: bool,
    /// Stop after N records have produced output, without reading the rest
    /// (like grep -m or head -n).
    #[arg(short = 'm', long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    pub max_count: Option<u64>,
    /// Flush output after every record (automatic when stdout is a terminal).
    #[arg(long)]
    pub line_buffered: bool,
    /// Disable network operations (dns_lookup, http_*).
    #[arg(long)]
    pub no_net: bool,
    /// Allow the exec operation to run local programs.
    #[arg(long)]
    pub allow_exec: bool,
    /// DNS-over-HTTPS JSON endpoint.
    #[arg(long, default_value = "https://cloudflare-dns.com/dns-query")]
    pub doh: String,
}

/// One record read from an input.
struct Item {
    file_idx: usize,
    line: Option<usize>,
    index: usize,
    value: Value,
}

fn parse_var(s: &str) -> Result<(String, String), String> {
    let (k, v) = s.split_once('=').ok_or("expected NAME=VALUE")?;
    if !dsl::valid_var_name(k) {
        return Err(format!("invalid variable name {k:?}"));
    }
    Ok((k.to_string(), v.to_string()))
}

/// `-v name=value` variables, shared by all records.
type Globals = Option<Rc<BTreeMap<String, Value>>>;

fn display_name(p: &Path) -> String {
    if p == Path::new("-") { "<stdin>".into() } else { p.display().to_string() }
}

/// An open input being split into records.
struct OpenInput {
    idx: usize,
    name: String,
    reader: Pin<Box<dyn AsyncBufRead>>,
    line: usize,
}

/// Lazily reads records: whole files, or delimiter-separated records.
struct Source {
    queue: VecDeque<(usize, PathBuf)>,
    cur: Option<OpenInput>,
    delim: Option<u8>,
    index: usize,
}

impl Source {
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
                        let value = match String::from_utf8(buf) {
                            Ok(s) => Value::Text(s),
                            Err(e) => Value::Bytes(e.into_bytes()),
                        };
                        return Some(Ok(Item { file_idx: *idx, line: Some(*line), index: self.index, value }));
                    }
                    Err(e) => return Some(Err(anyhow::Error::new(e).context(format!("reading {name}")))),
                }
            }
            let (idx, path) = self.queue.pop_front()?;
            let name = display_name(&path);
            if self.delim.is_some() {
                let reader: Pin<Box<dyn AsyncBufRead>> = if path == Path::new("-") {
                    Box::pin(BufReader::new(tokio::io::stdin()))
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
                tokio::io::AsyncReadExt::read_to_end(&mut tokio::io::stdin(), &mut buf).await.map(|_| buf)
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

    fn into_stream(self) -> impl Stream<Item = Result<Item>> {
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
struct SyncSource {
    queue: VecDeque<(usize, PathBuf)>,
    cur: Option<SyncInput>,
    delim: Option<u8>,
    index: usize,
}

impl Iterator for SyncSource {
    type Item = Result<Item>;

    fn next(&mut self) -> Option<Result<Item>> {
        use std::io::BufRead as _;
        loop {
            if let (Some((idx, name, reader, line)), Some(d)) = (&mut self.cur, self.delim) {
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
                    Box::new(std::io::stdin())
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
                std::io::Read::read_to_end(&mut std::io::stdin(), &mut buf).map(|_| buf)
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
    fn has_buffered(&self) -> bool {
        self.cur.as_ref().is_some_and(|(_, _, r, _)| !r.buffer().is_empty())
    }
}

fn read_file_list(path: &Path, delim: u8) -> Result<Vec<PathBuf>> {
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

/// Write replacing `path` atomically, optionally keeping a backup.
fn write_in_place(path: &Path, data: &[u8], backup: Option<&str>) -> Result<()> {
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

enum Sink {
    Stdout { out: std::io::BufWriter<std::io::StdoutLock<'static>>, flush_each: bool },
    Files(Vec<Vec<u8>>),
}

impl Sink {
    /// Returns false if stdout was closed (e.g. `| head`).
    fn write(&mut self, file_idx: usize, data: &[u8]) -> Result<bool> {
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

    fn flush(&mut self) -> Result<()> {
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
struct Render {
    jsonl: bool,
    json: bool,
    record_mode: bool,
    sep: &'static [u8],
    /// Keep results as values for the steps after `collect`, instead of writing them.
    collect: bool,
    /// Keep one result per record (for `-m`, which counts them).
    per_record: bool,
}

/// A record's result, ready to write: rendering happens on the thread that
/// ran the record, so the writer only copies bytes.
struct Rendered {
    file_idx: usize,
    /// Output bytes, or the JSONL line (which can accompany an error).
    out: Option<Vec<u8>>,
    /// Results kept for the steps after `collect`.
    values: Vec<Value>,
    /// The record's error, prefixed with its location.
    error: Option<String>,
    /// An input that couldn't be read: stops the run.
    fatal: Option<anyhow::Error>,
    /// The record ran `stop`: end the run after it.
    stop: bool,
}

impl Render {
    fn record(&self, item: &Item, file: &str, input: Option<serde_json::Value>, outcome: Outcome) -> Rendered {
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
struct Out {
    sink: Sink,
    failed_files: Vec<bool>,
    failed: usize,
    keep_going: bool,
    /// Results gathered for the steps after `collect`, in input order.
    collected: Vec<Value>,
    /// `-m`: records with output to allow, and how many there have been.
    max_count: Option<u64>,
    produced: u64,
    /// A record ran `stop`, or `-m` was reached: read no more records.
    stopped: bool,
    /// The last input file a record came from (later ones weren't read).
    reached: usize,
}

impl Out {
    /// Write one result. `Some(code)` means stop now and exit with `code`.
    fn handle(&mut self, r: Rendered) -> Result<Option<ExitCode>> {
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
            eprintln!("bytebaker: {e}");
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

/// Runs the recipe on records. Not `Send`: each thread builds its own.
struct Worker {
    plan: Plan,
    ctx: Ctx,
    globals: Globals,
    /// Recipes that never touch variables share one empty environment.
    shared_env: Option<Env>,
    /// Kept across records by the stateful ops (and shared with the `collect` tail).
    state: State,
    /// Display names of the inputs, by index (`$file`).
    files: Vec<Rc<str>>,
    render: Render,
}

impl Worker {
    fn new(plan: Plan, ctx: Ctx, vars: &[(String, String)], files: &[String], render: Render, state: State) -> Worker {
        let globals: Globals = (!vars.is_empty())
            .then(|| Rc::new(vars.iter().map(|(k, v)| (k.clone(), Value::Text(v.clone()))).collect()));
        let shared_env = (!plan.uses_vars()).then(|| Env::with_state(&state));
        let files = files.iter().map(|f| Rc::from(f.as_str())).collect();
        Worker { plan, ctx, globals, shared_env, state, files, render }
    }

    fn record_env(&self, item: &Item) -> Env {
        let meta = RecordMeta { file: self.files[item.file_idx].clone(), line: item.line, index: item.index };
        Env::for_record(meta, self.globals.clone(), &self.state)
    }

    async fn run(&self, item: Item) -> Rendered {
        let env = match &self.shared_env {
            Some(e) => e.clone(),
            None => self.record_env(&item),
        };
        self.run_in(item, env).await
    }

    async fn run_in(&self, mut item: Item, env: Env) -> Rendered {
        let value = std::mem::replace(&mut item.value, Value::Null);
        let input = (self.render.jsonl && item.line.is_some()).then(|| value.to_json());
        let outcome = self.plan.run(value, &self.ctx, &env).await;
        let mut r = self.render.record(&item, &self.files[item.file_idx], input, outcome);
        r.stop = env.stopped();
        r
    }

    /// Run once on everything gathered from `inputs` (--slurp, or after
    /// `collect`): a record with no file of its own; `$files` lists them.
    async fn run_gathered(&self, value: Value, inputs: &[PathBuf]) -> Rendered {
        let files: Vec<Value> = inputs.iter().map(|p| Value::Text(display_name(p))).collect();
        let item = Item { file_idx: 0, line: None, index: 1, value };
        let env = self.record_env(&item);
        env.set("files", Value::List(files));
        self.run_in(item, env).await
    }

    /// Run a record through a plan without async ops.
    fn run_sync(&self, item: Item) -> Rendered {
        use futures::FutureExt;
        self.run(item).now_or_never().expect("a sync plan completes without waiting")
    }
}

/// Records, or the error that ended the input.
type Batch = Vec<Result<Item>>;

/// Most records, and bytes, per batch handed to a worker thread.
const BATCH_RECORDS: usize = 1024;
const BATCH_BYTES: usize = 1 << 16;

/// Run a sync recipe on `threads` worker threads. One thread reads records
/// into numbered batches, the workers run and render them, and this thread
/// writes them back in order. Returns `Some(code)` to stop early.
/// What each worker thread needs to build its own [`Worker`].
#[derive(Clone)]
struct WorkerSetup {
    recipe: Recipe,
    opts: Options,
    vars: Vec<(String, String)>,
    files: Vec<String>,
    render: Render,
}

fn run_parallel(threads: usize, setup: WorkerSetup, mut source: SyncSource, out: &mut Out) -> Result<Option<ExitCode>> {
    let (work_tx, work_rx) = mpsc::sync_channel::<(u64, Batch)>(threads * 2);
    let work_rx = Arc::new(Mutex::new(work_rx));
    let (done_tx, done_rx) = mpsc::channel::<(u64, Vec<Rendered>)>();
    // Bounds the batches between reader and writer (read but not yet
    // written), so a slow record can't make the others pile up in memory.
    let (permit_tx, permit_rx) = mpsc::sync_channel::<()>(threads * 4);

    // The threads aren't joined: on an early exit the reader may be blocked
    // on stdin, and leaving `main` ends the process anyway. Otherwise they
    // finish once their channels close.
    std::thread::Builder::new().name("bb-reader".into()).spawn(move || {
        let mut seq = 0u64;
        let mut send = |batch: Batch| {
            let sent = permit_tx.send(()).is_ok() && work_tx.send((seq, batch)).is_ok();
            seq += 1;
            sent
        };
        let (mut batch, mut bytes) = (Vec::new(), 0);
        while let Some(r) = source.next() {
            let stop = r.is_err();
            if let Ok(item) = &r {
                bytes += match &item.value {
                    Value::Text(t) => t.len(),
                    Value::Bytes(b) => b.len(),
                    _ => 16,
                };
            }
            batch.push(r);
            if stop || batch.len() >= BATCH_RECORDS || bytes >= BATCH_BYTES || !source.has_buffered() {
                if !send(std::mem::take(&mut batch)) || stop {
                    return;
                }
                bytes = 0;
            }
        }
        if !batch.is_empty() {
            send(batch);
        }
    })?;

    for i in 0..threads {
        let WorkerSetup { recipe, opts, vars, files, render } = setup.clone();
        let (work_rx, done_tx) = (work_rx.clone(), done_tx.clone());
        std::thread::Builder::new().name(format!("bb-worker-{i}")).spawn(move || {
            let plan = Plan::new(&recipe).expect("the recipe compiled on the main thread");
            let worker = Worker::new(plan, Ctx::with_options(opts), &vars, &files, render, State::default());
            loop {
                let next = work_rx.lock().map_err(drop).and_then(|rx| rx.recv().map_err(drop));
                let Ok((seq, batch)) = next else { return };
                let mut done: Vec<Rendered> = Vec::new();
                for r in batch {
                    let r = match r {
                        Ok(item) => worker.run_sync(item),
                        Err(e) => Rendered {
                            file_idx: 0,
                            out: None,
                            values: Vec::new(),
                            error: None,
                            fatal: Some(e),
                            stop: false,
                        },
                    };
                    // Join plain outputs for the same file into one buffer,
                    // so the writer handles a few writes per batch, not one per record.
                    if let (Some(last), None, None, false) = (done.last_mut(), &r.error, &r.fatal, r.stop)
                        && last.error.is_none()
                        && last.fatal.is_none()
                        && !last.stop
                        && !render.per_record
                        && last.file_idx == r.file_idx
                    {
                        if let Some(bytes) = r.out {
                            last.out.get_or_insert_with(Vec::new).extend_from_slice(&bytes);
                        }
                        last.values.extend(r.values);
                        continue;
                    }
                    done.push(r);
                }
                if done_tx.send((seq, done)).is_err() {
                    return;
                }
            }
        })?;
    }
    drop(done_tx);

    let mut pending: BTreeMap<u64, Vec<Rendered>> = BTreeMap::new();
    let mut next = 0u64;
    for (seq, done) in done_rx {
        pending.insert(seq, done);
        while let Some(done) = pending.remove(&next) {
            for r in done {
                if let Some(code) = out.handle(r)? {
                    return Ok(Some(code));
                }
                if out.stopped {
                    // The other threads are left to finish (or block on input);
                    // the process ends once the run is wrapped up.
                    return Ok(None);
                }
            }
            let _ = permit_rx.recv();
            next += 1;
        }
    }
    if !pending.is_empty() {
        bail!("a worker thread stopped unexpectedly");
    }
    Ok(None)
}

/// Run `a`. With `embedded`, the recipe is built in and every positional
/// argument is an input.
pub async fn cmd_run(mut a: RunArgs, embedded: Option<Recipe>) -> Result<ExitCode> {
    let mut args = std::mem::take(&mut a.args).into_iter();
    let recipe: Recipe = match (embedded, &a.expr) {
        (Some(_), Some(_)) => bail!("this program has a built-in recipe; -e is not available"),
        (Some(r), None) => r,
        (None, Some(src)) => dsl::parse(src).map_err(|d| anyhow::anyhow!("-e:{d}"))?,
        (None, None) => match args.next() {
            Some(p) => {
                let (recipe, src) = crate::load_recipe_source(&p)?;
                // `# var name=value` header lines are defaults; -v wins.
                a.vars.splice(0..0, dsl::header_vars(&src));
                recipe
            }
            None => bail!("no recipe given (pass a recipe file or -e '<dsl>')"),
        },
    };
    let record_mode = a.lines || a.null;
    let sep: &[u8] = if a.null { b"\0" } else { b"\n" };

    let mut inputs: Vec<PathBuf> = args.collect();
    if let Some(list) = &a.files_from {
        inputs.extend(read_file_list(list, if a.null { 0 } else { b'\n' })?);
    }
    if inputs.is_empty() {
        if a.files_from.is_some() {
            return Ok(ExitCode::SUCCESS);
        }
        inputs.push(PathBuf::from("-"));
    }
    if inputs.iter().filter(|p| *p == Path::new("-")).count() > 1 {
        bail!("stdin (-) can only be read once");
    }
    if a.in_place && inputs.iter().any(|p| p == Path::new("-")) {
        bail!("--in-place needs input files, not stdin");
    }
    if let Some(dir) = &a.out_dir {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }

    let source = Source {
        queue: inputs.iter().cloned().enumerate().collect(),
        cur: None,
        delim: record_mode.then_some(if a.null { 0 } else { b'\n' }),
        index: 0,
    };

    let sink = if a.in_place || a.out_dir.is_some() {
        Sink::Files(vec![Vec::new(); inputs.len()])
    } else {
        let flush_each = a.line_buffered || std::io::stdout().is_terminal();
        Sink::Stdout { out: std::io::BufWriter::with_capacity(1 << 16, std::io::stdout().lock()), flush_each }
    };

    // With `collect`, records run the steps before it; the rest runs once at the end.
    let (recipe, tail) = match recipe.split_collect() {
        Some(_) if a.slurp => {
            bail!("--slurp can't be combined with a top-level collect step, which gathers records itself")
        }
        Some(_) if a.in_place || a.out_dir.is_some() => {
            bail!("a recipe with a top-level collect step has one output, so --in-place and --out-dir don't apply")
        }
        Some((head, tail)) => (head, Some(Plan::new(&tail).map_err(|e| anyhow::anyhow!("{e}"))?)),
        None => (recipe, None),
    };
    let plan = Plan::new(&recipe).map_err(|e| anyhow::anyhow!("{e}"))?;
    let render = Render {
        jsonl: a.jsonl,
        json: a.json,
        record_mode,
        sep,
        collect: tail.is_some(),
        per_record: a.max_count.is_some(),
    };
    let files: Vec<String> = inputs.iter().map(|p| display_name(p)).collect();
    let opts = Options { allow_net: !a.no_net, allow_exec: a.allow_exec, doh_url: a.doh.clone(), map_jobs: a.jobs };
    let mut out = Out {
        sink,
        failed_files: vec![false; inputs.len()],
        failed: 0,
        keep_going: a.keep_going,
        collected: Vec::new(),
        max_count: a.max_count,
        produced: 0,
        stopped: false,
        reached: 0,
    };
    let threads = match a.threads {
        0 => std::thread::available_parallelism().map_or(1, usize::from),
        n => n,
    };
    // Threads pay off for CPU-bound (sync) recipes over many records. Network
    // and exec steps are I/O-bound and already overlap with -j.
    // Stateful recipes (acc_add, between, …) see their records one at a time, in order.
    let parallel =
        threads > 1 && plan.is_sync() && !plan.is_stateful() && !a.slurp && (record_mode || inputs.len() > 1);
    let jobs = if plan.is_stateful() { 1 } else { a.jobs.max(1) };
    let state = State::default();

    if parallel {
        let source = SyncSource { queue: source.queue, cur: None, delim: source.delim, index: 0 };
        let setup = WorkerSetup { recipe, opts: opts.clone(), vars: a.vars.clone(), files, render };
        if let Some(code) = run_parallel(threads, setup, source, &mut out)? {
            return Ok(code);
        }
    } else {
        // A slurped run is one record with no file of its own.
        let files = if a.slurp { vec![String::new()] } else { files };
        let worker = Worker::new(plan, Ctx::with_options(opts.clone()), &a.vars, &files, render, state.clone());
        let worker = &worker;
        let mut stream: Pin<Box<dyn Stream<Item = Result<Rendered>>>> = if a.slurp {
            let items: Vec<Item> = source.into_stream().collect::<Vec<_>>().await.into_iter().collect::<Result<_>>()?;
            let value = Value::List(items.into_iter().map(|i| i.value).collect());
            let inputs = &inputs;
            Box::pin(futures::stream::once(async move { Ok(worker.run_gathered(value, inputs).await) }))
        } else if worker.plan.is_sync() {
            // No async ops: read with std I/O and complete each record immediately.
            let sync_source = SyncSource { queue: source.queue, cur: None, delim: source.delim, index: 0 };
            Box::pin(futures::stream::iter(sync_source.map(move |r| r.map(|item| worker.run_sync(item)))))
        } else {
            Box::pin(
                source
                    .into_stream()
                    .map(move |r| async move {
                        match r {
                            Ok(item) => Ok(worker.run(item).await),
                            Err(e) => Err(e),
                        }
                    })
                    .buffered(jobs),
            )
        };
        while let Some(res) = stream.next().await {
            if let Some(code) = out.handle(res?)? {
                return Ok(code);
            }
            if out.stopped {
                break; // records in flight are dropped, and no more are read
            }
        }
    }
    if let Some(tail) = tail {
        let values = std::mem::take(&mut out.collected);
        let render = Render { collect: false, ..render };
        let worker = Worker::new(tail, Ctx::with_options(opts), &a.vars, &[String::new()], render, state);
        if let Some(code) = out.handle(worker.run_gathered(Value::List(values), &inputs).await)? {
            return Ok(code);
        }
    }
    let Out { mut sink, failed_files, failed, stopped, reached, .. } = out;
    sink.flush()?;

    if let Sink::Files(bufs) = sink {
        for (i, ((path, data), failed)) in inputs.iter().zip(bufs).zip(&failed_files).enumerate() {
            if stopped && i > reached {
                break; // never read: leave it alone
            }
            if a.in_place {
                if *failed {
                    eprintln!("bytebaker: {}: not modified because some records failed", path.display());
                } else {
                    write_in_place(path, &data, a.backup.as_deref())?;
                }
            } else if let Some(dir) = &a.out_dir {
                let name = match path.file_name() {
                    Some(n) if path != Path::new("-") => n.to_string_lossy().into_owned(),
                    _ => "stdin".to_string(),
                };
                let out = dir.join(format!("{name}{}", a.ext));
                std::fs::write(&out, data).with_context(|| format!("writing {}", out.display()))?;
            }
        }
    }
    Ok(if failed > 0 { ExitCode::from(2) } else { ExitCode::SUCCESS })
}
