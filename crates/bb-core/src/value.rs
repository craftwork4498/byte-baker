//! The concrete data types that flow between operations.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// A value flowing through a recipe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "lowercase")]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
}

/// Coarse type classification used for operation signatures and coercion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Any,
    Null,
    Bool,
    Number,
    Text,
    Bytes,
    List,
    Map,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Kind::Any => "any",
            Kind::Null => "null",
            Kind::Bool => "bool",
            Kind::Number => "number",
            Kind::Text => "text",
            Kind::Bytes => "bytes",
            Kind::List => "list",
            Kind::Map => "map",
        };
        f.write_str(s)
    }
}

impl Value {
    pub fn kind(&self) -> Kind {
        match self {
            Value::Null => Kind::Null,
            Value::Bool(_) => Kind::Bool,
            Value::Int(_) | Value::Float(_) => Kind::Number,
            Value::Text(_) => Kind::Text,
            Value::Bytes(_) => Kind::Bytes,
            Value::List(_) => Kind::List,
            Value::Map(_) => Kind::Map,
        }
    }

    /// Short type name including size, for display ("bytes[12]", "list[3]").
    pub fn type_label(&self) -> String {
        match self {
            Value::Text(s) => format!("text[{}]", s.chars().count()),
            Value::Bytes(b) => format!("bytes[{}]", b.len()),
            Value::List(l) => format!("list[{}]", l.len()),
            Value::Map(m) => format!("map[{}]", m.len()),
            Value::Int(_) => "int".into(),
            Value::Float(_) => "float".into(),
            other => other.kind().to_string(),
        }
    }

