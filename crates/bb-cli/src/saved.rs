//! Saved recipes: `.bbk` files in a recipes directory, run as
//! `bytebaker run @name` and listed with `bytebaker recipes`.
//!
//! The files are the web UI's `.bbk` downloads as they are: a shebang whose
//! flags (`--lines`) apply when the recipe is run by name, and `# var
//! name=value` header lines giving variable defaults.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use bb_core::{dsl, library};
use clap::{CommandFactory, FromArgMatches};

use crate::run::RunArgs;

/// The recipes directory: `$BYTEBAKER_RECIPES`, else
/// `$XDG_CONFIG_HOME/byte-baker/recipes`, else `~/.config/byte-baker/recipes`.
pub fn recipes_dir() -> Result<PathBuf> {
    let var = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(d) = var("BYTEBAKER_RECIPES") {
        return Ok(d);
    }
    let config = var("XDG_CONFIG_HOME")
        .or_else(|| var("HOME").map(|h| h.join(".config")))
        .context("can't find the recipes directory: set HOME or BYTEBAKER_RECIPES")?;
    Ok(config.join("byte-baker").join("recipes"))
}

/// The file for saved recipe `name`: `name`, `name.bbk`, or the file name the
/// web UI gives a recipe called `name` (`"my recipe"` -> `my-recipe.bbk`).
fn resolve_in(dir: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty() {
        bail!("`@` needs a recipe name, e.g. bytebaker run @decode");
    }
    let candidates = [name.to_string(), format!("{name}.bbk"), format!("{}.bbk", dsl::script_stem(name))];
    candidates
        .iter()
        .map(|c| dir.join(c))
        .find(|p| p.is_file())
        .with_context(|| format!("no saved recipe {name:?} in {} (see `bytebaker recipes`)", dir.display()))
}

/// A recipe argument as a path: `@name` is looked up among the saved recipes.
pub fn resolve(path: &Path) -> Result<PathBuf> {
    match path.to_str().and_then(|p| p.strip_prefix('@')) {
        Some(name) => resolve_in(&recipes_dir()?, name),
        None => Ok(path.to_path_buf()),
    }
}

/// Saved recipes in `dir`, sorted by name (case-insensitively).
fn list_in(dir: &Path) -> Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "bbk") && p.is_file())
        .collect();
    files.sort_by_key(|p| (stem(p).to_lowercase(), stem(p)));
    Ok(files)
}

fn stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// For `bytebaker run @name ...`: point the recipe argument at the saved file
/// and apply the flags on its shebang line, as running the file directly
/// would. The user's own flags win over the shebang's.
pub fn expand_run(mut a: RunArgs) -> Result<RunArgs> {
    let Some(name) = (a.expr.is_none()).then(|| a.args.first()).flatten().and_then(|p| p.to_str()?.strip_prefix('@'))
    else {
        return Ok(a);
    };
    let path = resolve_in(&recipes_dir()?, name)?;
    let src = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let flags = dsl::shebang_args(&src);
    if !flags.is_empty() {
        a = reparse_with_defaults(&flags)?;
    }
    a.args[0] = path;
    Ok(a)
}

/// Parse `bytebaker run` again with `defaults` placed before the user's flags.
fn reparse_with_defaults(defaults: &[String]) -> Result<RunArgs> {
    let mut argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let at = argv.iter().position(|a| a == "run").context("`run` not found on the command line")?;
    argv.splice(at + 1..at + 1, defaults.iter().map(Into::into));
    let cmd = crate::Cli::command().mut_subcommand("run", |c| c.args_override_self(true));
    let matches = cmd.try_get_matches_from(argv).context("flags on the saved recipe's #! line")?;
    match crate::Cli::from_arg_matches(&matches)?.cmd {
        crate::Cmd::Run(a) => Ok(a),
        _ => unreachable!("re-parsed a run command"),
    }
}

