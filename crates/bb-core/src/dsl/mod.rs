//! The `.bbk` recipe language: parsing and canonical printing.
//!
//! See `docs/DESIGN.md` for the grammar.

mod header;
mod lex;
mod parse;
mod print;

use std::fmt;

pub use header::{Expectation, expectations, header_input};
pub use parse::KEYWORDS;
pub use print::literal;

use crate::ast::Recipe;
use crate::registry::registry;

/// A parse or validation error with a 1-based source position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub col: usize,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.col, self.message)
    }
}

impl std::error::Error for Diagnostic {}

/// Parse DSL source against the global registry.
///
/// Comments become [`Node::Comment`](crate::Node::Comment) steps, except
/// the header ([`header`]) and comments where a step can't go (inside an
/// argument list, between `fork` branches, before `elif`/`else`/`catch`).
pub fn parse(src: &str) -> Result<Recipe, Diagnostic> {
    parse::parse(src, registry())
}

/// The recipe's header: its leading `#` lines (shebang, description,
/// `# expect:`, `# var`, `# input:`), up to the first line that isn't a
/// comment. It describes the file rather than being part of the recipe, so
/// [`parse`] leaves it out, and `bytebaker check --write` keeps it as it is.
pub fn header(src: &str) -> &str {
    let mut end = 0;
    for line in src.split_inclusive('\n') {
        if !line.starts_with('#') {
            break;
        }
        end += line.len();
    }
    &src[..end]
}

/// Flags from a `#!/usr/bin/env -S bytebaker run <flags>` first line, e.g.
/// `["--lines", "-j", "20"]`. Used as defaults by standalone builds. The
/// command's old name, `bb`, is accepted too.
pub fn shebang_args(src: &str) -> Vec<String> {
    let Some(first) = src.lines().next().filter(|l| l.starts_with("#!")) else { return vec![] };
    let words: Vec<&str> = first.split_whitespace().collect();
    match words.windows(2).position(|w| is_bytebaker(w[0]) && w[1] == "run") {
        Some(i) => words[i + 2..].iter().map(|s| s.to_string()).collect(),
        None => vec![],
    }
}

