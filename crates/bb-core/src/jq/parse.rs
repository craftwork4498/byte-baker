//! Parser for jq filters. Precedence, lowest first:
//! `|`, `,`, `//` (right), assignment (`=`, `|=`, `+=`, ...), `or`, `and`,
//! comparison, `+ -`, `* / %`, unary `-`, postfix (`.a`, `[i]`, `[]`, `?`).

use super::SyntaxError;
use super::builtins::builtin_arity;
use super::lex::{Part, Tok, Token};
use super::value::FORMATS;
use crate::Value;

#[derive(Debug, Clone)]
pub enum Expr {
    Identity,
    /// `..`
    Recurse,
    Literal(Value),
    Str(Option<String>, Vec<StrPart>),
    /// `@base64` etc. applied to `.`
    Format(String),
    Index(Box<Expr>, Box<Expr>),
    Slice(Box<Expr>, Option<Box<Expr>>, Option<Box<Expr>>),
    Iterate(Box<Expr>),
    Try(Box<Expr>, Option<Box<Expr>>),
    Array(Option<Box<Expr>>),
    Object(Vec<(Expr, Expr)>),
    Neg(Box<Expr>),
    Pipe(Box<Expr>, Box<Expr>),
    Comma(Box<Expr>, Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Alt(Box<Expr>, Box<Expr>),
    If(Vec<(Expr, Expr)>, Option<Box<Expr>>),
    Reduce(Box<Expr>, Pattern, Box<Expr>, Box<Expr>),
    Foreach(Box<Expr>, Pattern, Box<Expr>, Box<Expr>, Option<Box<Expr>>),
    As(Box<Expr>, Pattern, Box<Expr>),
    Var(String),
    Call(String, Vec<Expr>),
    Assign(AssignOp, Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone)]
pub enum StrPart {
    Lit(String),
    Interp(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AssignOp {
    /// `=`
    Set,
    /// `|=`
    Update,
    /// `+=`, `-=`, ...
    Arith(BinOp),
    /// `//=`
    Alt,
}

/// Destructuring target of `as`, `reduce` and `foreach`.
#[derive(Debug, Clone)]
pub enum Pattern {
    Var(String),
    Array(Vec<Pattern>),
    Object(Vec<(Expr, Pattern)>),
}

const KEYWORDS: &[&str] =
    &["if", "then", "elif", "else", "end", "as", "and", "or", "reduce", "foreach", "try", "catch", "def", "label"];

pub fn parse(toks: Vec<Token>, len: usize) -> Result<Expr, SyntaxError> {
    let mut p = Parser { toks, pos: 0, end: len, memo: Default::default() };
    let e = p.pipe()?;
    match p.peek() {
        None => Ok(e),
        Some(Tok::RParen) => Err(p.err("unmatched `)`")),
        Some(t) => Err(p.err(format!("unexpected {}", describe(t)))),
    }
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    /// Position reported for errors at the end of input.
    end: usize,
    /// Postfix parses by start position. `pipe` parses a term speculatively
    /// to look for `as`; without this, nested parentheses would be parsed
    /// an exponential number of times.
    memo: std::collections::HashMap<usize, Result<(Expr, usize), SyntaxError>>,
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(w) => format!("`{w}`"),
        Tok::Field(f) => format!("`.{f}`"),
        Tok::Var(v) => format!("`${v}`"),
        Tok::Format(f) => format!("`@{f}`"),
        Tok::Int(n) => format!("`{n}`"),
        Tok::Float(n) => format!("`{n}`"),
        Tok::Str(_) => "string".into(),
        Tok::Op(o) => format!("`{o}`"),
        Tok::Dot => "`.`".into(),
        Tok::DotDot => "`..`".into(),
        Tok::Pipe => "`|`".into(),
        Tok::Comma => "`,`".into(),
        Tok::LParen => "`(`".into(),
        Tok::RParen => "`)`".into(),
        Tok::LBracket => "`[`".into(),
        Tok::RBracket => "`]`".into(),
        Tok::LBrace => "`{`".into(),
        Tok::RBrace => "`}`".into(),
        Tok::Colon => "`:`".into(),
        Tok::Semi => "`;`".into(),
        Tok::Question => "`?`".into(),
    }
}

fn bx(e: Expr) -> Box<Expr> {
    Box::new(e)
}

fn lit(s: &str) -> Expr {
    Expr::Literal(Value::Text(s.to_owned()))
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|t| &t.tok)
    }

