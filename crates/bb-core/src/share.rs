//! Share links: a recipe, its settings and optionally the input, packed
//! into the web app's URL fragment as `#z=<data>`. `data` is JSON
//! (`{"r": dsl, "l": per_line, "v": [[name, value]...], "i": input}`), raw
//! deflate and base64url. The fragment never reaches the server, so nothing
//! is uploaded: the link itself carries everything.
//!
//! The web app's Share button and `bytebaker share` both use this module.

use std::io::{Read, Write};

use crate::Value;

/// The data a recipe runs on in the web app: typed text, or a dropped file.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Text(String),
    File { name: String, bytes: Vec<u8> },
}

impl Input {
    pub fn to_value(&self) -> Value {
        match self {
            Input::Text(s) => Value::Text(s.clone()),
            Input::File { bytes, .. } => Value::Bytes(bytes.clone()),
        }
    }

    /// JSON form, for localStorage and share links: `{"text": ...}` or
    /// `{"file": name, "latin1": ...}` (one char per byte, so any bytes
    /// survive as JSON).
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Input::Text(s) => serde_json::json!({ "text": s }),
            Input::File { name, bytes } => {
                serde_json::json!({ "file": name, "latin1": bytes.iter().map(|&b| b as char).collect::<String>() })
            }
        }
    }

    pub fn from_json(j: &serde_json::Value) -> Option<Input> {
        if let Some(t) = j.get("text").and_then(|t| t.as_str()) {
            return Some(Input::Text(t.to_string()));
        }
        let name = j.get("file")?.as_str()?.to_string();
        let bytes = j.get("latin1")?.as_str()?.chars().map(|c| u8::try_from(c).ok()).collect::<Option<_>>()?;
        Some(Input::File { name, bytes })
    }

    pub fn size(&self) -> usize {
        self.bytes().len()
    }

    pub fn bytes(&self) -> &[u8] {
        match self {
            Input::Text(s) => s.as_bytes(),
            Input::File { bytes, .. } => bytes,
        }
    }

    pub fn name(&self) -> String {
        match self {
            Input::Text(_) => "input".into(),
            Input::File { name, .. } => name.clone(),
        }
    }

    /// Lines as `bytebaker run --lines` would read them.
    pub fn records(&self) -> Vec<Value> {
        let bytes = self.bytes();
        let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        if bytes.is_empty() {
            return vec![];
        }
        bytes
            .split(|&b| b == b'\n')
            .map(|l| {
                let l = l.strip_suffix(b"\r").unwrap_or(l);
                match std::str::from_utf8(l) {
                    Ok(s) => Value::Text(s.to_string()),
                    Err(_) => Value::Bytes(l.to_vec()),
                }
            })
            .collect()
    }
}

/// What a share link restores.
#[derive(Debug, Default, PartialEq)]
pub struct Shared {
    pub recipe: String,
    pub per_line: bool,
    pub vars: Vec<(String, String)>,
    pub input: Option<Input>,
}

/// Bigger inputs can't go in a link (browsers cap URLs at a few MB).
pub const MAX_SHARED_INPUT: usize = 1 << 20;
/// Links longer than this may be cut off by chat apps and mail clients.
pub const LONG_LINK: usize = 8000;
/// Most a link may inflate to, so a crafted one can't exhaust memory.
const MAX_INFLATED: u64 = 64 << 20;

/// A share link: the web app's address (any fragment is dropped) plus the data.
pub fn link(app_url: &str, s: &Shared) -> String {
    format!("{}#z={}", app_url.split('#').next().unwrap_or_default(), encode(s))
}

/// The data after `#z=` in a share link.
pub fn encode(s: &Shared) -> String {
    let mut j = serde_json::json!({ "r": s.recipe });
    if s.per_line {
        j["l"] = true.into();
    }
    if !s.vars.is_empty() {
        j["v"] = s.vars.iter().map(|(k, v)| serde_json::json!([k, v])).collect();
    }
    if let Some(i) = &s.input {
        j["i"] = i.to_json();
    }
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(j.to_string().as_bytes()).expect("writing to a Vec can't fail");
    b64url_encode(&z.finish().expect("writing to a Vec can't fail"))
}

/// Read the data after `#z=`; `None` if it's damaged.
pub fn decode(data: &str) -> Option<Shared> {
    let mut json = Vec::new();
    flate2::read::DeflateDecoder::new(&b64url_decode(data)?[..]).take(MAX_INFLATED).read_to_end(&mut json).ok()?;
    let j: serde_json::Value = serde_json::from_slice(&json).ok()?;
    let vars = match j.get("v") {
        None => vec![],
        Some(v) => v
            .as_array()?
            .iter()
            .map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string())))
            .collect::<Option<_>>()?,
    };
    Some(Shared {
        recipe: j.get("r")?.as_str()?.to_string(),
        per_line: j.get("l").and_then(|l| l.as_bool()).unwrap_or(false),
        vars,
        input: match j.get("i") {
            None => None,
            Some(i) => Some(Input::from_json(i)?),
        },
    })
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64url without padding: safe in a URL fragment as is.
fn b64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        acc = acc << 6 | B64.iter().position(|&b| b == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_round_trips() {
        for n in 0..70 {
            let data: Vec<u8> = (0..n).map(|i| (i * 37 + n) as u8).collect();
            let enc = b64url_encode(&data);
            assert!(enc.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
            assert_eq!(enc.len(), (n as usize * 4).div_ceil(3));
            assert_eq!(b64url_decode(&enc).unwrap(), data);
        }
        assert_eq!(b64url_encode(b"hi?>"), "aGk_Pg");
        assert_eq!(b64url_decode("a+b"), None);
    }

    #[test]
    fn links_round_trip_and_compress() {
        let recipe = "lines\nmap { where contains(\"ERROR\") | fields | get(\"0\") }\nfrequencies\n".repeat(5);
        let s = Shared {
            recipe: recipe.clone(),
            per_line: true,
            vars: vec![("pat".into(), "a=b&c".into())],
            input: Some(Input::File { name: "x.bin".into(), bytes: (0..=255).collect() }),
        };
        assert_eq!(decode(&encode(&s)), Some(s));
        let text = Shared { input: Some(Input::Text("— ünïcode 🦀\n\0".into())), ..Shared::default() };
        assert_eq!(decode(&encode(&text)), Some(text));
        let plain = Shared { recipe: recipe.clone(), ..Shared::default() };
        assert_eq!(decode(&encode(&plain)), Some(plain));
        // A repetitive recipe ends up shorter than its own text.
        let z = encode(&Shared { recipe: recipe.clone(), ..Shared::default() });
        assert!(z.len() < recipe.len() / 2, "{} vs {}", z.len(), recipe.len());
    }

    #[test]
    fn bad_links_are_rejected() {
        assert_eq!(decode(""), None);
        assert_eq!(decode("not base64!"), None);
        assert_eq!(decode(&b64url_encode(b"not deflate")), None);
    }
}
