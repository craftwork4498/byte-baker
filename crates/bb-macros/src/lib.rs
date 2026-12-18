//! Compile Byte Baker recipes into Rust programs.
//!
//! The recipe file is read and parsed **at compile time**, so a typo in a
//! recipe is a compile error that points at the recipe's line and column.
//! Paths are relative to the crate's `Cargo.toml` (`CARGO_MANIFEST_DIR`).
//!
//! ```ignore
//! // A standalone program that behaves like `bytebaker run passcheck.bbk`
//! // (needs `bb-cli` as a dependency):
//! bb_macros::main!("passcheck.bbk");
//!
//! // A recipe as a value, to run with bb_core (needs `bb-core`):
//! let recipe: bb_core::Recipe = bb_macros::recipe!("decode.bbk");
//! ```

use std::path::PathBuf;

use proc_macro::{TokenStream, TokenTree};

/// Generate `fn main` for a program with a built-in recipe. It accepts the
/// same flags as `bytebaker run` (every positional argument is an input), uses the
/// flags in the recipe's `#!... bytebaker run <flags>` line as defaults, and takes
/// its `--help` text from the recipe's header comment.
#[proc_macro]
pub fn main(input: TokenStream) -> TokenStream {
    expand(input, |path, src, track| {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "recipe".into());
        let args: Vec<String> = bb_core::dsl::shebang_args(src).iter().map(|a| format!("{a:?}")).collect();
        format!(
            "{track}\nfn main() -> ::std::process::ExitCode {{\n    \
             ::bb_cli::run_embedded(::bb_cli::Embedded {{ name: {name:?}, source: {src:?}, default_args: &[{}] }})\n}}",
            args.join(", ")
        )
    })
}

/// A recipe file as a `bb_core::Recipe` value, validated at compile time.
#[proc_macro]
pub fn recipe(input: TokenStream) -> TokenStream {
    expand(input, |_, src, track| {
        format!("{{ {track} ::bb_core::dsl::parse({src:?}).expect(\"recipe validated at compile time\") }}")
    })
}

fn expand(input: TokenStream, generate: impl FnOnce(&PathBuf, &str, &str) -> String) -> TokenStream {
    let rel = match string_literal(input) {
        Ok(p) => p,
        Err(msg) => return compile_error(&msg),
    };
    let base = std::env::var("CARGO_MANIFEST_DIR").map(PathBuf::from).unwrap_or_default();
    let path = base.join(&rel);
    let src = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => return compile_error(&format!("cannot read recipe {}: {e}", path.display())),
    };
    if let Err(d) = bb_core::dsl::parse(&src) {
        return compile_error(&format!("{rel}:{d}"));
    }
    // Makes cargo rebuild when the recipe file changes.
    let track = format!("const _: &[u8] = include_bytes!({:?});", path.display().to_string());
    generate(&path, &src, &track).parse().expect("generated code parses")
}

/// The contents of a single string-literal argument.
fn string_literal(input: TokenStream) -> Result<String, String> {
    let mut tokens = input.into_iter();
    let (Some(TokenTree::Literal(lit)), None) = (tokens.next(), tokens.next()) else {
        return Err("expected a single string literal: the path of a .bbk recipe".into());
    };
    let s = lit.to_string();
    if let Some(raw) = s.strip_prefix('r') {
        let hashes = raw.len() - raw.trim_start_matches('#').len();
        let inner = &raw[hashes..raw.len() - hashes];
        return inner
            .strip_prefix('"')
            .and_then(|i| i.strip_suffix('"'))
            .map(str::to_owned)
            .ok_or_else(|| "expected a string literal".into());
    }
    s.strip_prefix('"')
        .and_then(|i| i.strip_suffix('"'))
        .map(|i| i.replace("\\\\", "\\").replace("\\\"", "\""))
        .ok_or_else(|| "expected a string literal: the path of a .bbk recipe".into())
}

fn compile_error(msg: &str) -> TokenStream {
    format!("compile_error!({msg:?});").parse().expect("compile_error parses")
}
