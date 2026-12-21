//! `bytebaker`: run Byte Baker recipes over files and stdin.
//!
//! The binary is a thin wrapper around [`main`]. [`run_embedded`] runs a
//! recipe compiled into a standalone program (see `bytebaker build` and the
//! `bb-macros` crate).
//!
//! With the default `mimalloc` feature, this crate sets mimalloc as the
//! global allocator.

/// Records are read on one thread and freed on another when `bytebaker run` uses
/// worker threads; mimalloc handles that several times faster than glibc's
/// malloc. Turn off the `mimalloc` feature to keep the system allocator.
#[cfg(feature = "mimalloc")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod build;
mod docs;
mod embed;
mod run;
mod saved;
mod share;

pub use embed::{Embedded, run_embedded};

use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use bb_core::registry::{ArgKind, Dflt};
use bb_core::{Category, Recipe, Value, dsl, registry};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "bytebaker", version, about = "Byte Baker: run data-processing recipes")]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) cmd: Cmd,
}

#[derive(Subcommand)]
pub(crate) enum Cmd {
    /// Run a recipe over inputs (files, or stdin when none are given).
    /// `@name` as the recipe runs a saved recipe (see `bytebaker recipes`).
    #[command(after_help = RUN_EXAMPLES)]
    Run(run::RunArgs),
    /// Parse and validate a recipe.
    Check {
        recipe: PathBuf,
        /// Print the recipe in canonical form.
        #[arg(long)]
        fmt: bool,
        /// Rewrite the file in canonical form.
        #[arg(long, short)]
        write: bool,
    },
    /// List operations, or describe one.
    Ops {
        name: Option<String>,
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
        /// Write the Markdown operation reference (used by the mdbook) into DIR.
        #[arg(long, value_name = "DIR", conflicts_with_all = ["name", "json"])]
        markdown: Option<PathBuf>,
    },
    /// Compile a recipe into a standalone program (needs a Rust toolchain).
    #[command(after_help = BUILD_HELP)]
    Build(build::BuildArgs),
    /// List saved recipes (run them with `bytebaker run @name`), or import them.
    #[command(after_help = saved::RECIPES_HELP)]
    Recipes(saved::RecipesArgs),
    /// Print a link that opens a recipe in the web app.
    #[command(after_help = share::SHARE_HELP)]
    Share(share::ShareArgs),
}

const BUILD_HELP: &str = r#"The program takes the same flags as `bytebaker run` (every positional argument is an
input), uses the flags on the recipe's `#!/usr/bin/env -S bytebaker run ...` line as
defaults, and shows the recipe's header comment in --help. `--print-recipe`
prints the recipe it was built from.

Example:
  bytebaker build examples/passcheck.bbk && ./passcheck -j 16 wordlist.txt"#;

const RUN_EXAMPLES: &str = r#"Variables: $file, $name (basename), $line, $index; $files with --slurp; $error in catch.
Lists print one item per line (use --json for JSON).

Examples:
  grep -n ERROR *.log      bytebaker run -le 'where contains("ERROR") | format("{$file}:{$line}:{}")' *.log
  grep -o '[0-9.]+'        bytebaker run -le 'regex_extract(r"\d+(\.\d+)?")' data.txt
  sed -i 's/foo/bar/g'     bytebaker run -i -le 'replace("foo", with="bar")' *.txt
  awk '{print $2, $1}'     bytebaker run -le 'fields | format("{1} {0}")' data.txt
  awk '{s+=$3} END{print s}'  bytebaker run -sle 'map { fields | get("2") } | sum' data.txt
  tr ' ' '\n' | sort | uniq -c | sort -rn
                           bytebaker run -e 'fields | frequencies | map { format("{count} {value}") }' words.txt
  find . -name '*.gz' -print0 | bytebaker run -0 -f - -e 'gunzip | sha256 | format("{} {$file}")'
  xargs -P8 dig +short     bytebaker run -j8 --allow-exec -le 'exec("dig +short {}")' hosts.txt"#;