    fn peek_at(&self, n: usize) -> Option<&Tok> {
        self.toks.get(self.pos + n).map(|t| &t.tok)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).map(|t| t.tok.clone());
        self.pos += 1;
        t
    }

    fn err(&self, msg: impl Into<String>) -> SyntaxError {
        SyntaxError::new(self.toks.get(self.pos).map_or(self.end, |t| t.pos), msg)
    }

    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == Some(t) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, t: &Tok) -> Result<(), SyntaxError> {
        if self.eat(t) {
            return Ok(());
        }
        let found = self.peek().map_or("end of filter".into(), describe);
        Err(self.err(format!("expected {}, found {found}", describe(t))))
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(w)) if w == kw)
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        let yes = self.is_kw(kw);
        if yes {
            self.pos += 1;
        }
        yes
    }

    fn expect_kw(&mut self, kw: &str) -> Result<(), SyntaxError> {
        if self.eat_kw(kw) { Ok(()) } else { Err(self.err(format!("expected `{kw}`"))) }
    }

    fn pipe(&mut self) -> Result<Expr, SyntaxError> {
        // `Term as $x | body`
        let save = self.pos;
        if let Ok(src) = self.postfix()
            && self.eat_kw("as")
        {
            let pat = self.pattern()?;
            self.expect(&Tok::Pipe)?;
            let body = self.pipe()?;
            return Ok(Expr::As(bx(src), pat, bx(body)));
        }
        self.pos = save;
        let lhs = self.comma()?;
        if self.eat(&Tok::Pipe) {
            return Ok(Expr::Pipe(bx(lhs), bx(self.pipe()?)));
        }
        Ok(lhs)
    }

    fn comma(&mut self) -> Result<Expr, SyntaxError> {
        let mut l = self.alt()?;
        while self.eat(&Tok::Comma) {
            l = Expr::Comma(bx(l), bx(self.alt()?));
        }
        Ok(l)
    }

    fn alt(&mut self) -> Result<Expr, SyntaxError> {
        let l = self.assign()?;
        if self.eat(&Tok::Op("//")) {
            return Ok(Expr::Alt(bx(l), bx(self.alt()?)));
        }
        Ok(l)
    }

    fn assign(&mut self) -> Result<Expr, SyntaxError> {
        let l = self.or()?;
        let op = match self.peek() {
            Some(Tok::Op("=")) => AssignOp::Set,
            Some(Tok::Op("|=")) => AssignOp::Update,
            Some(Tok::Op("+=")) => AssignOp::Arith(BinOp::Add),
            Some(Tok::Op("-=")) => AssignOp::Arith(BinOp::Sub),
            Some(Tok::Op("*=")) => AssignOp::Arith(BinOp::Mul),
            Some(Tok::Op("/=")) => AssignOp::Arith(BinOp::Div),
            Some(Tok::Op("%=")) => AssignOp::Arith(BinOp::Mod),
            Some(Tok::Op("//=")) => AssignOp::Alt,
            _ => return Ok(l),
        };
        self.pos += 1;
        Ok(Expr::Assign(op, bx(l), bx(self.or()?)))
    }

    fn or(&mut self) -> Result<Expr, SyntaxError> {
        let mut l = self.and()?;
        while self.eat_kw("or") {
            l = Expr::Or(bx(l), bx(self.and()?));
        }
        Ok(l)
    }

    fn and(&mut self) -> Result<Expr, SyntaxError> {
        let mut l = self.compare()?;
        while self.eat_kw("and") {
            l = Expr::And(bx(l), bx(self.compare()?));
        }
        Ok(l)
    }

    fn compare(&mut self) -> Result<Expr, SyntaxError> {
        let l = self.additive()?;
        let op = match self.peek() {
            Some(Tok::Op("==")) => BinOp::Eq,
            Some(Tok::Op("!=")) => BinOp::Ne,
            Some(Tok::Op("<")) => BinOp::Lt,
            Some(Tok::Op("<=")) => BinOp::Le,
            Some(Tok::Op(">")) => BinOp::Gt,
            Some(Tok::Op(">=")) => BinOp::Ge,
            _ => return Ok(l),
        };
        self.pos += 1;
        Ok(Expr::Bin(op, bx(l), bx(self.additive()?)))
    }

    fn additive(&mut self) -> Result<Expr, SyntaxError> {
        let mut l = self.multiplicative()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("+")) => BinOp::Add,
                Some(Tok::Op("-")) => BinOp::Sub,
                _ => return Ok(l),
            };
            self.pos += 1;
            l = Expr::Bin(op, bx(l), bx(self.multiplicative()?));
        }
    }

    fn multiplicative(&mut self) -> Result<Expr, SyntaxError> {
        let mut l = self.unary()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("*")) => BinOp::Mul,
                Some(Tok::Op("/")) => BinOp::Div,
                Some(Tok::Op("%")) => BinOp::Mod,
                _ => return Ok(l),
            };
            self.pos += 1;
            l = Expr::Bin(op, bx(l), bx(self.unary()?));
        }
    }

    fn unary(&mut self) -> Result<Expr, SyntaxError> {
        if self.eat(&Tok::Op("-")) {
            return Ok(Expr::Neg(bx(self.unary()?)));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr, SyntaxError> {
        let start = self.pos;
        if let Some(done) = self.memo.get(&start) {
            let (e, end) = done.clone()?;
            self.pos = end;
            return Ok(e);
        }
        let res = self.postfix_uncached();
        self.memo.insert(start, res.clone().map(|e| (e, self.pos)));
        res
    }

    fn postfix_uncached(&mut self) -> Result<Expr, SyntaxError> {
        let mut t = self.primary()?;
        loop {
            match (self.peek(), self.peek_at(1)) {
                (Some(Tok::Field(_)), _) => {
                    let Some(Tok::Field(f)) = self.next() else { unreachable!() };
                    t = Expr::Index(bx(t), bx(lit(&f)));
                }
                (Some(Tok::Dot), Some(Tok::Str(_))) => {
                    self.pos += 1;
                    let key = self.string_token()?;
                    t = Expr::Index(bx(t), bx(key));
                }
                (Some(Tok::Dot), Some(Tok::LBracket)) => {
                    self.pos += 1;
                    t = self.bracket(t)?;
                }
                (Some(Tok::LBracket), _) => t = self.bracket(t)?,
                (Some(Tok::Question), _) => {
                    self.pos += 1;
                    t = Expr::Try(bx(t), None);
                }
                _ => return Ok(t),
            }
        }
    }

    /// `[]`, `[e]`, `[a:b]` after a term.
    fn bracket(&mut self, t: Expr) -> Result<Expr, SyntaxError> {
        self.expect(&Tok::LBracket)?;
        if self.eat(&Tok::RBracket) {
            return Ok(Expr::Iterate(bx(t)));
        }
        if self.eat(&Tok::Colon) {
            let to = self.pipe()?;
            self.expect(&Tok::RBracket)?;
            return Ok(Expr::Slice(bx(t), None, Some(bx(to))));
        }
        let e = self.pipe()?;
        if self.eat(&Tok::Colon) {
            if self.eat(&Tok::RBracket) {
                return Ok(Expr::Slice(bx(t), Some(bx(e)), None));
            }
            let to = self.pipe()?;
            self.expect(&Tok::RBracket)?;
            return Ok(Expr::Slice(bx(t), Some(bx(e)), Some(bx(to))));
        }
        self.expect(&Tok::RBracket)?;
        Ok(Expr::Index(bx(t), bx(e)))
    }

    fn string_token(&mut self) -> Result<Expr, SyntaxError> {
        match self.next() {
            Some(Tok::Str(parts)) => self.string(None, parts),
            _ => Err(self.err("expected a string")),
        }
    }

    fn string(&self, format: Option<String>, parts: Vec<Part>) -> Result<Expr, SyntaxError> {
        let parts = parts
            .into_iter()
            .map(|p| match p {
                Part::Lit(s) => Ok(StrPart::Lit(s)),
                Part::Interp(toks) => {
                    let end = toks.last().map_or(self.end, |t| t.pos);
                    parse(toks, end).map(StrPart::Interp)
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        // A plain literal string is just a value.
        if format.is_none()
            && let [StrPart::Lit(s)] = parts.as_slice()
        {
            return Ok(lit(s));
        }
        Ok(Expr::Str(format, parts))
    }

    fn primary(&mut self) -> Result<Expr, SyntaxError> {
        let start = self.pos;
        let Some(tok) = self.next() else {
            return Err(self.err("unexpected end of filter"));
        };
        Ok(match tok {
            Tok::Dot => {
                if matches!(self.peek(), Some(Tok::Str(_))) {
                    Expr::Index(bx(Expr::Identity), bx(self.string_token()?))
                } else {
                    Expr::Identity
                }
            }
            Tok::DotDot => Expr::Recurse,
            Tok::Field(f) => Expr::Index(bx(Expr::Identity), bx(lit(&f))),
            Tok::Int(n) => Expr::Literal(Value::Int(n)),
            Tok::Float(n) => Expr::Literal(Value::Float(n)),
            Tok::Str(parts) => self.string(None, parts)?,
            Tok::Format(f) => {
                if !FORMATS.contains(&f.as_str()) {
                    self.pos = start;
                    return Err(self.err(format!("unknown format `@{f}`")));
                }
                match self.peek() {
                    Some(Tok::Str(_)) => {
                        let Some(Tok::Str(parts)) = self.next() else { unreachable!() };
                        self.string(Some(f), parts)?
                    }
                    _ => Expr::Format(f),
                }
            }
            Tok::Var(v) => Expr::Var(v),
            Tok::LParen => {
                let e = self.pipe()?;
                self.expect(&Tok::RParen)?;
                e
            }
            Tok::LBracket => {
                if self.eat(&Tok::RBracket) {
                    Expr::Array(None)
                } else {
                    let e = self.pipe()?;
                    self.expect(&Tok::RBracket)?;
                    Expr::Array(Some(bx(e)))
                }
            }
            Tok::LBrace => self.object()?,
            Tok::Ident(w) => match w.as_str() {
                "true" => Expr::Literal(Value::Bool(true)),
                "false" => Expr::Literal(Value::Bool(false)),
                "null" => Expr::Literal(Value::Null),
                "if" => self.if_rest()?,
                "try" => {
                    let body = self.postfix()?;
                    let handler = if self.eat_kw("catch") { Some(bx(self.postfix()?)) } else { None };
                    Expr::Try(bx(body), handler)
                }
                "reduce" | "foreach" => {
                    let src = self.postfix()?;
                    self.expect_kw("as")?;
                    let pat = self.pattern()?;
                    self.expect(&Tok::LParen)?;
                    let init = self.pipe()?;
                    self.expect(&Tok::Semi)?;
                    let update = self.pipe()?;
                    if w == "reduce" {
                        self.expect(&Tok::RParen)?;
                        Expr::Reduce(bx(src), pat, bx(init), bx(update))
                    } else {
                        let extract = if self.eat(&Tok::Semi) { Some(bx(self.pipe()?)) } else { None };
                        self.expect(&Tok::RParen)?;
                        Expr::Foreach(bx(src), pat, bx(init), bx(update), extract)
                    }
                }
                "def" | "label" => {
                    self.pos = start;
                    return Err(self.err(format!("`{w}` is not supported")));
                }
                kw if KEYWORDS.contains(&kw) => {
                    self.pos = start;
                    return Err(self.err(format!("unexpected `{kw}`")));
                }
                _ => {
                    let mut args = Vec::new();
                    if self.eat(&Tok::LParen) {
                        loop {
                            args.push(self.pipe()?);
                            if !self.eat(&Tok::Semi) {
                                break;
                            }
                        }
                        self.expect(&Tok::RParen)?;
                    }
                    match builtin_arity(&w) {
                        Some(arities) if arities.contains(&args.len()) => {}
                        Some(arities) => {
                            self.pos = start;
                            let want: Vec<String> = arities.iter().map(|a| a.to_string()).collect();
                            return Err(self.err(format!(
                                "{w} takes {} argument(s), not {}",
                                want.join(" or "),
                                args.len()
                            )));
                        }
                        None => {
                            self.pos = start;
                            return Err(self.err(format!("unknown function `{w}`")));
                        }
                    }
                    Expr::Call(w, args)
                }
            },
            t => {
                self.pos = start;
                return Err(self.err(format!("unexpected {}", describe(&t))));
            }
        })
    }

    /// After `if`.
    fn if_rest(&mut self) -> Result<Expr, SyntaxError> {
        let mut branches = Vec::new();
        loop {
            let cond = self.pipe()?;
            self.expect_kw("then")?;
            branches.push((cond, self.pipe()?));
            if self.eat_kw("elif") {
                continue;
            }
            let otherwise = if self.eat_kw("else") { Some(bx(self.pipe()?)) } else { None };
            self.expect_kw("end")?;
            return Ok(Expr::If(branches, otherwise));
        }
    }

    /// After `{`.
    fn object(&mut self) -> Result<Expr, SyntaxError> {
        let mut entries = Vec::new();
        if self.eat(&Tok::RBrace) {
            return Ok(Expr::Object(entries));
        }
        loop {
            let entry = match self.next() {
                Some(Tok::Ident(w)) => {
                    if self.eat(&Tok::Colon) {
                        (lit(&w), self.object_value()?)
                    } else {
                        (lit(&w), Expr::Index(bx(Expr::Identity), bx(lit(&w))))
                    }
                }
                Some(Tok::Var(v)) => (lit(&v), Expr::Var(v)),
                Some(Tok::Str(parts)) => {
                    let key = self.string(None, parts)?;
                    if self.eat(&Tok::Colon) {
                        (key, self.object_value()?)
                    } else {
                        (key.clone(), Expr::Index(bx(Expr::Identity), bx(key)))
                    }
                }
                Some(Tok::LParen) => {
                    let key = self.pipe()?;
                    self.expect(&Tok::RParen)?;
                    self.expect(&Tok::Colon)?;
                    (key, self.object_value()?)
                }
                _ => {
                    self.pos -= 1;
                    return Err(self.err("expected an object key"));
                }
            };
            entries.push(entry);
            if self.eat(&Tok::Comma) {
                continue;
            }
            self.expect(&Tok::RBrace)?;
            return Ok(Expr::Object(entries));
        }
    }

    /// An object value: no `,` (it separates entries), but `|` is allowed.
    fn object_value(&mut self) -> Result<Expr, SyntaxError> {
        let mut e = self.alt()?;
        while self.eat(&Tok::Pipe) {
            e = Expr::Pipe(bx(e), bx(self.alt()?));
        }
        Ok(e)
    }

    fn pattern(&mut self) -> Result<Pattern, SyntaxError> {
        match self.next() {
            Some(Tok::Var(v)) => Ok(Pattern::Var(v)),
            Some(Tok::LBracket) => {
                let mut items = Vec::new();
                loop {
                    items.push(self.pattern()?);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(&Tok::RBracket)?;
                Ok(Pattern::Array(items))
            }
            Some(Tok::LBrace) => {
                let mut entries = Vec::new();
                loop {
                    let entry = match self.next() {
                        Some(Tok::Var(v)) => (lit(&v), Pattern::Var(v)),
                        Some(Tok::Ident(w)) => {
                            self.expect(&Tok::Colon)?;
                            (lit(&w), self.pattern()?)
                        }
                        Some(Tok::Str(parts)) => {
                            let key = self.string(None, parts)?;
                            self.expect(&Tok::Colon)?;
                            (key, self.pattern()?)
                        }
                        Some(Tok::LParen) => {
                            let key = self.pipe()?;
                            self.expect(&Tok::RParen)?;
                            self.expect(&Tok::Colon)?;
                            (key, self.pattern()?)
                        }
                        _ => {
                            self.pos -= 1;
                            return Err(self.err("expected `$name` or `key: pattern`"));
                        }
                    };
                    entries.push(entry);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(&Tok::RBrace)?;
                Ok(Pattern::Object(entries))
            }
            _ => {
                self.pos -= 1;
                Err(self.err("expected `$name`, `[...]` or `{...}` after `as`"))
            }
        }
    }
}
