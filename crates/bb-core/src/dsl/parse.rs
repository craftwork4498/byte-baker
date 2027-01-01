//! Recursive-descent parser for the recipe DSL.

use std::collections::BTreeMap;

use super::Diagnostic;
use super::lex::{Pos, Tok, Token, lex};
use crate::ast::{Cond, IfBranch, Node, OpCall, Recipe};
use crate::registry::Registry;
use crate::value::Value;

pub const KEYWORDS: &[&str] =
    &["if", "elif", "else", "fork", "branch", "map", "filter", "try", "catch", "where", "skip"];

pub fn parse(src: &str, reg: &Registry) -> Result<Recipe, Diagnostic> {
    let header_lines = super::header(src).lines().count();
    let toks = lex(src)?
        .into_iter()
        .filter(|t| !(matches!(t.tok, Tok::Comment { .. }) && t.pos.line <= header_lines))
        .collect();
    let mut p = Parser { toks, i: 0, reg };
    let steps = p.list(&Tok::Eof)?;
    p.expect(&Tok::Eof)?;
    Ok(Recipe { steps })
}

struct Parser<'a> {
    toks: Vec<Token>,
    i: usize,
    reg: &'a Registry,
}

type PResult<T> = Result<T, Diagnostic>;

impl Parser<'_> {
    fn peek(&self) -> &Tok {
        &self.toks[self.i].tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.i + n).min(self.toks.len() - 1)].tok
    }
    fn pos(&self) -> Pos {
        self.toks[self.i].pos
    }
    fn next(&mut self) -> Tok {
        let t = self.toks[self.i].tok.clone();
        if self.i < self.toks.len() - 1 {
            self.i += 1;
        }
        t
    }
    fn err_at(pos: Pos, msg: impl Into<String>) -> Diagnostic {
        Diagnostic { line: pos.line, col: pos.col, message: msg.into() }
    }
    fn err(&self, msg: impl Into<String>) -> Diagnostic {
        Self::err_at(self.pos(), msg)
    }
    fn expect(&mut self, t: &Tok) -> PResult<()> {
        if self.peek() == t {
            self.next();
            Ok(())
        } else {
            Err(self.err(format!("expected {}, found {}", t.describe(), self.peek().describe())))
        }
    }
    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s == kw)
    }
    /// Skip newlines, and comments, which can't be kept where this is used.
    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Tok::Newline | Tok::Comment { .. }) {
            self.next();
        }
    }
    fn skip_seps(&mut self) {
        while matches!(self.peek(), Tok::Newline | Tok::Pipe | Tok::Semi) {
            self.next();
        }
    }
    /// Peek past newlines for a keyword; consume the newlines only if found.
    fn peek_kw_after_newlines(&mut self, kw: &str) -> bool {
        let save = self.i;
        self.skip_newlines();
        if self.is_kw(kw) {
            true
        } else {
            self.i = save;
            false
        }
    }

    /// A sequence of statements until `end` (not consumed). Comments become
    /// `Node::Comment` steps.
    fn list(&mut self, end: &Tok) -> PResult<Vec<Node>> {
        let mut out = Vec::new();
        loop {
            self.skip_seps();
            if let Tok::Comment { text, .. } = self.peek().clone() {
                self.next();
                out.push(Node::Comment { text, trailing: false });
                continue;
            }
            if self.peek() == end || *self.peek() == Tok::Eof {
                return Ok(out);
            }
            out.push(self.stmt()?);
            if let Tok::Comment { text, own_line: false } = self.peek().clone() {
                self.next();
                out.push(Node::Comment { text, trailing: true });
            }
            match self.peek() {
                Tok::Newline | Tok::Pipe | Tok::Semi | Tok::Eof => {}
                t if t == end => {}
                t => return Err(self.err(format!("expected end of step, found {}", t.describe()))),
            }
        }
    }

    fn block(&mut self) -> PResult<Vec<Node>> {
        self.expect(&Tok::LBrace)?;
        let body = self.list(&Tok::RBrace)?;
        self.expect(&Tok::RBrace)?;
        Ok(body)
    }

    fn stmt(&mut self) -> PResult<Node> {
        let pos = self.pos();
        match self.peek().clone() {
            Tok::Minus => {
                self.next();
                let Tok::Ident(name) = self.peek().clone() else {
                    return Err(self.err("expected an operation after `-`"));
                };
                if KEYWORDS.contains(&name.as_str()) {
                    return Err(self.err("only operations can be disabled with `-`"));
                }
                let mut call = self.call()?;
                call.disabled = true;
                Ok(Node::Op(call))
            }
            Tok::Var(name) => {
                self.next();
                Ok(Node::Op(var_load(name)))
            }
            Tok::Ident(kw) => match kw.as_str() {
                "skip" => {
                    self.next();
                    Ok(Node::Skip)
                }
                "where" => {
                    self.next();
                    Ok(Node::Where { cond: self.cond()? })
                }
                "if" => {
                    self.next();
                    let mut branches = vec![IfBranch { cond: self.cond()?, body: self.block()? }];
                    let mut otherwise = vec![];
                    loop {
                        if self.peek_kw_after_newlines("elif") {
                            self.next();
                            branches.push(IfBranch { cond: self.cond()?, body: self.block()? });
                        } else if self.peek_kw_after_newlines("else") {
                            self.next();
                            otherwise = self.block()?;
                            break;
                        } else {
                            break;
                        }
                    }
                    Ok(Node::If { branches, otherwise })
                }
                "fork" => {
                    self.next();
                    self.expect(&Tok::LBrace)?;
                    let mut branches = vec![];
                    loop {
                        // A fork holds branches, not steps, so comments between them go.
                        while matches!(self.peek(), Tok::Newline | Tok::Pipe | Tok::Semi | Tok::Comment { .. }) {
                            self.next();
                        }
                        if *self.peek() == Tok::RBrace {
                            break;
                        }
                        if !self.is_kw("branch") {
                            return Err(self.err(format!(
                                "expected `branch {{ ... }}` inside fork, found {}",
                                self.peek().describe()
                            )));
                        }
                        self.next();
                        branches.push(self.block()?);
                    }
                    self.expect(&Tok::RBrace)?;
                    Ok(Node::Fork { branches })
                }
                "map" => {
                    self.next();
                    Ok(Node::Map { body: self.block()? })
                }
                "filter" => {
                    self.next();
                    Ok(Node::Filter { cond: self.cond()? })
                }
                "try" => {
                    self.next();
                    let body = self.block()?;
                    let catch = if self.peek_kw_after_newlines("catch") {
                        self.next();
                        self.block()?
                    } else {
                        vec![]
                    };
                    Ok(Node::Try { body, catch })
                }
                "elif" | "else" | "catch" | "branch" => {
                    Err(Self::err_at(pos, format!("`{kw}` without a matching block")))
                }
                _ => {
                    let call = self.call()?;
                    if call.op != "replace" || *self.peek() != Tok::LBrace {
                        return Ok(Node::Op(call));
                    }
                    if call.args.contains_key("with") || call.vars.contains_key("with") {
                        return Err(Self::err_at(pos, "`replace` takes either `with` or a block, not both"));
                    }
                    Ok(Node::Replace { call, body: self.block()? })
                }
            },
            t => Err(self.err(format!("expected an operation, found {}", t.describe()))),
        }
    }

    fn cond(&mut self) -> PResult<Cond> {
        let mut negate = false;
        if *self.peek() == Tok::Bang
            || (self.is_kw("not") && matches!(self.peek_at(1), Tok::Ident(_) | Tok::Var(_) | Tok::LParen | Tok::Bang))
        {
            self.next();
            negate = true;
        }
        if *self.peek() == Tok::LParen {
            self.next();
            let steps = self.list(&Tok::RParen)?;
            self.expect(&Tok::RParen)?;
            return Ok(Cond { negate, steps });
        }
        match self.peek().clone() {
            Tok::Var(name) => {
                self.next();
                Ok(Cond { negate, steps: vec![Node::Op(var_load(name))] })
            }
            Tok::Ident(n) if !KEYWORDS.contains(&n.as_str()) => {
                Ok(Cond { negate, steps: vec![Node::Op(self.call()?)] })
            }
            t => Err(self.err(format!("expected a condition (an operation or `( ... )`), found {}", t.describe()))),
        }
    }

    fn literal(&mut self) -> PResult<Value> {
        let v = match self.peek().clone() {
            Tok::Str(s) => Value::Text(s),
            Tok::Int(i) => Value::Int(i),
            Tok::Float(f) => Value::Float(f),
            Tok::Ident(s) if s == "true" => Value::Bool(true),
            Tok::Ident(s) if s == "false" => Value::Bool(false),
            Tok::Ident(s) if s == "null" => Value::Null,
            t => return Err(self.err(format!("expected a value, found {}", t.describe()))),
        };
        self.next();
        Ok(v)
    }

    fn call(&mut self) -> PResult<OpCall> {
        let pos = self.pos();
        let Tok::Ident(name) = self.next() else { unreachable!("call() on non-ident") };
        let Some(def) = self.reg.get(&name) else {
            let hint = suggest(&name, self.reg.iter().map(|o| o.name));
            return Err(Self::err_at(pos, format!("unknown operation `{name}`{hint}")));
        };
        let mut args: BTreeMap<String, Value> = BTreeMap::new();
        let mut vars: BTreeMap<String, String> = BTreeMap::new();
        if *self.peek() == Tok::LParen {
            self.next();
            let mut positional = 0usize;
            let mut seen_named = false;
            loop {
                self.skip_newlines();
                if *self.peek() == Tok::RParen {
                    break;
                }
                let apos = self.pos();
                let (key, spec) = if matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::Eq {
                    let Tok::Ident(k) = self.next() else { unreachable!() };
                    self.next();
                    seen_named = true;
                    let spec = def.arg(&k).ok_or_else(|| {
                        let hint = suggest(&k, def.args.iter().map(|a| a.name));
                        Self::err_at(apos, format!("`{name}` has no argument `{k}`{hint}"))
                    })?;
                    (k, spec)
                } else {
                    if seen_named {
                        return Err(Self::err_at(apos, "positional arguments must come before named ones"));
                    }
                    let spec = def.args.get(positional).ok_or_else(|| {
                        Self::err_at(apos, format!("`{name}` takes at most {} argument(s)", def.args.len()))
                    })?;
                    positional += 1;
                    (spec.name.to_string(), spec)
                };
                if args.contains_key(&key) || vars.contains_key(&key) {
                    return Err(Self::err_at(apos, format!("argument `{key}` given twice")));
                }
                if let Tok::Var(var) = self.peek().clone() {
                    // Bound at run time from a variable.
                    self.next();
                    vars.insert(key, var);
                } else {
                    let vpos = self.pos();
                    let v = self.literal()?;
                    let v = spec.check(v).map_err(|e| Self::err_at(vpos, e.to_string()))?;
                    if !def.is_default(&key, &v) {
                        args.insert(key, v);
                    }
                }
                self.skip_newlines();
                match self.peek() {
                    Tok::Comma => {
                        self.next();
                    }
                    Tok::RParen => break,
                    t => return Err(self.err(format!("expected `,` or `)`, found {}", t.describe()))),
                }
            }
            self.expect(&Tok::RParen)?;
        }
        // Validate with type-correct placeholders for variable-bound arguments.
        let mut probe = args.clone();
        for k in vars.keys() {
            if let Some(spec) = def.arg(k) {
                probe.insert(k.clone(), placeholder(spec));
            }
        }
        def.bind(&probe).map_err(|e| Self::err_at(pos, e.to_string()))?;
        Ok(OpCall { op: name, args, vars, disabled: false })
    }
}

/// `$name` is shorthand for `load("name")`.
fn var_load(name: String) -> OpCall {
    OpCall { op: "load".into(), args: BTreeMap::from([("name".into(), Value::Text(name))]), ..Default::default() }
}

fn placeholder(spec: &crate::registry::ArgSpec) -> Value {
    use crate::registry::ArgKind;
    match spec.kind {
        ArgKind::Text => Value::Text(String::new()),
        ArgKind::Int => Value::Int(0),
        ArgKind::Float => Value::Float(0.0),
        ArgKind::Bool => Value::Bool(false),
        ArgKind::Choice(c) => Value::Text(c[0].to_string()),
    }
}

/// " (did you mean `x`?)" for a close match.
fn suggest<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> String {
    candidates
        .map(|c| (edit_distance(name, c), c))
        .filter(|(d, c)| *d <= 2.max(c.len() / 4))
        .min()
        .map(|(_, c)| format!(" (did you mean `{c}`?)"))
        .unwrap_or_default()
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + (ca != *cb) as usize).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}
