//! `bb run`: stream records from files/stdin through a recipe.

use std::collections::VecDeque;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use bb_core::{Ctx, Env, Options, Outcome, Recipe, RecordMeta, Value, dsl};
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
    /// Number of records processed concurrently (output order is preserved).
    #[arg(short, long, default_value_t = 8)]
    pub jobs: usize,
    /// Report per-record errors and continue (exit code 2 if any failed).
    #[arg(short, long)]
    pub keep_going: bool,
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
    file: std::rc::Rc<str>,
    file_idx: usize,
    line: Option<usize>,
    index: usize,
    value: Value,
}

fn parse_var(s: &str) -> Result<(String, String), String> {
    let (k, v) = s.split_once('=').ok_or("expected NAME=VALUE")?;
    if k.is_empty() || !k.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Err(format!("invalid variable name {k:?}"));
    }
    Ok((k.to_string(), v.to_string()))
}

/// `-v name=value` variables, shared by all records.
type Globals = Option<std::rc::Rc<std::collections::BTreeMap<String, Value>>>;

impl Item {
    fn env(&self, globals: &Globals) -> Env {
        Env::for_record(RecordMeta { file: self.file.clone(), line: self.line, index: self.index }, globals.clone())
    }

    fn location(&self) -> String {
        match self.line {
            Some(l) => format!("{}:{l}", self.file),
            None => self.file.to_string(),
        }
    }
}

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

/// A processed record: the item, its JSON input (for --jsonl), and the result.
type Done = (Item, Option<serde_json::Value>, Outcome);

/// Lazily reads records: whole files, or delimiter-separated records.
struct Source {
    queue: VecDeque<(usize, PathBuf)>,
    cur: Option<OpenInput>,
    /// Display name of the current file, shared by its records.
    cur_name: std::rc::Rc<str>,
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
                        if **name != *self.cur_name {
                            self.cur_name = name.as_str().into();
                        }
                        return Some(Ok(Item {
                            file: self.cur_name.clone(),
                            file_idx: *idx,
                            line: Some(*line),
                            index: self.index,
                            value,
                        }));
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
                data.map(|d| Item {
                    file: name.as_str().into(),
                    file_idx: idx,
                    line: None,
                    index: self.index,
                    value: Value::Bytes(d),
                })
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

/// (input index, display name, reader, current line number)
type SyncInput = (usize, std::rc::Rc<str>, Box<dyn std::io::BufRead>, usize);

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
                let mut buf = Vec::new();
                match reader.read_until(d, &mut buf) {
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
                        let item = Item {
                            file: name.clone(),
                            file_idx: *idx,
                            line: Some(*line),
                            index: self.index,
                            value: record_value(buf),
                        };
                        return Some(Ok(item));
                    }
                    Err(e) => return Some(Err(anyhow::Error::new(e).context(format!("reading {name}")))),
                }
            }
            let (idx, path) = self.queue.pop_front()?;
            let name: std::rc::Rc<str> = display_name(&path).into();
            if self.delim.is_some() {
                let reader: Box<dyn std::io::BufRead> = if path == Path::new("-") {
                    Box::new(std::io::BufReader::with_capacity(1 << 16, std::io::stdin()))
                } else {
                    match std::fs::File::open(&path) {
                        Ok(f) => Box::new(std::io::BufReader::with_capacity(1 << 16, f)),
                        Err(e) => return Some(Err(anyhow::Error::new(e).context(format!("opening {name}")))),
                    }
                };
                self.cur = Some((idx, name, reader, 0));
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
                data.map(|d| Item {
                    file: name.clone(),
                    file_idx: idx,
                    line: None,
                    index: self.index,
                    value: Value::Bytes(d),
                })
                .with_context(|| format!("reading {name}")),
            );
        }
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