/// Variable defaults from `# var name=value` lines in a recipe's leading
/// comment block, as written by the web UI's `.bbk` downloads. Lines with an
/// invalid name are ignored.
pub fn header_vars(src: &str) -> Vec<(String, String)> {
    src.lines()
        .take_while(|l| l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("# var ")?.split_once('='))
        .filter(|(k, _)| valid_var_name(k))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Whether `name` can be a recipe variable (`$name`, `-v name=...`).
pub fn valid_var_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// A runnable `.bbk` script: a shebang (with `--lines` for per-line
/// recipes), a `# var` line per variable, an `# input:` line for an example
/// input, then the recipe text.
pub fn script(recipe: &str, per_line: bool, vars: &[(String, String)], input: Option<&str>) -> String {
    let lines = if per_line { " --lines" } else { "" };
    let mut out = format!("#!/usr/bin/env -S bytebaker run{lines}\n");
    for (k, v) in vars {
        out.push_str(&format!("# var {k}={v}\n"));
    }
    if let Some(i) = input {
        out.push_str(&format!("# input: {}\n", header::header_text(i)));
    }
    out.push_str(recipe);
    out
}

/// The file stem a saved recipe called `name` is stored under: characters
/// other than letters, digits, `-` and `_` become `-` (`"My recipe"` ->
/// `"My-recipe"`).
pub fn script_stem(name: &str) -> String {
    let stem: String =
        name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let stem = stem.trim_matches('-');
    if stem.is_empty() { "recipe".into() } else { stem.into() }
}

fn is_bytebaker(word: &str) -> bool {
    matches!(word.rsplit('/').next(), Some("bytebaker" | "bb"))
}

/// Print a recipe in canonical form.
pub fn print(recipe: &Recipe) -> String {
    print::print(recipe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Cond, IfBranch, Node};
    use crate::{Ctx, Value, run};

    fn roundtrip(src: &str) -> String {
        let r = parse(src).unwrap_or_else(|e| panic!("{e}\n{src}"));
        let printed = print(&r);
        let r2 = parse(&printed).unwrap_or_else(|e| panic!("reparse: {e}\n{printed}"));
        assert_eq!(r, r2, "AST changed on round trip:\n{printed}");
        assert_eq!(print(&r2), printed, "printer not a fixed point");
        printed
    }

    #[test]
    fn simple_pipeline() {
        assert_eq!(roundtrip("from_base64 | to_hex(delimiter=\" \")"), "from_base64\nto_hex(delimiter=\" \")\n");
        assert_eq!(roundtrip("split(\";\") ; join"), "split(delimiter=\";\")\njoin\n");
        // positional for required first arg, defaults dropped
        assert_eq!(roundtrip("contains(\"PK\", ignore_case=false)"), "contains(\"PK\")\n");
        assert_eq!(roundtrip("matches(\"\\\\d+\")"), "matches(r\"\\d+\")\n");
    }

    #[test]
    fn comments_are_kept() {
        let src = "#!/usr/bin/env -S bytebaker run\n# Header: not a step.\n\n# Trim first.\ntrim   # both ends\n#tight\nmap {  # each\n  upper\n}\nwhere (\n  # a note\n  contains(\"A\")\n)\n";
        let r = parse(src).unwrap();
        assert_eq!(r.steps[0], Node::comment("Trim first."));
        assert_eq!(r.steps[2], Node::Comment { text: "both ends".into(), trailing: true });
        assert_eq!(r.steps.len(), 6, "{r:?}");
        assert_eq!(
            roundtrip(src),
            "\n# Trim first.\ntrim  # both ends\n# tight\nmap {\n  # each\n  upper\n}\nwhere (\n  # a note\n  contains(\"A\")\n)\n"
        );
        // A leading comment survives print -> parse (the printer starts with a blank line).
        let r = Recipe { steps: vec![Node::comment("note"), Node::op("upper")] };
        assert_eq!(parse(&print(&r)).unwrap(), r);
        // Several lines from the web UI print as several comments.
        let r = Recipe { steps: vec![Node::op("upper"), Node::Comment { text: "a\nb".into(), trailing: true }] };
        assert_eq!(print(&r), "upper\n# a\n# b\n");
        // Where a step can't go, comments are dropped.
        assert_eq!(roundtrip("replace(\n  \"a\",  # pattern\n  with=\"b\")\n"), "replace(\"a\", with=\"b\")\n");
        assert_eq!(roundtrip("fork {\n  # gone\n  branch { upper }\n}\n"), "fork {\n  branch {\n    upper\n  }\n}\n");
        assert_eq!(
            roundtrip("if is_utf8 { upper }\n# gone\nelse { lower }\n"),
            "if is_utf8 {\n  upper\n} else {\n  lower\n}\n"
        );
        // The header is the leading comment block only.
        assert_eq!(header("#!/x\n# a\nupper\n# b\n"), "#!/x\n# a\n");
        assert_eq!(header("upper\n"), "");
        assert_eq!(header("# only\n# comments"), "# only\n# comments");
    }

    #[test]
    fn comments_pass_values_through() {
        let r = parse("# note\nupper  # shout\n# another\ntry { # nothing\n}").unwrap();
        let v = futures::executor::block_on(run(&r, "ab".into(), &Ctx::new(false))).unwrap();
        assert_eq!(v, Some(Value::from("AB")));
        // Errors still point at the step that failed.
        let r = parse("\n# first\nupper\n# then\nfrom_hex").unwrap();
        let e = futures::executor::block_on(run(&r, "zz".into(), &Ctx::new(false))).unwrap_err();
        assert_eq!(e.path.to_string(), "3");
        // Previews are reported by the step's index in the recipe.
        let mut seen = vec![];
        let r = parse("\n# first\nupper\n# then\nlower").unwrap();
        let env = crate::Env::new([]);
        futures::executor::block_on(crate::run_traced(&r, "a".into(), &Ctx::new(false), &env, &mut |i, _| {
            seen.push(i)
        }))
        .unwrap();
        assert_eq!(seen, [1, 3]);
    }

    #[test]
    fn control_flow() {
        let src = r#"
#!/usr/bin/env -S bb run
trim   # comment
if is_base64 {
  from_base64
  if not is_utf8 { to_hex } else { - upper }
} elif (length | compare(">", 10)) {
  sha256
}
else {
  const("short")
}
fork {
  branch { md5 }
  branch {}
  branch { lines | map { upper } | filter not equals("") }
}
try { gunzip } catch { const("x") }
try { json_parse }
"#;
        let out = roundtrip(src);
        assert!(out.contains("} elif (length | compare(value=10.0)) {"), "{out}");
        assert!(out.contains("filter not equals(\"\")"), "{out}");
        assert!(out.contains("    - upper\n"), "{out}");
    }

    #[test]
    fn complex_cond_prints_multiline() {
        let r = Recipe {
            steps: vec![Node::If {
                branches: vec![IfBranch {
                    cond: Cond {
                        negate: false,
                        steps: vec![Node::Map { body: vec![Node::op("length")] }, Node::op("count")],
                    },
                    body: vec![Node::op("upper")],
                }],
                otherwise: vec![],
            }],
        };
        let printed = print(&r);
        assert_eq!(parse(&printed).unwrap(), r, "{printed}");
    }

    #[test]
    fn errors() {
        let e = parse("trim\nfrom_basse64").unwrap_err();
        assert_eq!((e.line, e.col), (2, 1));
        assert!(e.message.contains("did you mean `from_base64`"), "{}", e.message);
        let e = parse("to_hex(case=\"weird\")").unwrap_err();
        assert!(e.message.contains("lower|upper"), "{}", e.message);
        let e = parse("replace").unwrap_err();
        assert!(e.message.contains("requires argument `pattern`"), "{}", e.message);
        let e = parse("if is_hex { upper").unwrap_err();
        assert!(e.message.contains("expected `}`"), "{}", e.message);
        assert!(parse("to_hex(delimiter=\":\", \" \")").is_err());
        assert!(parse("else { }").is_err());
        assert!(parse("\"unterminated").is_err());
    }

    #[test]
    fn strings() {
        let r = parse(r#"const("a\"b\n\t\u{1F600}\x41")"#).unwrap();
        let Node::Op(c) = &r.steps[0] else { panic!() };
        assert_eq!(c.args["value"], Value::from("a\"b\n\t😀A"));
        roundtrip(r#"const("a\"b\n\t\u{1}")"#);
    }

    #[test]
    fn raw_strings_with_hashes() {
        let arg = |src: &str| {
            let r = parse(src).unwrap();
            let Node::Op(c) = &r.steps[0] else { panic!() };
            (c.args["value"].clone(), print(&r))
        };
        assert_eq!(
            arg(r##"const(r#"say "hi" \n"#)"##),
            (Value::from(r#"say "hi" \n"#), "const(value=r#\"say \"hi\" \\n\"#)\n".into())
        );
        // Content containing `"#` needs more hashes.
        let (v, printed) = arg(r###"const(r##"a"#b"##)"###);
        assert_eq!(v, Value::from(r##"a"#b"##));
        assert_eq!(printed, "const(value=r##\"a\"#b\"##)\n");
        assert_eq!(arg("const(r\"x\")").0, Value::from("x"));
        assert!(parse(r#"const(r#"open")"#).is_err());
    }

    #[test]
    fn end_to_end() {
        let r = parse(
            r#"
            from_base64
            if is_utf8 { upper } else { to_hex }
            "#,
        )
        .unwrap();
        let run1 = |s: &str| futures::executor::block_on(run(&r, s.into(), &Ctx::new(false))).unwrap();
        assert_eq!(run1("aGVsbG8="), Some(Value::from("HELLO")));
        assert_eq!(run1("/w=="), Some(Value::from("ff")));

        let r = parse("lines | fork { branch { count } branch { map { length } } }").unwrap();
        let v = futures::executor::block_on(run(&r, "ab\nc".into(), &Ctx::new(false))).unwrap();
        assert_eq!(v, Some(Value::List(vec![Value::Int(2), Value::List(vec![Value::Int(2), Value::Int(1)])])));

        let r = parse("try { from_hex } catch { const(\"bad\") }").unwrap();
        let v = futures::executor::block_on(run(&r, "zz".into(), &Ctx::new(false))).unwrap();
        assert_eq!(v, Some(Value::from("bad")));

        let r = parse("from_hex | upper").unwrap();
        let e = futures::executor::block_on(run(&r, "ff".into(), &Ctx::new(false))).unwrap_err();
        assert_eq!(e.path.to_string(), "1");
    }

    fn run_env(src: &str, input: &str, vars: &[(&str, Value)]) -> Option<Value> {
        let r = parse(src).unwrap_or_else(|e| panic!("{e}"));
        let env = crate::Env::new(vars.iter().map(|(k, v)| (k.to_string(), v.clone())));
        futures::executor::block_on(crate::run_with(&r, input.into(), &Ctx::new(false), &env)).unwrap()
    }

    #[test]
    fn replace_with_a_block() {
        let eval = |src: &str, input: &str| run_env(src, input, &[]).unwrap().into_text().unwrap();
        assert_eq!(eval(r#"replace(r"\d+") { math("*", 2) }"#, "a1 b20 é3"), "a2 b40 é6");
        assert_eq!(eval(r#"replace(r"\d+", all=false) { const("x") }"#, "1 2"), "x 2");
        assert_eq!(eval(r#"replace("a.b", regex=false) { upper }"#, "a.b axb a.b"), "A.B axb A.B");
        assert_eq!(eval("replace(\"x\") {}", "axb"), "axb");
        assert_eq!(eval("replace(\"\") { const(\"-\") }", "éa"), "-é-a-");
        // A dropped match is left alone; a failing one fails the step unless caught.
        assert_eq!(eval(r#"replace(r"\w+") { where contains("b") | upper }"#, "abc xyz b"), "ABC xyz B");
        assert_eq!(eval(r#"replace(r"\w+") { try { from_hex } }"#, "6869 zz"), "hi zz");
        // Nested, and in the middle of a pipeline.
        assert_eq!(eval(r#"replace(r"<.*?>") { replace("a") { upper } } | reverse"#, "a<a>"), ">A<a");
        // Variables: arguments can use them, writes stay inside.
        let vars = [("p", Value::from("b"))];
        let out =
            run_env(r#"replace($p) { save("q") | upper } | save("t") | try { load("q") } catch { $t }"#, "abc", &vars);
        assert_eq!(out, Some(Value::from("aBc")));

        let r = parse(r#"replace(r"\d+") { from_hex }"#).unwrap();
        let e = futures::executor::block_on(run(&r, "a1".into(), &Ctx::new(false))).unwrap_err();
        assert_eq!(e.path.to_string(), "0.body.0");
        // Bytes that aren't text can't go back in.
        let r = parse(r#"replace("ff") { from_hex }"#).unwrap();
        let e = futures::executor::block_on(run(&r, "ff".into(), &Ctx::new(false))).unwrap_err();
        assert_eq!((e.path.to_string().as_str(), e.op.as_str()), ("0", "replace"));

        assert_eq!(
            roundtrip("replace(\"a\", regex=false) { upper | trim }"),
            "replace(\"a\", regex=false) {\n  upper\n  trim\n}\n"
        );
        roundtrip("if (replace(\"a\") { upper } | contains(\"A\")) { trim }");
        assert!(parse("replace(\"a\", with=\"b\") { upper }").unwrap_err().message.contains("not both"));
        assert!(parse("trim { upper }").is_err());
        assert!(parse(r#"replace("a") { upper"#).is_err());
        let r = parse(r#"replace("a") { format("{$x}") }"#).unwrap();
        assert_eq!(r.free_variables().into_iter().collect::<Vec<_>>(), ["x"]);
        assert_eq!(r.op_names().into_iter().collect::<Vec<_>>(), ["format", "replace"]);
    }

    #[test]
    fn traced_runs_report_each_top_level_step() {
        let trace_recipe = |r: &crate::Recipe, input: &str| {
            let mut steps = Vec::new();
            let out = futures::executor::block_on(crate::run_traced(
                r,
                input.into(),
                &Ctx::new(false),
                &crate::Env::default(),
                &mut |i, v| steps.push((i, v.map(|v| v.render_json(false)))),
            ));
            (out.map_err(|e| e.path.to_string()), steps)
        };
        let trace = |src: &str, input: &str| trace_recipe(&parse(src).unwrap(), input);
        let s = |x: &str| Some(x.to_string());
        let (out, steps) = trace("lines\n-upper\nmap { upper }\njoin(\",\")", "a\nb");
        assert_eq!(out, Ok(Some("A,B".into())));
        assert_eq!(steps, [(0, s(r#"["a","b"]"#)), (1, s(r#"["a","b"]"#)), (2, s(r#"["A","B"]"#)), (3, s(r#""A,B""#))]);
        // Stops at a drop, and at an error (which gets no call).
        assert_eq!(trace("upper | skip | lower", "a").1, [(0, s(r#""A""#)), (1, None)]);
        let (out, steps) = trace("upper | from_hex | lower", "zz");
        assert_eq!((out, steps), (Err("1".into()), vec![(0, s(r#""ZZ""#))]));
        // A step that can't be set up (here, a missing argument, as when a
        // block has just been dropped in the web UI) still lets the steps
        // before it run; an error among them is reported first.
        let with_bad_step = |src: &str, at: usize| {
            let mut r = parse(src).unwrap();
            r.steps.insert(at, crate::Node::op_with("aes_encrypt", std::iter::empty()));
            r
        };
        let (out, steps) = trace_recipe(&with_bad_step("upper | reverse | lower", 2), "ab");
        assert_eq!((out, steps), (Err("2".into()), vec![(0, s(r#""AB""#)), (1, s(r#""BA""#))]));
        let (out, steps) = trace_recipe(&with_bad_step("upper | from_hex", 2), "zz");
        assert_eq!((out, steps), (Err("1".into()), vec![(0, s(r#""ZZ""#))]));
        let (out, steps) = trace_recipe(&with_bad_step("upper", 0), "a");
        assert_eq!((out, steps), (Err("0".into()), vec![]));
    }

    #[test]
    fn stop_reaches_the_record_env() {
        let stopped = |src: &str| {
            let env = crate::Env::default();
            let out = futures::executor::block_on(crate::run_with(
                &parse(src).unwrap(),
                "a\nb".into(),
                &Ctx::new(false),
                &env,
            ));
            (out.unwrap(), env.stopped())
        };
        // The value passes through; a stop inside map or fork still counts.
        assert_eq!(stopped("upper | stop"), (Some("A\nB".into()), true));
        assert_eq!(stopped("stop | skip"), (None, true));
        assert!(stopped("lines | map { if equals(\"b\") { stop } } | count").1);
        assert!(stopped("fork { branch { stop } branch {} }").1);
        assert_eq!(stopped("if equals(\"zz\") { stop }"), (Some("a\nb".into()), false));
    }

    #[test]
    fn where_and_skip() {
        assert_eq!(
            roundtrip("where matches(\"x\")\nwhere not $flag\nskip"),
            "where matches(\"x\")\nwhere not $flag\nskip\n"
        );
        assert_eq!(run_env("where contains(\"err\") | upper", "an error", &[]), Some(Value::from("AN ERROR")));
        assert_eq!(run_env("where contains(\"err\") | upper", "fine", &[]), None);
        assert_eq!(run_env("if contains(\"#\") { skip }", "# comment", &[]), None);
        // map drops skipped items; fork keeps positions with null
        assert_eq!(
            run_env("lines | map { where not equals(\"b\") | upper } | join(\",\")", "a\nb\nc", &[]),
            Some(Value::from("A,C"))
        );
        assert_eq!(
            run_env("fork { branch { skip } branch {} }", "x", &[]),
            Some(Value::List(vec![Value::Null, "x".into()]))
        );
        // a skip inside a condition is false
        assert_eq!(run_env("if (skip) { const(\"t\") } else { const(\"f\") }", "x", &[]), Some("f".into()));
    }

    #[test]
    fn variables() {
        let vars = [("file", Value::from("a.log")), ("line", Value::Int(7))];
        assert_eq!(run_env("format(\"{$file}:{$line}: {}\")", "hit", &vars), Some(Value::from("a.log:7: hit")));
        assert_eq!(run_env("where ($line | compare(\"<=\", 5))", "x", &vars), None);
        assert_eq!(
            run_env("fields | save(\"f\") | get(\"1\") | upper | format(\"{} {$f.0}\")", "k v", &[]),
            Some(Value::from("V k"))
        );
        assert_eq!(roundtrip("$file\nload(\"weird name\")"), "$file\nload(\"weird name\")\n");
        // catch sees $error
        assert_eq!(
            run_env("try { from_hex } catch { format(\"bad: {$error}\") }", "zz", &[]).unwrap().into_text().unwrap(),
            "bad: invalid hex digit pair \"zz\" at byte 0"
        );
        // writes inside map items stay local
        assert_eq!(run_env("save(\"x\") | lines | map { save(\"x\") } | $x", "a\nb", &[]), Some(Value::from("a\nb")));
    }

    #[test]
    fn variable_arguments() {
        assert_eq!(roundtrip("equals($want)\nreplace($pat, with=$rep)"), "equals($want)\nreplace($pat, with=$rep)\n");
        let vars = [("want", Value::from("b")), ("n", Value::Int(2))];
        assert_eq!(run_env("lines | filter equals($want) | count", "a\nb\nb", &vars), Some(Value::Int(2)));
        assert_eq!(run_env("lines | nth($n)", "x\ny\nz", &vars), Some(Value::from("z")));
        // missing variable is a run-time error; type errors still caught at bind time
        let r = parse("equals($nope)").unwrap();
        assert!(futures::executor::block_on(run(&r, "x".into(), &Ctx::new(false))).is_err());
        assert!(parse("to_hex(case=$c, case=\"lower\")").is_err());
        assert_eq!(run_env("load(\"x\", default=\"d\")", "", &[]), Some(Value::from("d")));
    }

    #[test]
    fn shebang() {
        assert_eq!(shebang_args("#!/usr/bin/env -S bytebaker run --lines -j 20\nupper\n"), ["--lines", "-j", "20"]);
        assert_eq!(shebang_args("#!/home/u/.cargo/bin/bb run -l\n"), ["-l"]);
        assert!(shebang_args("upper\n").is_empty());
        assert!(shebang_args("#!/bin/sh\n").is_empty());
        assert!(shebang_args("#!/usr/bin/env -S notbb run -l\n").is_empty());
    }

    #[test]
    fn scripts() {
        let vars = vec![("host".to_string(), "a b".to_string()), ("n".to_string(), "=1".to_string())];
        let s = script("upper\n", true, &vars, None);
        assert_eq!(s, "#!/usr/bin/env -S bytebaker run --lines\n# var host=a b\n# var n==1\nupper\n");
        assert_eq!(shebang_args(&s), ["--lines"]);
        assert_eq!(header_vars(&s), vars);
        assert!(header_vars("upper\n# var x=1\n").is_empty(), "only the leading comment block");
        assert!(header_vars("# var bad-name=1\n").is_empty());
        assert_eq!(script_stem("My recipe!"), "My-recipe");
        assert_eq!(script_stem("..."), "recipe");
    }
}