    pub fn truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0 && !f.is_nan(),
            Value::Text(s) => !s.is_empty(),
            Value::Bytes(b) => !b.is_empty(),
            Value::List(l) => !l.is_empty(),
            Value::Map(m) => !m.is_empty(),
        }
    }

    // ---------- coercions ----------

    /// Coerce to bytes. Text → UTF-8, scalars → decimal text, containers → JSON.
    pub fn into_bytes(self) -> Vec<u8> {
        match self {
            Value::Bytes(b) => b,
            other => other.into_text_lossless().into_bytes(),
        }
    }

    /// Coerce to text. Bytes must be valid UTF-8.
    pub fn into_text(self) -> Result<String> {
        match self {
            Value::Bytes(b) => String::from_utf8(b).map_err(|e| {
                Error::Type(format!(
                    "bytes are not valid UTF-8 (at offset {}); use decode_text(lossy=true) or an encoding op",
                    e.utf8_error().valid_up_to()
                ))
            }),
            other => Ok(other.into_text_lossless()),
        }
    }

    /// Text conversion for every non-bytes variant (cannot fail).
    fn into_text_lossless(self) -> String {
        match self {
            Value::Text(s) => s,
            Value::Null => "null".into(),
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => format_float(f),
            Value::Bytes(b) => String::from_utf8_lossy(&b).into_owned(),
            v @ (Value::List(_) | Value::Map(_)) => v.to_json().to_string(),
        }
    }

    pub fn as_f64(&self) -> Result<f64> {
        match self {
            Value::Int(i) => Ok(*i as f64),
            Value::Float(f) => Ok(*f),
            Value::Bool(b) => Ok(*b as i64 as f64),
            Value::Text(s) => s.trim().parse().map_err(|_| Error::Type(format!("cannot parse {s:?} as a number"))),
            Value::Bytes(b) => Value::Text(String::from_utf8_lossy(b).into_owned()).as_f64(),
            other => Err(Error::Type(format!("expected number, got {}", other.kind()))),
        }
    }

    pub fn as_i64(&self) -> Result<i64> {
        match self {
            Value::Int(i) => Ok(*i),
            Value::Text(s) if s.trim().parse::<i64>().is_ok() => Ok(s.trim().parse().unwrap()),
            other => {
                let f = other.as_f64()?;
                if f.fract() == 0.0 && f.abs() < 9.0e15 {
                    Ok(f as i64)
                } else {
                    Err(Error::Type(format!("expected integer, got {f}")))
                }
            }
        }
    }

    /// Coerce into a list. Lists pass through; anything else is an error
    /// (use `split`/`lines` to make lists from text).
    pub fn into_list(self) -> Result<Vec<Value>> {
        match self {
            Value::List(l) => Ok(l),
            other => Err(Error::Type(format!("expected list, got {} (hint: use split or lines first)", other.kind()))),
        }
    }

    pub fn into_map(self) -> Result<BTreeMap<String, Value>> {
        match self {
            Value::Map(m) => Ok(m),
            other => Err(Error::Type(format!("expected map, got {}", other.kind()))),
        }
    }

    /// Coerce this value to satisfy an operation's declared input kind.
    #[inline]
    pub fn coerce(self, kind: Kind) -> Result<Value> {
        // Most values already have the kind: hand them back without the
        // conversions (this runs before every op, for every record).
        let fits = matches!(
            (kind, &self),
            (Kind::Any, _)
                | (Kind::Text, Value::Text(_))
                | (Kind::Bytes, Value::Bytes(_))
                | (Kind::Number, Value::Int(_) | Value::Float(_))
                | (Kind::Bool, Value::Bool(_))
                | (Kind::List, Value::List(_))
                | (Kind::Map, Value::Map(_))
                | (Kind::Null, Value::Null)
        );
        if fits {
            return Ok(self);
        }
        self.coerce_slow(kind)
    }

    fn coerce_slow(self, kind: Kind) -> Result<Value> {
        Ok(match kind {
            Kind::Any => self,
            Kind::Bytes => Value::Bytes(self.into_bytes()),
            Kind::Text => Value::Text(self.into_text()?),
            Kind::Number => match self {
                v @ (Value::Int(_) | Value::Float(_)) => v,
                other => {
                    let f = other.as_f64()?;
                    if f.fract() == 0.0 && f.abs() < 9.0e15 { Value::Int(f as i64) } else { Value::Float(f) }
                }
            },
            Kind::Bool => Value::Bool(self.truthy()),
            Kind::List => Value::List(self.into_list()?),
            Kind::Map => Value::Map(self.into_map()?),
            Kind::Null => Value::Null,
        })
    }

    // ---------- JSON bridging ----------

    /// Convert to JSON. Bytes that are valid UTF-8 become a string; other
    /// bytes become `{"bytes": "<base64>"}`, so they can't be mistaken for
    /// text (bytes `ff` and the text `"ff"` used to look the same).
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value as J;
        match self {
            Value::Null => J::Null,
            Value::Bool(b) => J::Bool(*b),
            Value::Int(i) => J::from(*i),
            Value::Float(f) => serde_json::Number::from_f64(*f).map(J::Number).unwrap_or(J::Null),
            Value::Text(s) => J::String(s.clone()),
            Value::Bytes(b) => match std::str::from_utf8(b) {
                Ok(s) => J::String(s.to_owned()),
                Err(_) => serde_json::json!({ "bytes": data_encoding::BASE64.encode(b) }),
            },
            Value::List(l) => J::Array(l.iter().map(Value::to_json).collect()),
            Value::Map(m) => J::Object(m.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
        }
    }

    /// Parse JSON text straight into a `Value`, without building a
    /// `serde_json::Value` first. Same result as `from_json(from_str(s))`.
    pub fn parse_json(s: &str) -> std::result::Result<Value, serde_json::Error> {
        serde_json::from_str::<JsonValue>(s).map(|j| j.0)
    }

    pub fn from_json(j: serde_json::Value) -> Value {
        use serde_json::Value as J;
        match j {
            J::Null => Value::Null,
            J::Bool(b) => Value::Bool(b),
            J::Number(n) => n.as_i64().map(Value::Int).unwrap_or_else(|| Value::Float(n.as_f64().unwrap_or(f64::NAN))),
            J::String(s) => Value::Text(s),
            J::Array(a) => Value::List(a.into_iter().map(Value::from_json).collect()),
            J::Object(o) => Value::Map(o.into_iter().map(|(k, v)| (k, Value::from_json(v))).collect()),
        }
    }

    // ---------- rendering ----------

    /// Render as raw output bytes: bytes raw, text as UTF-8, everything else JSON.
    pub fn render_bytes(&self, pretty: bool) -> Vec<u8> {
        match self {
            Value::Bytes(b) => b.clone(),
            Value::Text(s) => s.as_bytes().to_vec(),
            other => other.render_json(pretty).into_bytes(),
        }
    }

    /// Render for line-oriented output (what `bytebaker run` prints): a list prints one
    /// item per `sep`; text and bytes are raw; anything else is compact JSON.
    pub fn render_record(&self, sep: &[u8]) -> Vec<u8> {
        match self {
            Value::List(items) => {
                let mut out = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.extend_from_slice(sep);
                    }
                    out.extend(item.render_bytes(false));
                }
                out
            }
            other => other.render_bytes(false),
        }
    }

    pub fn render_json(&self, pretty: bool) -> String {
        let j = self.to_json();
        if pretty { serde_json::to_string_pretty(&j).unwrap_or_default() } else { j.to_string() }
    }
}