#[derive(clap::Args)]
pub struct RecipesArgs {
    /// Print this saved recipe instead of listing them all.
    name: Option<String>,
    /// Print the recipes directory and exit.
    #[arg(long, conflicts_with_all = ["name", "import", "names"])]
    dir: bool,
    /// Print just the names (`@name`), one per line, for scripts and shell completion.
    #[arg(long, conflicts_with_all = ["name", "import"])]
    names: bool,
    /// Copy `.bbk` files, or a library export from the web UI (JSON), into the
    /// recipes directory.
    #[arg(long, num_args = 1.., value_name = "FILE", conflicts_with = "name")]
    import: Vec<PathBuf>,
    /// With --import, replace saved recipes that differ.
    #[arg(long, requires = "import")]
    force: bool,
}

pub const RECIPES_HELP: &str = r#"Saved recipes are .bbk files in the recipes directory: $BYTEBAKER_RECIPES, else
$XDG_CONFIG_HOME/byte-baker/recipes, else ~/.config/byte-baker/recipes. Run one with
`bytebaker run @name`; flags on its #! line (like --lines) and `# var name=value`
header lines apply as defaults. Downloads from the web UI's Saved tab work as they are.

Examples:
  bytebaker recipes                         list saved recipes
  bytebaker recipes decode                  print one
  bytebaker recipes --names                 just the names, for scripts
  bytebaker recipes --import ~/Downloads/byte-baker-recipes.json
  bytebaker run @decode --lines input.txt"#;

pub fn cmd_recipes(a: RecipesArgs) -> Result<ExitCode> {
    let dir = recipes_dir()?;
    if a.dir {
        return crate::emit(&format!("{}\n", dir.display()));
    }
    if a.names {
        let names: String = list_in(&dir)?.iter().map(|p| format!("@{}\n", stem(p))).collect();
        return crate::emit(&names);
    }
    if let Some(name) = &a.name {
        let path = resolve_in(&dir, name.strip_prefix('@').unwrap_or(name))?;
        return crate::emit(&std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?);
    }
    if !a.import.is_empty() {
        return import(&dir, &a.import, a.force);
    }
    crate::emit(&listing(&dir)?)
}

fn listing(dir: &Path) -> Result<String> {
    let files = list_in(dir)?;
    if files.is_empty() {
        return Ok(format!(
            "No saved recipes in {}.\nSave .bbk files there, or import downloads from the web UI with `bytebaker recipes --import FILE`.\n",
            dir.display()
        ));
    }
    let width = files.iter().map(|p| stem(p).chars().count()).max().unwrap_or(0) + 1;
    let mut s = String::new();
    for p in &files {
        let name = format!("@{}", stem(p));
        let line = match std::fs::read_to_string(p) {
            Err(e) => format!("(can't read: {e})"),
            Ok(src) => match dsl::parse(&src) {
                Err(d) => format!("(error at {d})"),
                Ok(_) => {
                    let flags = dsl::shebang_args(&src);
                    let flags = if flags.is_empty() { String::new() } else { format!("[{}] ", flags.join(" ")) };
                    format!("{flags}{}", library::summary(&src, 70))
                }
            },
        };
        writeln!(s, "{name:<width$}  {line}")?;
    }
    Ok(s)
}

/// What importing one recipe did.
#[derive(Debug, PartialEq)]
enum Imported {
    Added,
    Replaced,
    Unchanged,
    /// A different recipe already has this name (and --force wasn't given).
    Conflict,
}

fn import(dir: &Path, files: &[PathBuf], force: bool) -> Result<ExitCode> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut conflicts = 0;
    for file in files {
        let text = std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
        for (stem, script) in scripts_from(file, &text)? {
            let target = dir.join(format!("{stem}.bbk"));
            let what = write_script(&target, &script, force)?;
            let msg = match what {
                Imported::Added => "added",
                Imported::Replaced => "replaced",
                Imported::Unchanged => "unchanged",
                Imported::Conflict => {
                    conflicts += 1;
                    "skipped: a different recipe has this name (--force replaces it)"
                }
            };
            eprintln!("@{stem}: {msg}");
        }
    }
    Ok(if conflicts > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}

