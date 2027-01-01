//! `bytebaker completions SHELL`: clap's completion script, plus saved recipe
//! names (`@name`) after `run`, `check` and `share` in bash, zsh and fish.
//!
//! The names come from `bytebaker recipes --names` at completion time, so
//! newly saved recipes complete without regenerating the script. clap's own
//! dynamic completion would do this too, but it is behind an unstable feature.

use clap::CommandFactory;
use clap_complete::{Shell, aot::generate};

use crate::Cli;

/// The completion script for `shell`.
pub fn script(shell: Shell) -> String {
    let mut cmd = Cli::command();
    let bin = cmd.get_name().to_string();
    let mut out = Vec::new();
    generate(shell, &mut cmd, bin, &mut out);
    let clap = String::from_utf8(out).expect("clap writes UTF-8");
    match shell {
        Shell::Bash => bash(&clap),
        Shell::Zsh => zsh(&clap),
        Shell::Fish => clap + FISH,
        _ => clap,
    }
}

/// Register a wrapper instead of clap's function: it completes `@name` and
/// leaves everything else to clap. `@` isn't in `COMP_WORDBREAKS`, so the
/// word being completed keeps it.
fn bash(clap: &str) -> String {
    let registered = clap.replace("complete -F _bytebaker ", "complete -F _bytebaker_saved ");
    assert_ne!(registered, clap, "clap's bash script changed: update complete.rs");
    let (body, register) = registered.split_at(registered.rfind("\nif [[").expect("clap's bash script changed"));
    format!("{body}{BASH}{register}")
}

const BASH: &str = r#"
# Saved recipes (`bytebaker recipes --names`) for a word starting with @.
_bytebaker_saved() {
    local cur="${COMP_WORDS[COMP_CWORD]}" sub="${COMP_WORDS[1]}"
    if [[ $cur == @* && COMP_CWORD -ge 2 && ( $sub == run || $sub == check || $sub == share ) ]]; then
        local IFS=$'\n'
        COMPREPLY=( $(compgen -W "$("$1" recipes --names 2>/dev/null)" -- "$cur") )
        return 0
    fi
    _bytebaker "$@"
}
"#;

/// zsh autoloads this file as `_bytebaker`, which then redefines itself, so
/// the wrapper has to take that name and clap's function another.
fn zsh(clap: &str) -> String {
    let renamed = clap.replacen("\n_bytebaker() {\n", "\n_bytebaker_clap() {\n", 1);
    assert_ne!(renamed, clap, "clap's zsh script changed: update complete.rs");
    let (body, register) =
        renamed.split_at(renamed.rfind("\nif [ \"$funcstack[1]\"").expect("clap's zsh script changed"));
    format!("{body}{ZSH}{register}")
}

const ZSH: &str = r#"
# Saved recipes (`bytebaker recipes --names`) for a word starting with @.
_bytebaker() {
    if [[ $PREFIX == @* ]] && (( CURRENT > 2 )) && [[ ${words[2]} == (run|check|share) ]]; then
        local -a names
        names=(${(f)"$(${words[1]} recipes --names 2>/dev/null)"})
        compadd -Q -a names
        return
    fi
    _bytebaker_clap "$@"
}
"#;

const FISH: &str = r#"
# Saved recipes (`bytebaker recipes --names`) for a word starting with @.
complete -c bytebaker -n "__fish_bytebaker_using_subcommand run check share; and string match -q -- '@*' (commandline -ct)" -a "(bytebaker recipes --names 2>/dev/null)" -d 'Saved recipe'
"#;

#[cfg(test)]
mod tests {
    use super::*;

    // The wrappers patch clap's output; these fail loudly if its shape changes.
    #[test]
    fn scripts_have_the_saved_recipe_wrappers() {
        let bash = script(Shell::Bash);
        assert!(bash.contains("_bytebaker_saved() {") && bash.contains("complete -F _bytebaker_saved "));
        assert!(!bash.contains("complete -F _bytebaker "));
        assert!(bash.find("_bytebaker_saved() {") < bash.find("complete -F"));

        let zsh = script(Shell::Zsh);
        assert!(zsh.contains("\n_bytebaker_clap() {\n"));
        assert_eq!(zsh.matches("\n_bytebaker() {\n").count(), 1);
        assert!(zsh.find("\n_bytebaker() {\n") < zsh.find("if [ \"$funcstack[1]\""));

        assert!(script(Shell::Fish).contains("recipes --names"));
        assert!(!script(Shell::Elvish).contains("recipes --names"));
    }
}
