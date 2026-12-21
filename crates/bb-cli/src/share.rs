//! `bytebaker share`: print a link that opens a recipe in the web app.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use bb_core::share::{Input, LONG_LINK, MAX_SHARED_INPUT, Shared, link};
use bb_core::{Recipe, dsl};

use crate::run::{RunArgs, parse_var};

/// The public web app, next to the project's home page.
const APP_URL: &str = concat!(env!("CARGO_PKG_HOMEPAGE"), "app/");

#[derive(clap::Args)]
pub struct ShareArgs {
    /// Recipe file, or @NAME for a saved recipe.
    #[arg(required_unless_present = "expr", conflicts_with = "expr")]
    recipe: Option<PathBuf>,
    /// Inline recipe (instead of a recipe file).
    #[arg(short = 'e', long = "expr", value_name = "DSL")]
    expr: Option<String>,
    /// Set a variable in the link (repeatable). Wins over the recipe's `# var` lines.
    #[arg(short = 'v', long = "var", value_name = "NAME=VALUE", value_parser = parse_var)]
    vars: Vec<(String, String)>,
    /// Turn on per-line mode, as a recipe with `--lines` on its #! line does.
    #[arg(short, long)]
    lines: bool,
    /// Put this file's contents (`-` for stdin, up to 1 MiB) in the link as the input.
    #[arg(short, long, value_name = "FILE")]
    input: Option<PathBuf>,
    /// The web app's address, for a fork or mirror.
    #[arg(long, value_name = "URL", env = "BYTEBAKER_APP_URL", default_value = APP_URL)]
    url: String,
}

pub const SHARE_HELP: &str = r#"The link holds the recipe, its variables and settings, and nothing is uploaded: the
data is after the `#`, which browsers don't send to the server. Anyone with the link
can read all of it, including keys written in the recipe and any --input. Comments
aren't kept.

Examples:
  bytebaker share examples/decode.bbk
  bytebaker share @decode --input sample.txt
  bytebaker share -le 'where contains("ERROR")'
  BYTEBAKER_APP_URL=https://tools.example.com/app/ bytebaker share @decode"#;

pub fn cmd_share(a: ShareArgs) -> Result<ExitCode> {
    let (recipe, src): (Recipe, String) = match (&a.expr, &a.recipe) {
        (Some(e), _) => (dsl::parse(e).map_err(|d| anyhow::anyhow!("-e:{d}"))?, e.clone()),
        (None, Some(p)) => crate::load_recipe_source(&crate::saved::resolve(p)?)?,
        (None, None) => bail!("no recipe given"),
    };
    let flags = RunArgs::from_flags(&dsl::shebang_args(&src)).context("flags on the recipe's #! line")?;
    if flags.slurp || flags.null {
        eprintln!("bytebaker: note: the web app has no --slurp or --null, so this recipe may behave differently there");
    }
    let shared = Shared {
        recipe: dsl::print(&recipe),
        per_line: a.lines || flags.lines || flags.null,
        vars: merge_vars([dsl::header_vars(&src), flags.vars, a.vars]),
        input: a.input.as_deref().map(read_input).transpose()?,
    };
    let url = link(&a.url, &shared);
    if url.len() > LONG_LINK {
        eprintln!("bytebaker: note: the link has {} characters; some apps may cut it off", url.len());
    }
    crate::emit(&format!("{url}\n"))
}

/// Later values win; each name keeps its first position.
fn merge_vars(sources: [Vec<(String, String)>; 3]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for (k, v) in sources.into_iter().flatten() {
        match out.iter_mut().find(|(name, _)| *name == k) {
            Some(old) => old.1 = v,
            None => out.push((k, v)),
        }
    }
    out
}

fn read_input(path: &Path) -> Result<Input> {
    let stdin = path == Path::new("-");
    let mut bytes = vec![];
    let reader: Box<dyn Read> = if stdin {
        Box::new(std::io::stdin())
    } else {
        Box::new(std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?)
    };
    // One byte over the limit is enough to know it's too big.
    let limit = MAX_SHARED_INPUT as u64 + 1;
    reader.take(limit).read_to_end(&mut bytes).with_context(|| format!("reading {}", path.display()))?;
    if bytes.len() > MAX_SHARED_INPUT {
        bail!("{}: inputs over 1 MiB can't go in a link", path.display());
    }
    Ok(match String::from_utf8(bytes) {
        Ok(text) => Input::Text(text),
        Err(e) => {
            let name = path.file_name().filter(|_| !stdin).map_or("stdin".into(), |n| n.to_string_lossy().into_owned());
            Input::File { name, bytes: e.into_bytes() }
        }
    })
}
