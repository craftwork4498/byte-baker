//! `bytebaker share`: print a link that opens a recipe in the web app.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use bb_core::share::{Input, LONG_LINK, MAX_SHARED_INPUT, Shared, link};
use bb_core::{Recipe, dsl};

use crate::run::{RunArgs, parse_var};

/// The web app's address when neither --url nor `BYTEBAKER_APP_URL` gives
/// one: `app/` under `SITE_URL` if that was set when bytebaker was built (as
/// it is for the site), else under the project's home page.
fn default_app_url() -> String {
    app_url(option_env!("SITE_URL"))
}

fn app_url(site: Option<&str>) -> String {
    let site = site.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(env!("CARGO_PKG_HOMEPAGE"));
    format!("{}/app/", site.trim_end_matches('/'))
}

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
    /// The default is the recipe's `# input:` line, if it has one.
    #[arg(short, long, value_name = "FILE")]
    input: Option<PathBuf>,
    /// Without an `# input:` line, use the input of the recipe's first `# expect:` test.
    #[arg(long, conflicts_with = "input")]
    example: bool,
    /// Leave out the recipe's `# input:` line.
    #[arg(long, conflicts_with_all = ["input", "example"])]
    no_input: bool,
    /// The web app's address, for a fork or mirror.
    #[arg(long, value_name = "URL", env = "BYTEBAKER_APP_URL", default_value_t = default_app_url())]
    url: String,
}

pub const SHARE_HELP: &str = r##"The link holds the recipe, its variables and settings, and nothing is uploaded: the
data is after the `#`, which browsers don't send to the server. Anyone with the link
can read all of it, including the input and any keys written in the recipe. Comments
aren't kept, but an example input at the top of the recipe goes in the link:

  # input: some text
  # input: "line 1\nline 2"

Examples:
  bytebaker share examples/decode.bbk
  bytebaker share @decode --input sample.txt
  bytebaker share -le 'where contains("ERROR")'
  BYTEBAKER_APP_URL=https://tools.example.com/app/ bytebaker share @decode"##;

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
    let input = match &a.input {
        Some(p) => Some(read_input(p)?),
        None if a.no_input => None,
        None => example_input(&src, a.example).with_context(|| match &a.recipe {
            Some(p) => p.display().to_string(),
            None => "-e".into(),
        })?,
    };
    let shared = Shared {
        recipe: dsl::print(&recipe),
        per_line: a.lines || flags.lines || flags.null,
        vars: merge_vars([dsl::header_vars(&src), flags.vars, a.vars]),
        input,
    };
    // An empty BYTEBAKER_APP_URL counts as unset.
    let base = if a.url.is_empty() { default_app_url() } else { a.url };
    let url = link(&base, &shared);
    if url.len() > LONG_LINK {
        eprintln!("bytebaker: note: the link has {} characters; some apps may cut it off", url.len());
    }
    crate::emit(&format!("{url}\n"))
}

/// The recipe's `# input:` line, or with `from_tests` its first test's input.
fn example_input(src: &str, from_tests: bool) -> Result<Option<Input>> {
    let mut text = dsl::header_input(src)?;
    if text.is_none() && from_tests {
        text = dsl::expectations(src)?.into_iter().next().map(|t| t.input);
        if text.is_none() {
            bail!("no example input: add an `# input:` or `# expect:` line at the top of the recipe");
        }
    }
    if text.as_ref().is_some_and(|t| t.len() > MAX_SHARED_INPUT) {
        bail!("the example input is over 1 MiB, which can't go in a link (--no-input leaves it out)");
    }
    Ok(text.map(Input::Text))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_url_sets_the_default() {
        assert_eq!(app_url(Some("https://tools.example.com/bb")), "https://tools.example.com/bb/app/");
        assert_eq!(app_url(Some("http://localhost:8080/")), "http://localhost:8080/app/");
        for unset in [None, Some(""), Some(" ")] {
            assert_eq!(app_url(unset), "https://craftwork4498.github.io/byte-baker/app/");
        }
    }
}