pub(crate) fn format_float(f: f64) -> String {
    if f.fract() == 0.0 && f.is_finite() && f.abs() < 1e16 { format!("{f:.1}") } else { f.to_string() }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Text(s.to_owned())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Text(s)
    }
}
impl From<Vec<u8>> for Value {
    fn from(b: Vec<u8>) -> Self {
        Value::Bytes(b)
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}
impl From<i64> for Value {
    fn from(i: i64) -> Self {
        Value::Int(i)
    }
}
impl From<usize> for Value {
    fn from(i: usize) -> Self {
        Value::Int(i as i64)
    }
}
impl From<f64> for Value {
    fn from(f: f64) -> Self {
        Value::Float(f)
    }
}

/// Deserializes JSON into a [`Value`] directly (see [`Value::parse_json`]).
struct JsonValue(Value);

impl<'de> Deserialize<'de> for JsonValue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(JsonVisitor).map(JsonValue)
    }
}

struct JsonVisitor;

impl<'de> serde::de::Visitor<'de> for JsonVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_unit<E>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, b: bool) -> std::result::Result<Value, E> {
        Ok(Value::Bool(b))
    }

    fn visit_i64<E>(self, i: i64) -> std::result::Result<Value, E> {
        Ok(Value::Int(i))
    }

    /// Integers beyond `i64` become floats, as [`Value::from_json`] does.
    fn visit_u64<E>(self, u: u64) -> std::result::Result<Value, E> {
        Ok(i64::try_from(u).map_or(Value::Float(u as f64), Value::Int))
    }

    fn visit_f64<E>(self, f: f64) -> std::result::Result<Value, E> {
        Ok(Value::Float(f))
    }

    fn visit_str<E>(self, s: &str) -> std::result::Result<Value, E> {
        Ok(Value::Text(s.to_owned()))
    }

    fn visit_string<E>(self, s: String) -> std::result::Result<Value, E> {
        Ok(Value::Text(s))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
        while let Some(JsonValue(v)) = seq.next_element()? {
            items.push(v);
        }
        Ok(Value::List(items))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let mut m = BTreeMap::new();
        while let Some((k, JsonValue(v))) = map.next_entry::<String, JsonValue>()? {
            m.insert(k, v);
        }
        Ok(Value::Map(m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coercions() {
        assert_eq!(Value::from("hi").coerce(Kind::Bytes).unwrap(), Value::Bytes(b"hi".to_vec()));
        assert!(Value::Bytes(vec![0xff]).coerce(Kind::Text).is_err());
        assert_eq!(Value::from("42").coerce(Kind::Number).unwrap(), Value::Int(42));
        assert_eq!(Value::Int(5).coerce(Kind::Text).unwrap(), Value::from("5"));
        let l = Value::List(vec![Value::Int(1), Value::from("a")]);
        assert_eq!(l.coerce(Kind::Text).unwrap(), Value::from(r#"[1,"a"]"#));
    }

    #[test]
    fn truthiness() {
        assert!(!Value::from("").truthy());
        assert!(Value::from("x").truthy());
        assert!(!Value::Int(0).truthy());
        assert!(!Value::List(vec![]).truthy());
    }

    #[test]
    fn parse_json_matches_from_json() {
        for src in [
            r#"{"b":[1,-2,3.5,1e3,18446744073709551615,-9223372036854775808],"a":{"x":null,"y":true},"a":"dup"}"#,
            r#""esc\u00e9\n\"q\"""#,
            "[]",
            "{}",
            "0",
            "-0.0",
            "  [1, [2, [3]]]  ",
        ] {
            let expected = Value::from_json(serde_json::from_str(src).unwrap());
            assert_eq!(Value::parse_json(src).unwrap(), expected, "{src}");
        }
        assert!(Value::parse_json("{").is_err());
        assert!(Value::parse_json("[1,]").is_err());
    }
}
