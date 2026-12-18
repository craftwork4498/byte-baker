//! Running local programs (CLI only, opt-in with `--allow-exec`).

use futures::future::LocalBoxFuture;

use super::prelude::*;
use crate::exec::Ctx;

pub static OPS: &[OpDef] = &[OpDef {
    name: "exec",
    category: Category::System,
    description: "Run a program and return its stdout (CLI only; requires --allow-exec). \
                  Without shell, the command is split into words and `{}` / `{$var}` are filled in per word \
                  (no shell, so no injection). With shell=true it runs `sh -c command` and the value is $1.",
    args: &[
        ArgSpec::text_req("command", "Command line, e.g. \"file -b -\" or \"dig +short {}\""),
        ArgSpec::bool("stdin", false, "Pipe the value to the program's stdin"),
        ArgSpec::bool("shell", false, "Run via sh -c, with the value as $1"),
        ArgSpec::bool("trim", true, "Strip trailing newlines from the output"),
        ArgSpec::bool("check", true, "Fail on a non-zero exit status"),
    ],
    input: Kind::Bytes,
    output: Kind::Bytes,
    run: Runner::Async(exec),
}];

/// Split a command line into words, honouring '…', "…" and backslash escapes.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn shell_words(s: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                        None => return Err(Error::Arg("unterminated ' in command".into())),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => cur.extend(chars.next()),
                        Some(c) => cur.push(c),
                        None => return Err(Error::Arg("unterminated \" in command".into())),
                    }
                }
            }
            '\\' => {
                in_word = true;
                cur.extend(chars.next());
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    Ok(words)
}

#[cfg(not(target_arch = "wasm32"))]
fn exec(v: Value, a: Args, ctx: Ctx) -> LocalBoxFuture<'static, Result<Value>> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;

    Box::pin(async move {
        if !ctx.allow_exec() {
            return Err(Error::op("exec is disabled; pass --allow-exec to bytebaker run to enable it"));
        }
        let input = v.into_bytes();
        let mut cmd = if a.bool("shell") {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-c").arg(a.str("command")).arg("bytebaker").arg(String::from_utf8_lossy(&input).into_owned());
            c
        } else {
            let as_value = Value::Bytes(input.clone());
            let words = shell_words(a.str("command"))?
                .iter()
                .map(|w| super::text::template(w, &as_value, a.env()))
                .collect::<Result<Vec<_>>>()?;
            let (prog, rest) = words.split_first().ok_or_else(|| Error::Arg("empty command".into()))?;
            let mut c = tokio::process::Command::new(prog);
            c.args(rest);
            c
        };
        let use_stdin = a.bool("stdin");
        cmd.stdin(if use_stdin { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| Error::op(format!("cannot run {:?}: {e}", a.str("command"))))?;
        if use_stdin {
            let mut stdin = child.stdin.take().expect("piped stdin");
            // Write concurrently with reading output to avoid pipe deadlocks.
            let writer = async move {
                let _ = stdin.write_all(&input).await;
                drop(stdin);
            };
            let (out, ()) = futures::join!(child.wait_with_output(), writer);
            finish(out, &a)
        } else {
            finish(child.wait_with_output().await, &a)
        }
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn finish(out: std::io::Result<std::process::Output>, a: &Args) -> Result<Value> {
    let out = out.map_err(Error::op)?;
    if a.bool("check") && !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim();
        return Err(Error::op(format!(
            "command exited with {}{}",
            out.status,
            if err.is_empty() { String::new() } else { format!(": {}", err.chars().take(500).collect::<String>()) }
        )));
    }
    let mut stdout = out.stdout;
    if a.bool("trim") {
        while stdout.last().is_some_and(|c| *c == b'\n' || *c == b'\r') {
            stdout.pop();
        }
    }
    Ok(Value::Bytes(stdout))
}

#[cfg(target_arch = "wasm32")]
fn exec(_: Value, _: Args, _: Ctx) -> LocalBoxFuture<'static, Result<Value>> {
    Box::pin(async { Err(Error::op("exec is only available in the bytebaker CLI")) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Node, Options, Recipe, run};

    #[test]
    fn words() {
        assert_eq!(shell_words(r#"a 'b c' "d \" e" f\ g"#).unwrap(), ["a", "b c", "d \" e", "f g"]);
        assert_eq!(shell_words("  ").unwrap(), Vec::<String>::new());
        assert_eq!(shell_words("x ''").unwrap(), ["x", ""]);
    }

    fn exec_run(args: &[(&'static str, Value)], input: &str, allow: bool) -> crate::Outcome {
        let r = Recipe { steps: vec![Node::op_with("exec", args.iter().cloned())] };
        let ctx = Ctx::with_options(Options { allow_exec: allow, ..Options::default() });
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(run(
            &r,
            input.into(),
            &ctx,
        ))
    }

    #[test]
    fn exec_gated_and_runs() {
        assert!(exec_run(&[("command", "echo hi".into())], "", false).is_err());
        let v = exec_run(&[("command", "echo <{}>".into())], "a b; rm -rf /", true).unwrap().unwrap();
        assert_eq!(v, Value::Bytes(b"<a b; rm -rf />".to_vec()));
        let v = exec_run(&[("command", "tr a-z A-Z".into()), ("stdin", true.into())], "abc", true).unwrap().unwrap();
        assert_eq!(v, Value::Bytes(b"ABC".to_vec()));
        let v = exec_run(&[("command", "printf %s \"$1\" | wc -c".into()), ("shell", true.into())], "abcd", true);
        assert_eq!(v.unwrap().unwrap().into_text().unwrap().trim(), "4");
        assert!(exec_run(&[("command", "false".into())], "", true).is_err());
    }
}
