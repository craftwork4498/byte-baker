//! Tokeniser for the recipe DSL.

use super::Diagnostic;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    /// `$name`
    Var(String),
    Str(String),
    Int(i64),
    Float(f64),
    LParen,
    RParen,
    LBrace,
    RBrace,
    Comma,
    Eq,
    Pipe,
    Semi,
    Newline,
    Bang,
    Minus,
    /// `# text` (`text` without the `#` and one space after it). `own_line`:
    /// nothing comes before it on its line.
    Comment {
        text: String,
        own_line: bool,
    },
    Eof,
}

impl Tok {
    pub fn describe(&self) -> String {
        match self {
            Tok::Ident(s) => format!("`{s}`"),
            Tok::Var(s) => format!("`${s}`"),
            Tok::Str(_) => "string".into(),
            Tok::Int(_) | Tok::Float(_) => "number".into(),
            Tok::LParen => "`(`".into(),
            Tok::RParen => "`)`".into(),
            Tok::LBrace => "`{`".into(),
            Tok::RBrace => "`}`".into(),
            Tok::Comma => "`,`".into(),
            Tok::Eq => "`=`".into(),
            Tok::Pipe => "`|`".into(),
            Tok::Semi => "`;`".into(),
            Tok::Newline => "end of line".into(),
            Tok::Bang => "`!`".into(),
            Tok::Minus => "`-`".into(),
            Tok::Comment { .. } => "comment".into(),
            Tok::Eof => "end of input".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub pos: Pos,
}

pub fn lex(src: &str) -> Result<Vec<Token>, Diagnostic> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut line = 1;
    let mut col = 1;
    let mut out = Vec::new();

    macro_rules! bump {
        () => {{
            let c = chars[i];
            i += 1;
            if c == '\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
            c
        }};
    }

    while i < chars.len() {
        let c = chars[i];
        let pos = Pos { line, col };
        let err = |msg: String| Diagnostic { line: pos.line, col: pos.col, message: msg };
        let simple = match c {
            '(' => Some(Tok::LParen),
            ')' => Some(Tok::RParen),
            '{' => Some(Tok::LBrace),
            '}' => Some(Tok::RBrace),
            ',' => Some(Tok::Comma),
            '=' => Some(Tok::Eq),
            '|' => Some(Tok::Pipe),
            ';' => Some(Tok::Semi),
            '!' => Some(Tok::Bang),
            '\n' => Some(Tok::Newline),
            _ => None,
        };
        if let Some(tok) = simple {
            bump!();
            out.push(Token { tok, pos });
            continue;
        }
        if c == '#' {
            let own_line = out.last().is_none_or(|t: &Token| t.pos.line < line);
            bump!();
            let mut text = String::new();
            while i < chars.len() && chars[i] != '\n' {
                text.push(bump!());
            }
            let text = text.strip_prefix(' ').unwrap_or(&text).trim_end().to_string();
            out.push(Token { tok: Tok::Comment { text, own_line }, pos });
            continue;
        }
        if c.is_whitespace() {
            bump!();
            continue;
        }
        // Raw strings: r"..." or r#"..."# (any number of #s), no escapes.
        let hashes = chars[i + 1..].iter().take_while(|&&h| h == '#').count();
        if c == 'r' && chars.get(i + 1 + hashes) == Some(&'"') {
            for _ in 0..hashes + 2 {
                bump!();
            }
            let mut s = String::new();
            loop {
                match chars.get(i) {
                    None => return Err(err("unterminated raw string".into())),
                    Some('"') if chars[i + 1..].iter().take(hashes).filter(|&&h| h == '#').count() == hashes => {
                        for _ in 0..hashes + 1 {
                            bump!();
                        }
                        break;
                    }
                    Some(_) => s.push(bump!()),
                }
            }
            out.push(Token { tok: Tok::Str(s), pos });
            continue;
        }
        if c == '"' {
            bump!();
            let mut s = String::new();
            loop {
                let Some(&ch) = chars.get(i) else {
                    return Err(err("unterminated string".into()));
                };
                bump!();
                match ch {
                    '"' => break,
                    '\\' => {
                        let Some(&e) = chars.get(i) else {
                            return Err(err("unterminated string".into()));
                        };
                        bump!();
                        match e {
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            'r' => s.push('\r'),
                            '0' => s.push('\0'),
                            '\\' => s.push('\\'),
                            '"' => s.push('"'),
                            '\'' => s.push('\''),
                            'x' => {
                                let h: String = chars.get(i..i + 2).map(|c| c.iter().collect()).unwrap_or_default();
                                let v = u8::from_str_radix(&h, 16)
                                    .ok()
                                    .filter(|v| *v < 0x80)
                                    .ok_or_else(|| err(format!("bad \\x escape {h:?} (must be 00-7f)")))?;
                                bump!();
                                bump!();
                                s.push(v as char);
                            }
                            'u' => {
                                if chars.get(i) != Some(&'{') {
                                    return Err(err("expected \\u{...}".into()));
                                }
                                bump!();
                                let mut h = String::new();
                                while let Some(&d) = chars.get(i) {
                                    bump!();
                                    if d == '}' {
                                        break;
                                    }
                                    h.push(d);
                                }
                                let ch = u32::from_str_radix(&h, 16)
                                    .ok()
                                    .and_then(char::from_u32)
                                    .ok_or_else(|| err(format!("bad unicode escape {h:?}")))?;
                                s.push(ch);
                            }
                            other => return Err(err(format!("unknown escape \\{other}"))),
                        }
                    }
                    ch => s.push(ch),
                }
            }
            out.push(Token { tok: Tok::Str(s), pos });
            continue;
        }
        if c.is_ascii_digit() || (c == '-' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let mut s = String::new();
            s.push(bump!());
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '.' || chars[i] == '_') {
                s.push(bump!());
            }
            let s = s.replace('_', "");
            let tok = if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("-0x")) {
                let v = i64::from_str_radix(h, 16).map_err(|_| err(format!("bad number {s:?}")))?;
                Tok::Int(if s.starts_with('-') { -v } else { v })
            } else if let Ok(v) = s.parse::<i64>() {
                Tok::Int(v)
            } else {
                Tok::Float(s.parse().map_err(|_| err(format!("bad number {s:?}")))?)
            };
            out.push(Token { tok, pos });
            continue;
        }
        if c == '$' {
            bump!();
            let mut s = String::new();
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                s.push(bump!());
            }
            if s.is_empty() {
                return Err(err("expected a variable name after `$`".into()));
            }
            out.push(Token { tok: Tok::Var(s), pos });
            continue;
        }
        if c == '-' {
            bump!();
            out.push(Token { tok: Tok::Minus, pos });
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let mut s = String::new();
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                s.push(bump!());
            }
            out.push(Token { tok: Tok::Ident(s), pos });
            continue;
        }
        return Err(err(format!("unexpected character {c:?}")));
    }
    out.push(Token { tok: Tok::Eof, pos: Pos { line, col } });
    Ok(out)
}
