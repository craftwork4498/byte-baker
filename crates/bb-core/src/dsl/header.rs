//! Example inputs (`# input: TEXT`) and recipe tests (`# expect: INPUT =>
//! OUTPUT`) in the leading comment block.

use super::lex::{Tok, lex};
use super::{Diagnostic, literal};
use crate::Value;

/// One `# expect:` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expectation {
    /// 1-based line in the recipe file.
    pub line: usize,
    pub input: String,
    /// What the recipe should print. `None` (nothing after `=>`): no output,
    /// because `where` or `skip` dropped the record.
    pub output: Option<String>,
}

/// The `# expect: INPUT => OUTPUT` lines in a recipe's leading comment block.
///
/// Each side is the text as it stands, without the spaces around it, or a
/// string literal as in recipes (`"a\nb"`, `r"\d"`) for text with line
/// breaks, outer spaces or a ` => ` in it. An `# expect:` line after the
/// leading comments is an error, since it would otherwise never be tested.
pub fn expectations(src: &str) -> Result<Vec<Expectation>, Diagnostic> {
    let mut out = vec![];
    let mut in_header = true;
    for (i, l) in src.lines().enumerate() {
        in_header &= l.starts_with('#');
        let Some(rest) = l.trim_start().strip_prefix("# expect:") else { continue };
        let err = |message: String| Diagnostic { line: i + 1, col: 1, message };
        if !in_header {
            return Err(err("`# expect:` lines belong in the comments at the top of the recipe".into()));
        }
        let (input, output) = split(rest).map_err(err)?;
        out.push(Expectation { line: i + 1, input, output });
    }
    Ok(out)
}

/// The example input in a recipe's leading comment block: an `# input: TEXT`
/// line, with TEXT written as in [`expectations`].
pub fn header_input(src: &str) -> Result<Option<String>, Diagnostic> {
    let mut found = None;
    for (i, l) in src.lines().take_while(|l| l.starts_with('#')).enumerate() {
        let Some(rest) = l.strip_prefix("# input:") else { continue };
        let err = |message: &str| Diagnostic { line: i + 1, col: 1, message: message.into() };
        if found.is_some() {
            return Err(err("a recipe can have only one `# input:` line; use \\n in a quoted string for more lines"));
        }
        let text = rest.trim();
        found = Some(if starts_quoted(text) {
            string_literal(text).ok_or_else(|| {
                err("the example input starts like a string literal but isn't one; put all of it in quotes")
            })?
        } else {
            text.to_string()
        });
    }
    Ok(found)
}

/// Text as [`header_input`] and [`expectations`] read it back: as it stands
/// if that's unambiguous, or a string literal. Always one line.
pub(super) fn header_text(s: &str) -> String {
    let plain = !s.is_empty() && s.trim() == s && !s.chars().any(char::is_control) && !starts_quoted(s);
    if plain { s.to_string() } else { literal(&Value::Text(s.into())) }
}

fn split(rest: &str) -> Result<(String, Option<String>), String> {
    // Editors strip trailing spaces, so `INPUT =>` has none after the arrow.
    let rest = format!("{rest} ");
    let mut splits = rest.match_indices(" => ").map(|(i, sep)| (rest[..i].trim(), rest[i + sep.len()..].trim()));
    let first = splits.next().ok_or("expected `# expect: INPUT => OUTPUT`")?;
    let (input, output) = if starts_quoted(first.0) {
        // The arrow may be inside the quotes: split where the input is a whole string.
        std::iter::once(first)
            .chain(splits)
            .find_map(|(i, o)| Some((string_literal(i)?, o)))
            .ok_or("the input starts like a string literal but isn't one; put the whole input in quotes")?
    } else {
        (first.0.to_string(), first.1)
    };
    let output = match output {
        "" => None,
        o if starts_quoted(o) => Some(string_literal(o).ok_or_else(|| {
            format!(
                "the output starts like a string literal but isn't one; to expect it as it stands, write {}",
                literal(&Value::Text(o.into()))
            )
        })?),
        o => Some(o.to_string()),
    };
    Ok((input, output))
}

