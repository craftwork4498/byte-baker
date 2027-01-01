//! Canonical printer for the recipe DSL.

use std::fmt::Write;

use crate::ast::{Cond, Node, OpCall, Recipe};
use crate::registry::{Dflt, registry};
use crate::value::{Value, format_float};

const INDENT: &str = "  ";

pub fn print(recipe: &Recipe) -> String {
    let mut out = String::new();
    // A comment on the first line would be read back as the header (see
    // `dsl::header`), and a header put in front would swallow it.
    if matches!(recipe.steps.first(), Some(Node::Comment { .. })) {
        out.push('\n');
    }
    list(&mut out, &recipe.steps, 0);
    out
}

fn list(out: &mut String, nodes: &[Node], depth: usize) {
    let mut i = 0;
    while i < nodes.len() {
        out.push_str(&INDENT.repeat(depth));
        node(out, &nodes[i], depth);
        // A trailing comment stays at the end of its step's line.
        if !matches!(nodes[i], Node::Comment { .. })
            && let Some(Node::Comment { text, trailing: true }) = nodes.get(i + 1)
            && !text.contains('\n')
        {
            out.push_str("  ");
            comment(out, text, depth);
            i += 1;
        }
        out.push('\n');
        i += 1;
    }
}

/// `# text`, one line per line of `text` (the web UI could put in several).
fn comment(out: &mut String, text: &str, depth: usize) {
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(&INDENT.repeat(depth));
        }
        let line = line.trim_end();
        out.push('#');
        if !line.is_empty() {
            out.push(' ');
            out.push_str(line);
        }
    }
}

fn block(out: &mut String, nodes: &[Node], depth: usize) {
    if nodes.is_empty() {
        out.push_str("{}");
        return;
    }
    out.push_str("{\n");
    list(out, nodes, depth + 1);
    out.push_str(&INDENT.repeat(depth));
    out.push('}');
}

fn node(out: &mut String, n: &Node, depth: usize) {
    match n {
        Node::Op(c) => call(out, c),
        Node::Skip => out.push_str("skip"),
        Node::Comment { text, .. } => comment(out, text, depth),
        Node::Where { cond: c } => {
            out.push_str("where ");
            cond(out, c, depth);
        }
        Node::If { branches, otherwise } => {
            for (i, b) in branches.iter().enumerate() {
                out.push_str(if i == 0 { "if " } else { " elif " });
                cond(out, &b.cond, depth);
                out.push(' ');
                block(out, &b.body, depth);
            }
            if !otherwise.is_empty() {
                out.push_str(" else ");
                block(out, otherwise, depth);
            }
        }
        Node::Fork { branches } => {
            if branches.is_empty() {
                out.push_str("fork {}");
                return;
            }
            out.push_str("fork {\n");
            for b in branches {
                out.push_str(&INDENT.repeat(depth + 1));
                out.push_str("branch ");
                block(out, b, depth + 1);
                out.push('\n');
            }
            out.push_str(&INDENT.repeat(depth));
            out.push('}');
        }
        Node::Map { body } => {
            out.push_str("map ");
            block(out, body, depth);
        }
        Node::Replace { call: c, body } => {
            call(out, c);
            out.push(' ');
            block(out, body, depth);
        }
        Node::Filter { cond: c } => {
            out.push_str("filter ");
            cond(out, c, depth);
        }
        Node::Try { body, catch } => {
            out.push_str("try ");
            block(out, body, depth);
            if !catch.is_empty() {
                out.push_str(" catch ");
                block(out, catch, depth);
            }
        }
    }
}

fn cond(out: &mut String, c: &Cond, depth: usize) {
    if c.negate {
        out.push_str("not ");
    }
    match c.steps.as_slice() {
        [Node::Op(call_)] if !call_.disabled => call(out, call_),
        steps if steps.iter().all(|n| matches!(n, Node::Op(_))) => {
            out.push('(');
            for (i, n) in steps.iter().enumerate() {
                if i > 0 {
                    out.push_str(" | ");
                }
                node(out, n, depth);
            }
            out.push(')');
        }
        steps => {
            out.push_str("(\n");
            list(out, steps, depth + 1);
            out.push_str(&INDENT.repeat(depth));
            out.push(')');
        }
    }
}

fn call(out: &mut String, c: &OpCall) {
    if c.disabled {
        out.push_str("- ");
    }
    // `load("x")` prints as `$x`.
    if c.op == "load"
        && c.args.len() == 1
        && c.vars.is_empty()
        && let Some(Value::Text(name)) = c.args.get("name")
        && !name.is_empty()
        && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
    {
        out.push('$');
        out.push_str(name);
        return;
    }
    out.push_str(&c.op);
    let mut parts: Vec<String> = Vec::new();
    match registry().get(&c.op) {
        Some(def) => {
            for (i, spec) in def.args.iter().enumerate() {
                let text = if let Some(var) = c.vars.get(spec.name) {
                    format!("${var}")
                } else {
                    let Some(v) = c.args.get(spec.name) else { continue };
                    if def.is_default(spec.name, v) {
                        continue;
                    }
                    literal(v)
                };
                // The first argument is written positionally when it is required.
                if i == 0 && spec.default == Dflt::Required {
                    parts.push(text);
                } else {
                    parts.push(format!("{}={text}", spec.name));
                }
            }
        }
        None => {
            parts.extend(c.args.iter().map(|(k, v)| format!("{k}={}", literal(v))));
            parts.extend(c.vars.iter().map(|(k, v)| format!("{k}=${v}")));
        }
    }
    if !parts.is_empty() {
        let _ = write!(out, "({})", parts.join(", "));
    }
}

pub fn literal(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => format_float(*f),
        Value::Text(s) => string(s),
        other => string(&other.clone().into_text().unwrap_or_default()),
    }
}

fn string(s: &str) -> String {
    // Raw strings read better for regexes, Windows paths and jq filters.
    if (s.contains('\\') || s.contains('"')) && !s.chars().any(char::is_control) {
        let mut hashes = String::new();
        while s.contains(&format!("\"{hashes}")) {
            hashes.push('#');
        }
        return format!("r{hashes}\"{s}\"{hashes}");
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