pub(crate) fn load_recipe(path: &Path) -> Result<Recipe> {
    load_recipe_source(path).map(|(r, _)| r)
}

/// A recipe file, parsed, with its source text.
pub(crate) fn load_recipe_source(path: &Path) -> Result<(Recipe, String)> {
    let src = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let recipe = dsl::parse(&src).map_err(|d| anyhow::anyhow!("{}:{d}", path.display()))?;
    Ok((recipe, src))
}

/// Entry point of the `bytebaker` binary.
pub fn main() -> ExitCode {
    let cli = Cli::parse();
    let res = match cli.cmd {
        Cmd::Run(a) => saved::expand_run(a).and_then(|a| block_on(run::cmd_run(a, None))),
        Cmd::Recipes(a) => saved::cmd_recipes(a),
        Cmd::Share(a) => share::cmd_share(a),
        Cmd::Check { recipe, fmt, write } => cmd_check(&recipe, fmt, write),
        Cmd::Ops { markdown: Some(dir), .. } => docs::write_markdown(&dir).map(|()| ExitCode::SUCCESS),
        Cmd::Ops { name, json, .. } => cmd_ops(name.as_deref(), json),
        Cmd::Build(a) => build::cmd_build(a),
    };
    match res {
        Ok(code) => code,
        Err(e) => {
            eprintln!("bytebaker: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// Drive a future on a single-threaded tokio runtime.
pub(crate) fn block_on<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime").block_on(f)
}

fn cmd_check(path: &Path, fmt: bool, write: bool) -> Result<ExitCode> {
    let recipe = load_recipe(path)?;
    let printed = dsl::print(&recipe);
    if write {
        let src = std::fs::read_to_string(path)?;
        // Keep a leading shebang / comment header.
        let header: String = src.lines().take_while(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
        std::fs::write(path, format!("{header}{printed}"))?;
    } else if fmt {
        print!("{printed}");
    } else {
        eprintln!("{}: ok ({} top-level steps)", path.display(), recipe.steps.len());
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_ops(name: Option<&str>, json: bool) -> Result<ExitCode> {
    let reg = registry();
    let mut s = String::new();
    if let Some(name) = name {
        let op = reg.lookup(name)?;
        if json {
            writeln!(s, "{}", serde_json::to_string_pretty(op)?)?;
            return emit(&s);
        }
        writeln!(s, "{}  [{}]  {} -> {}\n\n  {}\n", op.name, op.category, op.input, op.output, op.description)?;
        if !op.args.is_empty() {
            writeln!(s, "arguments:")?;
            for a in op.args {
                let dflt = match a.default {
                    Dflt::Required => "required".to_string(),
                    d => format!("default {}", dsl::literal(&d.to_value().unwrap_or(Value::Null))),
                };
                let kind = match a.kind {
                    ArgKind::Choice(c) => c.join("|"),
                    _ => a.kind_name(),
                };
                writeln!(s, "  {:<12} {:<16} {:<18} {}", a.name, kind, dflt, a.help)?;
            }
        }
        return emit(&s);
    }
    if json {
        let all: Vec<_> = reg.iter().collect();
        writeln!(s, "{}", serde_json::to_string_pretty(&all)?)?;
        return emit(&s);
    }
    for cat in Category::ALL {
        writeln!(s, "{cat}:")?;
        for op in reg.by_category(*cat) {
            writeln!(s, "  {:<16} {}", op.name, op.description)?;
        }
        writeln!(s)?;
    }
    writeln!(
        s,
        "control flow: if/elif/else, where <cond>, skip, fork {{ branch {{..}} }}, map {{..}}, filter <cond>, try {{..}} catch {{..}}\nvariables: $name reads a variable (save(\"name\") sets one); {{$name}} in templates"
    )?;
    emit(&s)
}

/// Write to stdout, treating a closed pipe (e.g. `| head`) as success.
pub(crate) fn emit(s: &str) -> Result<ExitCode> {
    match std::io::stdout().write_all(s.as_bytes()) {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(ExitCode::SUCCESS),
    }
}
