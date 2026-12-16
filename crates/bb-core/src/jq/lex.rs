//! Tokens of the jq filter language.

use super::SyntaxError;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    /// `.`
    Dot,
    /// `..`
    DotDot,
    /// `.name`
    Field(String),
    /// Any word, including keywords (`if`, `and`, ...) and `true`/`false`/`null`.
    Ident(String),
    /// `$name`
    Var(String),
    /// `@name`
    Format(String),
    Int(i64),
    Float(f64),
    Str(Vec<Part>),
    Pipe,
    Comma,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Colon,
    Semi,
    Question,
    /// Arithmetic, comparison, `//` and assignment operators.
    Op(&'static str),
}

/// A piece of a string literal: text, or a `\(...)` interpolation.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Lit(String),
    Interp(Vec<Token>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    /// Character offset in the filter, for error messages.
    pub pos: usize,
}

const OPS: &[&str] =
    &["//=", "|=", "+=", "-=", "*=", "/=", "%=", "==", "!=", "<=", ">=", "//", "+", "-", "*", "/", "%", "<", ">", "="];

pub fn lex(src: &str) -> Result<Vec<Token>, SyntaxError> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    lex_until(&chars, &mut i, false)
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn word(chars: &[char], i: &mut usize) -> String {
    let start = *i;
    while *i < chars.len() && is_ident(chars[*i]) {
        *i += 1;
    }
    chars[start..*i].iter().collect()
}

/// Lex tokens. With `interp`, stop after the `)` that closes a `\(`.
fn lex_until(chars: &[char], i: &mut usize, interp: bool) -> Result<Vec<Token>, SyntaxError> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    loop {
        while *i < chars.len() && chars[*i].is_whitespace() {
            *i += 1;
        }
        let Some(&c) = chars.get(*i) else {
            if interp {
                return Err(SyntaxError::new(*i, "unterminated string interpolation"));
            }
            return Ok(out);
        };
        let pos = *i;
        let next = chars.get(*i + 1).copied();
        let tok = match c {
            '#' => {
                while *i < chars.len() && chars[*i] != '\n' {
                    *i += 1;
                }
                continue;
            }
            '"' => {
                *i += 1;
                string(chars, i, pos)?
            }
            '.' if next == Some('.') => {
                *i += 2;
                Tok::DotDot
            }
            '.' if next.is_some_and(is_ident_start) => {
                *i += 1;
                Tok::Field(word(chars, i))
            }
            '.' => {
                *i += 1;
                Tok::Dot
            }
            '$' | '@' => {
                *i += 1;
                let name = word(chars, i);
                if name.is_empty() {
                    return Err(SyntaxError::new(pos, format!("expected a name after `{c}`")));
                }
                if c == '$' { Tok::Var(name) } else { Tok::Format(name) }
            }
            c if c.is_ascii_digit() => number(chars, i)?,
            c if is_ident_start(c) => Tok::Ident(word(chars, i)),
            '(' => {
                *i += 1;
                depth += 1;
                Tok::LParen
            }
            ')' => {
                *i += 1;
                if interp && depth == 0 {
                    return Ok(out);
                }
                depth = depth.saturating_sub(1);
                Tok::RParen
            }
            '|' if next != Some('=') => {
                *i += 1;
                Tok::Pipe
            }
            ',' | '[' | ']' | '{' | '}' | ':' | ';' | '?' => {
                *i += 1;
                match c {
                    ',' => Tok::Comma,
                    '[' => Tok::LBracket,
                    ']' => Tok::RBracket,
                    '{' => Tok::LBrace,
                    '}' => Tok::RBrace,
                    ':' => Tok::Colon,
                    ';' => Tok::Semi,
                    _ => Tok::Question,
                }
            }
            _ => {
                let rest: String = chars[*i..chars.len().min(*i + 3)].iter().collect();
                let Some(op) = OPS.iter().find(|op| rest.starts_with(**op)) else {
                    return Err(SyntaxError::new(pos, format!("unexpected character `{c}`")));
                };
                *i += op.len();
                Tok::Op(op)
            }
        };
        out.push(Token { tok, pos });
    }
}

fn number(chars: &[char], i: &mut usize) -> Result<Tok, SyntaxError> {
    let start = *i;
    let digits = |i: &mut usize| {
        while *i < chars.len() && chars[*i].is_ascii_digit() {
            *i += 1;
        }
    };
    digits(i);
    let mut float = false;
    if chars.get(*i) == Some(&'.') && chars.get(*i + 1).is_some_and(char::is_ascii_digit) {
        float = true;
        *i += 1;
        digits(i);
    }
    if matches!(chars.get(*i), Some('e' | 'E')) {
        let mut j = *i + 1;
        if matches!(chars.get(j), Some('+' | '-')) {
            j += 1;
        }
        if chars.get(j).is_some_and(char::is_ascii_digit) {
            float = true;
            *i = j;
            digits(i);
        }
    }
    let s: String = chars[start..*i].iter().collect();
    if !float && let Ok(n) = s.parse() {
        return Ok(Tok::Int(n));
    }
    s.parse().map(Tok::Float).map_err(|_| SyntaxError::new(start, format!("invalid number `{s}`")))
}

/// A string literal; `i` is just past the opening quote.
fn string(chars: &[char], i: &mut usize, start: usize) -> Result<Tok, SyntaxError> {
    let mut parts = Vec::new();
    let mut buf = String::new();
    loop {
        let Some(&c) = chars.get(*i) else {
            return Err(SyntaxError::new(start, "unterminated string"));
        };
        *i += 1;
        match c {
            '"' => break,
            '\\' => {
                let Some(&e) = chars.get(*i) else {
                    return Err(SyntaxError::new(start, "unterminated string"));
                };
                *i += 1;
                match e {
                    'n' => buf.push('\n'),
                    't' => buf.push('\t'),
                    'r' => buf.push('\r'),
                    'b' => buf.push('\u{8}'),
                    'f' => buf.push('\u{c}'),
                    '/' | '\\' | '"' => buf.push(e),
                    'u' => buf.push(unicode_escape(chars, i)?),
                    '(' => {
                        if !buf.is_empty() {
                            parts.push(Part::Lit(std::mem::take(&mut buf)));
                        }
                        parts.push(Part::Interp(lex_until(chars, i, true)?));
                    }
                    _ => return Err(SyntaxError::new(*i - 2, format!("invalid escape `\\{e}`"))),
                }
            }
            _ => buf.push(c),
        }
    }
    if !buf.is_empty() || parts.is_empty() {
        parts.push(Part::Lit(buf));
    }
    Ok(Tok::Str(parts))
}

fn unicode_escape(chars: &[char], i: &mut usize) -> Result<char, SyntaxError> {
    let hex4 = |i: &mut usize| -> Result<u32, SyntaxError> {
        let s: String = chars.get(*i..*i + 4).unwrap_or_default().iter().collect();
        let n = u32::from_str_radix(&s, 16).map_err(|_| SyntaxError::new(*i, "invalid \\u escape"))?;
        *i += 4;
        Ok(n)
    };
    let hi = hex4(i)?;
    if (0xD800..0xDC00).contains(&hi) && chars.get(*i) == Some(&'\\') && chars.get(*i + 1) == Some(&'u') {
        *i += 2;
        let lo = hex4(i)?;
        let c = 0x10000 + ((hi - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF);
        return char::from_u32(c).ok_or_else(|| SyntaxError::new(*i, "invalid surrogate pair"));
    }
    char::from_u32(hi).ok_or_else(|| SyntaxError::new(*i, "invalid \\u escape"))
}