/// `"...`, `r"...` or `r#"...`.
fn starts_quoted(s: &str) -> bool {
    s.starts_with('"') || s.strip_prefix('r').is_some_and(|r| r.trim_start_matches('#').starts_with('"'))
}

/// `s` as exactly one string literal.
fn string_literal(s: &str) -> Option<String> {
    let mut toks = lex(s).ok()?.into_iter().map(|t| t.tok).filter(|t| !matches!(t, Tok::Eof | Tok::Comment { .. }));
    match (toks.next(), toks.next()) {
        (Some(Tok::Str(s)), None) => Some(s),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(line: &str) -> Result<(String, Option<String>), String> {
        expectations(&format!("#!/bin/x\n{line}\nupper\n"))
            .map(|mut v| {
                assert_eq!((v.len(), v[0].line), (1, 2));
                let e = v.remove(0);
                (e.input, e.output)
            })
            .map_err(|d| d.message)
    }

    #[test]
    fn parses_both_forms() {
        let ok = |l: &str, i: &str, o: Option<&str>| assert_eq!(one(l), Ok((i.into(), o.map(Into::into))), "{l}");
        ok("# expect: a b  =>  A B ", "a b", Some("A B"));
        ok("# expect: a => b => c", "a", Some("b => c"));
        ok(r#"# expect: "a => b" => c"#, "a => b", Some("c"));
        ok(r#"# expect: " a\nb" => " A\tB""#, " a\nb", Some(" A\tB"));
        ok(r##"# expect: r#"a"\d"# => r"\D""##, "a\"\\d", Some("\\D"));
        ok(r#"# expect: {"a": 1} => 1"#, r#"{"a": 1}"#, Some("1"));
        ok("# expect: raw => r", "raw", Some("r"));
        // Dropped, empty output, empty input.
        ok("# expect: a =>", "a", None);
        ok(r#"# expect: a => """#, "a", Some(""));
        ok("# expect: => A", "", Some("A"));
    }

    #[test]
    fn example_inputs_round_trip() {
        for s in [
            "a",
            "a b",
            "",
            " a",
            "a\n",
            "a\nb\r\n",
            "\"q\"",
            "r\"x\"\n\\",
            "{\"a\": \"b\"}",
            "# x",
            "\u{85}é\0",
            "a => b",
        ] {
            let script = super::super::script("upper\n", true, &[("k".into(), "v".into())], Some(s));
            assert_eq!(script.lines().count(), 4, "{script}");
            assert_eq!(header_input(&script), Ok(Some(s.to_string())), "{script}");
            assert_eq!(super::super::header_vars(&script).len(), 1);
        }
        assert_eq!(header_input("# about\nupper\n# input: late\n"), Ok(None));
        assert_eq!(header_input("# input: a\n# input: b\nupper\n").unwrap_err().line, 2);
        assert!(header_input("# input: \"a\" b\nupper\n").is_err());
    }

    #[test]
    fn rejects_unclear_lines() {
        assert!(one("# expect: a -> b").unwrap_err().contains("INPUT => OUTPUT"));
        assert!(one(r#"# expect: "a" b => c"#).unwrap_err().contains("whole input"));
        // The message gives a literal that works.
        let msg = one(r#"# expect: a => "x","y""#).unwrap_err();
        let fixed = msg.split_once("write ").unwrap().1;
        assert_eq!(one(&format!("# expect: a => {fixed}")).unwrap().1.as_deref(), Some(r#""x","y""#));
        let d = expectations("# expect: a => b\n\n# expect: c => d\nupper\n").unwrap_err();
        assert_eq!((d.line, d.col), (3, 1));
        assert_eq!(expectations("# expects nothing\nupper\n"), Ok(vec![]));
    }
}
