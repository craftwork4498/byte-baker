//! `bytebaker check`: validate and format recipes, and run their tests.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use bb_core::dsl::{self, Expectation};
use bb_core::{Recipe, Value};

use crate::run::{RunArgs, run_captured};

#[derive(clap::Args)]
pub struct CheckArgs {
    /// Recipe files, or @NAME for saved recipes.
    #[arg(required = true, value_name = "RECIPE")]
    recipes: Vec<PathBuf>,
    /// Print the recipe in canonical form.
    #[arg(long)]
    fmt: bool,
    /// Rewrite the file in canonical form, keeping its header and comments.
    #[arg(long, short)]
    write: bool,
    /// Run the recipe's tests: `# expect: INPUT => OUTPUT` lines at its top.
    #[arg(long, conflicts_with_all = ["fmt", "write"])]
    test: bool,
    /// With --test, let recipes use the network.
    #[arg(long, requires = "test")]
    allow_net: bool,
    /// With --test, let the exec operation run local programs.
    #[arg(long, requires = "test")]
    allow_exec: bool,
}

pub const CHECK_HELP: &str = r##"Tests are comment lines at the top of a recipe:

  #!/usr/bin/env -S bytebaker run --lines
  # expect: aGk= => HI
  # expect: "aGk=\naGV5" => "HI\nHEY"
  # expect: "" =>
  where length
  from_base64 | upper

Each input is run as `bytebaker run` would run it from stdin, with the flags on the #!
line. Put text in quotes, as in recipes, if it has line breaks or outer spaces.
Nothing after `=>` means no output (the record is dropped). A line break at the end of
the output doesn't matter. Network operations and exec are off unless you allow them.

Examples:
  bytebaker check decode.bbk
  bytebaker check --test recipes/*.bbk
  bytebaker check --write decode.bbk"##;

pub fn cmd_check(a: CheckArgs) -> Result<ExitCode> {
    let (mut total, mut failed) = (0, 0);
    for path in &a.recipes {
        let path = &crate::saved::resolve(path)?;
        let (recipe, src) = crate::load_recipe_source(path)?;
        if a.test {
            let tests = dsl::expectations(&src).map_err(|d| anyhow::anyhow!("{}:{d}", path.display()))?;
            let bad = run_tests(path, &recipe, &src, &tests, &a)?;
            total += tests.len();
            failed += bad;
            match tests.len() {
                0 => eprintln!("{}: no tests (`# expect:` lines)", path.display()),
                n => eprintln!("{}: {} of {n} tests passed", path.display(), n - bad),
            }
            continue;
        }
        let printed = dsl::print(&recipe);
        if a.write {
            // Keep the header (shebang, description, tests) as it is, and a
            // blank line after it.
            let header = dsl::header(&src);
            let rest = &src[header.len()..];
            // (A header without a line break at its end is the whole file.)
            let blank_after = rest.trim_start_matches([' ', '\t', '\r']).starts_with('\n');
            let gap = if header.is_empty() || printed.starts_with('\n') {
                ""
            } else if !header.ends_with('\n') || blank_after {
                "\n"
            } else {
                ""
            };
            std::fs::write(path, format!("{header}{gap}{printed}"))
                .with_context(|| format!("writing {}", path.display()))?;
        } else if a.fmt {
            let _ = crate::emit(&printed)?;
        } else {
            let steps = recipe.steps.iter().filter(|n| !matches!(n, bb_core::Node::Comment { .. })).count();
            eprintln!("{}: ok ({steps} top-level steps)", path.display());
        }
    }
    if a.test && total == 0 {
        bail!("nothing was tested");
    }
    Ok(if failed > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}

/// Run a recipe's tests, print the failures, and return how many there were.
fn run_tests(path: &Path, recipe: &Recipe, src: &str, tests: &[Expectation], a: &CheckArgs) -> Result<usize> {
    let mut run = RunArgs::from_flags(&dsl::shebang_args(src))
        .with_context(|| format!("{}: flags on the #! line", path.display()))?;
    run.vars.splice(0..0, dsl::header_vars(src));
    // A recipe can't switch these on for itself.
    run.no_net = !a.allow_net;
    run.allow_exec = a.allow_exec;
    run.threads = 1;
    let mut failed = 0;
    for t in tests {
        let got = crate::block_on(run_captured(&run, recipe.clone(), t.input.clone().into_bytes()))
            .with_context(|| format!("{}:{}", path.display(), t.line))?;
        let sep = if run.null { b'\0' } else { b'\n' };
        let errors = if run.keep_going { &[][..] } else { &got.errors[..] };
        if errors.is_empty() && matches(&got.output, t.output.as_deref(), sep) {
            continue;
        }
        failed += 1;
        eprintln!("{}:{}: FAILED", path.display(), t.line);
        eprintln!("  input:    {}", show(t.input.as_bytes()));
        eprintln!("  expected: {}", t.output.as_ref().map_or("no output".into(), |o| show(o.as_bytes())));
        if errors.is_empty() || !got.output.is_empty() {
            let out = got.output.strip_suffix(&[sep]).unwrap_or(&got.output);
            eprintln!("  got:      {}", if got.output.is_empty() { "no output".into() } else { show(out) });
        }
        for e in &got.errors {
            eprintln!("  error:    {e}");
        }
    }
    Ok(failed)
}

/// Whether `got` is the expected output, give or take one separator at the end.
fn matches(got: &[u8], want: Option<&str>, sep: u8) -> bool {
    match want {
        None => got.is_empty(),
        Some(w) => got == w.as_bytes() || got.strip_suffix(&[sep]) == Some(w.as_bytes()),
    }
}

/// Output as a string literal that could go in an `# expect:` line, or as
/// hex when it isn't text.
fn show(data: &[u8]) -> String {
    match std::str::from_utf8(data) {
        Ok(s) => dsl::literal(&Value::Text(s.into())),
        Err(_) => {
            const MAX: usize = 64;
            let hex: Vec<String> = data.iter().take(MAX).map(|b| format!("{b:02x}")).collect();
            let more = if data.len() > MAX { " …" } else { "" };
            format!("{} bytes that aren't text: {}{more}", data.len(), hex.join(" "))
        }
    }
}