/// Run `a`. With `embedded`, the recipe is built in and every positional
/// argument is an input.
pub async fn cmd_run(a: RunArgs, embedded: Option<Recipe>) -> Result<ExitCode> {
    let mut args = a.args.into_iter();
    let recipe: Recipe = match (embedded, &a.expr) {
        (Some(_), Some(_)) => bail!("this program has a built-in recipe; -e is not available"),
        (Some(r), None) => r,
        (None, Some(src)) => dsl::parse(src).map_err(|d| anyhow::anyhow!("-e:{d}"))?,
        (None, None) => match args.next() {
            Some(p) => crate::load_recipe(&p)?,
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

    let ctx = Ctx::with_options(Options { allow_net: !a.no_net, allow_exec: a.allow_exec, doh_url: a.doh.clone() });
    let source = Source {
        queue: inputs.iter().cloned().enumerate().collect(),
        cur: None,
        cur_name: "".into(),
        delim: record_mode.then_some(if a.null { 0 } else { b'\n' }),
        index: 0,
    };

    let mut sink = if a.in_place || a.out_dir.is_some() {
        Sink::Files(vec![Vec::new(); inputs.len()])
    } else {
        let flush_each = a.line_buffered || std::io::stdout().is_terminal();
        Sink::Stdout { out: std::io::BufWriter::new(std::io::stdout().lock()), flush_each }
    };

    let plan = bb_core::Plan::new(&recipe).map_err(|e| anyhow::anyhow!("{e}"))?;
    // Recipes that never touch variables share one empty environment.
    let shared_env = (!plan.uses_vars()).then(Env::default);
    let plan = &plan;
    let shared_env = &shared_env;
    let ctx = &ctx;
    let globals: Globals = (!a.vars.is_empty())
        .then(|| std::rc::Rc::new(a.vars.iter().map(|(k, v)| (k.clone(), Value::Text(v.clone()))).collect()));
    let user_vars = &globals;
    let jsonl = a.jsonl;
    let process = move |item: Item| async move {
        let env = match shared_env {
            Some(e) => e.clone(),
            None => item.env(user_vars),
        };
        let input = (jsonl && item.line.is_some()).then(|| item.value.to_json());
        let outcome: Outcome = plan.run(item.value.clone(), ctx, &env).await;
        (item, input, outcome)
    };

    let mut stream: Pin<Box<dyn Stream<Item = Result<Done>>>> =
        if a.slurp {
            let items: Vec<Item> = source.into_stream().collect::<Vec<_>>().await.into_iter().collect::<Result<_>>()?;
            let files: Vec<Value> = inputs.iter().map(|p| Value::Text(display_name(p))).collect();
            let value = Value::List(items.into_iter().map(|i| i.value).collect());
            let item = Item { file: "".into(), file_idx: 0, line: None, index: 1, value };
            let one = async move {
                let env = item.env(user_vars);
                env.set("files", Value::List(files));
                let outcome = plan.run(item.value.clone(), ctx, &env).await;
                Ok((item, None, outcome))
            };
            Box::pin(futures::stream::once(one))
        } else if plan.is_sync() {
            // No async ops: read with std I/O and complete each record immediately.
            use futures::FutureExt;
            let sync_source = SyncSource { queue: source.queue, cur: None, delim: source.delim, index: 0 };
            Box::pin(futures::stream::iter(sync_source.map(move |r| {
                r.map(|item| process(item).now_or_never().expect("a sync plan completes without waiting"))
            })))
        } else {
            Box::pin(
                source
                    .into_stream()
                    .map(move |r| async move {
                        match r {
                            Ok(item) => Ok(process(item).await),
                            Err(e) => Err(e),
                        }
                    })
                    .buffered(a.jobs.max(1)),
            )
        };

    let mut failed_files = vec![false; inputs.len()];
    let mut failed = 0usize;
    while let Some(res) = stream.next().await {
        let (item, input, outcome) = res?;
        if jsonl {
            let mut rec = serde_json::Map::new();
            rec.insert("source".into(), item.file.to_string().into());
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
            if outcome.as_ref().is_ok_and(Option::is_none) {
                // Skipped records produce no JSONL line.
            } else if !sink.write(item.file_idx, format!("{}\n", serde_json::Value::Object(rec)).as_bytes())? {
                return Ok(ExitCode::SUCCESS);
            }
        }
        let v = match outcome {
            Ok(Some(v)) => v,
            Ok(None) => continue,
            Err(e) => {
                failed += 1;
                failed_files[item.file_idx] = true;
                sink.flush()?;
                eprintln!("bb: {}: {e}", item.location());
                if a.keep_going {
                    continue;
                }
                return Ok(ExitCode::FAILURE);
            }
        };
        if jsonl {
            continue;
        }
        let mut bytes = if a.json { v.render_json(false).into_bytes() } else { v.render_record(sep) };
        if record_mode || a.json {
            bytes.extend_from_slice(sep);
        } else if !matches!(v, Value::Bytes(_)) && !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        if !sink.write(item.file_idx, &bytes)? {
            return Ok(ExitCode::SUCCESS);
        }
    }
    sink.flush()?;

    if let Sink::Files(bufs) = sink {
        for ((path, data), failed) in inputs.iter().zip(bufs).zip(&failed_files) {
            if a.in_place {
                if *failed {
                    eprintln!("bb: {}: not modified because some records failed", path.display());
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