/// The recipes in a `.bbk` file or a web UI library export, as `(file stem,
/// script)` pairs. A `.bbk` file is kept byte for byte.
fn scripts_from(file: &Path, text: &str) -> Result<Vec<(String, String)>> {
    if !library::is_bundle(text) {
        dsl::parse(text).map_err(|d| anyhow::anyhow!("{}:{d}", file.display()))?;
        return Ok(vec![(dsl::script_stem(&stem(file)), text.to_string())]);
    }
    let (saved, skipped) = library::parse_bundle(text).map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?;
    for note in skipped {
        eprintln!("{}: {note}", file.display());
    }
    Ok(saved.iter().map(|s| (dsl::script_stem(&s.name), s.script())).collect())
}

fn write_script(target: &Path, script: &str, force: bool) -> Result<Imported> {
    let what = match std::fs::read_to_string(target) {
        Ok(old) if old == script => return Ok(Imported::Unchanged),
        Ok(_) if !force => return Ok(Imported::Conflict),
        Ok(_) => Imported::Replaced,
        Err(_) => Imported::Added,
    };
    std::fs::write(target, script).with_context(|| format!("writing {}", target.display()))?;
    Ok(what)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bb-saved-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn resolves_names_like_the_web_ui() {
        let d = tmp("resolve");
        std::fs::write(d.join("my-recipe.bbk"), "upper\n").unwrap();
        std::fs::write(d.join("plain"), "lower\n").unwrap();
        assert_eq!(resolve_in(&d, "my-recipe").unwrap(), d.join("my-recipe.bbk"));
        assert_eq!(resolve_in(&d, "my-recipe.bbk").unwrap(), d.join("my-recipe.bbk"));
        assert_eq!(resolve_in(&d, "my recipe").unwrap(), d.join("my-recipe.bbk"));
        assert_eq!(resolve_in(&d, "plain").unwrap(), d.join("plain"));
        assert!(resolve_in(&d, "nope").unwrap_err().to_string().contains("no saved recipe"));
        assert!(resolve_in(&d, "").is_err());
    }

    #[test]
    fn lists_sorted_with_flags_and_errors() {
        let d = tmp("list");
        std::fs::write(d.join("b.bbk"), "#!/usr/bin/env -S bytebaker run --lines\n# Decode.\nfrom_base64\n").unwrap();
        std::fs::write(d.join("A.bbk"), "upper | trim\n").unwrap();
        std::fs::write(d.join("bad.bbk"), "if {\n").unwrap();
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        let out = listing(&d).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3, "{out}");
        assert_eq!(lines[0], "@A    upper | trim");
        assert!(lines[1].starts_with("@b    [--lines] from_base64"), "{out}");
        assert!(lines[2].starts_with("@bad  (error at 1:"), "{out}");
        assert!(listing(&d.join("missing")).unwrap().starts_with("No saved recipes"));
    }

    #[test]
    fn imports_bundles_and_scripts() {
        let d = tmp("import");
        let bundle = r#"{"byte-baker":"recipes","version":1,"recipes":[
            {"name":"Decode it","recipe":"from_base64\n","per_line":true,"vars":[["host","a b"],["bad-name","x"]]},
            {"name":"","recipe":"upper\n"},
            {"name":"broken","recipe":"if {"}]}"#;
        let scripts = scripts_from(Path::new("lib.json"), bundle).unwrap();
        assert_eq!(
            scripts,
            [(
                "Decode-it".to_string(),
                "#!/usr/bin/env -S bytebaker run --lines\n# var host=a b\nfrom_base64\n".into()
            )]
        );
        let target = d.join("Decode-it.bbk");
        assert_eq!(write_script(&target, &scripts[0].1, false).unwrap(), Imported::Added);
        assert_eq!(write_script(&target, &scripts[0].1, false).unwrap(), Imported::Unchanged);
        assert_eq!(write_script(&target, "upper\n", false).unwrap(), Imported::Conflict);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), scripts[0].1);
        assert_eq!(write_script(&target, "upper\n", true).unwrap(), Imported::Replaced);

        let bbk = "#!/usr/bin/env -S bytebaker run\n# keep me\nupper\n";
        assert_eq!(scripts_from(Path::new("/x/My one.bbk"), bbk).unwrap(), [("My-one".to_string(), bbk.to_string())]);
        assert!(scripts_from(Path::new("bad.bbk"), "if {").is_err());
        assert!(scripts_from(Path::new("x.json"), "{\"a\":1}").is_err());
    }
}
