//! `bytebaker run`: stream records from files/stdin through a recipe.
//!
//! [`input`] reads records, [`worker`] runs the recipe on them (on several
//! threads when it can), and [`output`] renders and writes the results in
//! input order.

mod input;
mod output;
mod worker;

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use bb_core::{Ctx, Options, Plan, Recipe, State, Value, dsl};
use futures::{Stream, StreamExt};

use input::{Item, Source, Stdin, display_name, read_file_list};
use output::{Out, Render, Rendered, Sink, write_in_place};
use worker::{Worker, WorkerSetup, run_parallel};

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

impl RunArgs {
    /// `bytebaker run`'s arguments as given by `flags` alone, such as those on
    /// a recipe's `#!` line.
    pub fn from_flags(flags: &[String]) -> Result<RunArgs, clap::Error> {
        use clap::{Args as _, FromArgMatches as _};
        let cmd = RunArgs::augment_args(clap::Command::new("bytebaker run")).no_binary_name(true);
        RunArgs::from_arg_matches(&cmd.try_get_matches_from(flags)?)
    }
}

pub fn parse_var(s: &str) -> Result<(String, String), String> {
    let (k, v) = s.split_once('=').ok_or("expected NAME=VALUE")?;
    if !dsl::valid_var_name(k) {
        return Err(format!("invalid variable name {k:?}"));
    }
    Ok((k.to_string(), v.to_string()))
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

    let sink = if a.in_place || a.out_dir.is_some() {
        Sink::Files(vec![Vec::new(); inputs.len()])
    } else {
        let flush_each = a.line_buffered || std::io::stdout().is_terminal();
        Sink::Stdout { out: std::io::BufWriter::with_capacity(1 << 16, std::io::stdout().lock()), flush_each }
    };

    let Finished { code, out, completed } = execute(&a, recipe, &inputs, Stdin::Real, sink, None).await?;
    if !completed {
        return Ok(code);
    }
    let Out { mut sink, failed_files, stopped, reached, .. } = out;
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
    Ok(code)
}

/// What running a recipe on `data` as stdin gave (see [`run_captured`]).
pub struct Captured {
    pub output: Vec<u8>,
    /// Errors from failing records.
    pub errors: Vec<String>,
}

/// Run a recipe on `data` in place of stdin and keep its output, exactly as
/// `bytebaker run` would write it. Flags in `a` that read or write other
/// files are ignored.
pub async fn run_captured(a: &RunArgs, recipe: Recipe, data: Vec<u8>) -> Result<Captured> {
    let inputs = [PathBuf::from("-")];
    let sink = Sink::Files(vec![Vec::new()]);
    let done = execute(a, recipe, &inputs, Stdin::Data(data), sink, Some(Vec::new())).await?;
    let output = match done.out.sink {
        Sink::Files(mut bufs) => bufs.swap_remove(0),
        Sink::Stdout { .. } => unreachable!("captured into a buffer"),
    };
    Ok(Captured { output, errors: done.out.errors.unwrap_or_default() })
}

/// The byte records are split at, or `None` to read inputs whole.
fn source_delim(a: &RunArgs) -> Option<u8> {
    if a.null {
        Some(0)
    } else if a.lines {
        Some(b'\n')
    } else {
        None
    }
}

struct Finished {
    code: ExitCode,
    out: Out,
    /// False when an error or a closed stdout ended the run early.
    completed: bool,
}

/// Run `recipe` over `inputs`, writing results to `sink`. Doesn't look at
/// the recipe, input or output file arguments in `a`.
async fn execute(
    a: &RunArgs,
    recipe: Recipe,
    inputs: &[PathBuf],
    stdin: Stdin,
    sink: Sink,
    errors: Option<Vec<String>>,
) -> Result<Finished> {
    let record_mode = a.lines || a.null;
    let sep: &[u8] = if a.null { b"\0" } else { b"\n" };
    let source = Source::new(inputs, source_delim(a), stdin);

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
        errors,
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

    let prefilter = source_delim(a).and_then(|d| plan.prefilter(d));
    if parallel {
        let source = source.into_sync(prefilter);
        let setup = WorkerSetup { recipe, opts: opts.clone(), vars: a.vars.clone(), files, render };
        if let Some(code) = run_parallel(threads, setup, source, &mut out)? {
            return Ok(Finished { code, out, completed: false });
        }
    } else {
        // A slurped run is one record with no file of its own.
        let files = if a.slurp { vec![String::new()] } else { files };
        let worker = Worker::new(plan, Ctx::with_options(opts.clone()), &a.vars, &files, render, state.clone());
        let worker = &worker;
        if !a.slurp && worker.plan.is_sync() {
            // No async ops: read with std I/O and complete each record
            // immediately, in a plain loop (a stream costs more per record).
            for r in source.into_sync(prefilter) {
                if let Some(code) = out.handle(worker.run_sync(r?))? {
                    return Ok(Finished { code, out, completed: false });
                }
                if out.stopped {
                    break; // no more records are read
                }
            }
        } else {
            let mut stream: Pin<Box<dyn Stream<Item = Result<Rendered>>>> = if a.slurp {
                let items: Vec<Item> =
                    source.into_stream().collect::<Vec<_>>().await.into_iter().collect::<Result<_>>()?;
                let value = Value::List(items.into_iter().map(|i| i.value).collect());
                Box::pin(futures::stream::once(async move { Ok(worker.run_gathered(value, inputs).await) }))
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
                    return Ok(Finished { code, out, completed: false });
                }
                if out.stopped {
                    break; // records in flight are dropped, and no more are read
                }
            }
        }
    }
    if let Some(tail) = tail {
        let values = std::mem::take(&mut out.collected);
        let render = Render { collect: false, ..render };
        let worker = Worker::new(tail, Ctx::with_options(opts), &a.vars, &[String::new()], render, state);
        if let Some(code) = out.handle(worker.run_gathered(Value::List(values), inputs).await)? {
            return Ok(Finished { code, out, completed: false });
        }
    }
    let code = if out.failed > 0 { ExitCode::from(2) } else { ExitCode::SUCCESS };
    Ok(Finished { code, out, completed: true })
}
