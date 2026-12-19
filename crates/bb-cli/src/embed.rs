//! Running a recipe that is compiled into a standalone program.

use std::process::ExitCode;

use bb_core::dsl;
use clap::{Args as _, FromArgMatches as _};

use crate::run::RunArgs;

/// A recipe built into a program, normally produced by `bb_macros::main!`.
pub struct Embedded {
    /// Program name, used in `--help` and error messages.
    pub name: &'static str,
    /// Recipe source (already validated at compile time by the macro).
    pub source: &'static str,
    /// Flags applied before the user's own, taken from the recipe's
    /// `#!/usr/bin/env -S bytebaker run ...` line (e.g. `--lines`, `-j 20`).
    pub default_args: &'static [&'static str],
}

#[derive(clap::Parser)]
struct EmbeddedCli {
    #[command(flatten)]
    run: RunArgs,
    /// Print the built-in recipe and exit.
    #[arg(long)]
    print_recipe: bool,
}

/// The recipe's leading comment block (after any shebang), without `# `.
fn header(source: &str) -> Vec<&str> {
    source
        .lines()
        .skip_while(|l| l.starts_with("#!"))
        .take_while(|l| l.starts_with('#'))
        .map(|l| l.trim_start_matches('#').strip_prefix(' ').unwrap_or(l.trim_start_matches('#')))
        .collect()
}

/// Entry point for a program with a built-in recipe: accepts the same flags
/// as `bytebaker run`, and every positional argument is an input.
pub fn run_embedded(e: Embedded) -> ExitCode {
    let recipe = match dsl::parse(e.source) {
        Ok(r) => r,
        Err(d) => {
            eprintln!("{}: built-in recipe: {d}", e.name);
            return ExitCode::FAILURE;
        }
    };
    let header = header(e.source);
    let mut cmd = EmbeddedCli::augment_args(clap::Command::new(e.name))
        .version(env!("CARGO_PKG_VERSION"))
        // A user flag overrides the same flag from the recipe's defaults.
        .args_override_self(true)
        // The recipe is built in: positionals are inputs and there is no -e.
        .mut_arg("args", |a| a.value_name("INPUT").help("Input files (default: stdin). `-` is stdin."))
        .mut_arg("expr", |a| a.hide(true))
        .after_help(match e.default_args {
            [] => "Built with Byte Baker.".to_owned(),
            d => format!("Built with Byte Baker. Default flags: {}", d.join(" ")),
        });
    if let Some(first) = header.first() {
        cmd = cmd.about(first.to_string()).long_about(header.join("\n"));
    }
    let argv = std::iter::once(e.name.into())
        .chain(e.default_args.iter().map(|s| (*s).into()))
        .chain(std::env::args_os().skip(1));
    let matches = cmd.clone().get_matches_from::<_, std::ffi::OsString>(argv);
    let mut cli = match EmbeddedCli::from_arg_matches(&matches) {
        Ok(c) => c,
        Err(err) => err.exit(),
    };
    // `# var name=value` header lines are defaults; -v wins.
    cli.run.vars.splice(0..0, dsl::header_vars(e.source));
    if cli.run.expr.is_some() {
        clap::Error::raw(clap::error::ErrorKind::ArgumentConflict, "-e/--expr can't be used: the recipe is built in\n")
            .with_cmd(&cmd)
            .exit();
    }
    if cli.print_recipe {
        print!("{}", e.source);
        return ExitCode::SUCCESS;
    }
    match crate::block_on(crate::run::cmd_run(cli.run, Some(recipe))) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("{}: {err:#}", e.name);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_comment() {
        let src = "#!/usr/bin/env -S bytebaker run --lines -j 20\n# Check things.\n# More detail.\n\nupper\n";
        assert_eq!(header(src), ["Check things.", "More detail."]);
    }
}
