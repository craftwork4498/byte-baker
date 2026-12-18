//! Cryptography: JSON Web Tokens.

use std::collections::BTreeMap;

use data_encoding::{BASE64, BASE64URL_NOPAD, HEXLOWER_PERMISSIVE};
use hmac::{KeyInit, Mac, SimpleHmac};

use super::prelude::*;

const KEY_FORMATS: &[&str] = &["text", "hex", "base64"];

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "jwt_decode",
        category: Category::Crypto,
        description: "Split a JSON Web Token into {header, payload, signature} without checking the signature. \
                      The signature is left as base64url text.",
        args: &[],
        input: Kind::Text,
        output: Kind::Map,
        run: Runner::Sync(jwt_decode),
    },
    OpDef {
        name: "jwt_verify",
        category: Category::Crypto,
        description: "Check an HMAC-signed JSON Web Token (HS256, HS384 or HS512) and return its payload; \
                      fails if the signature doesn't match. Times (exp, nbf) are not checked. \
                      Use in a condition with `try` or `if (try { jwt_verify(...) })`.",
        args: &[
            ArgSpec::text_req("secret", "Shared secret"),
            ArgSpec::choice("secret_format", KEY_FORMATS, "text", "How the secret is written"),
        ],
        input: Kind::Text,
        output: Kind::Any,
        run: Runner::Sync(jwt_verify),
    },
    OpDef {
        name: "jwt_sign",
        category: Category::Crypto,
        description: "Make a JSON Web Token from a payload (a map, or JSON text), signed with HMAC; \
                      `none` makes an unsigned token.",
        args: &[
            ArgSpec::text("secret", "", "Shared secret"),
            ArgSpec::choice("secret_format", KEY_FORMATS, "text", "How the secret is written"),
            ArgSpec::choice("algorithm", &["HS256", "HS384", "HS512", "none"], "HS256", "Signature algorithm"),
        ],
        input: Kind::Any,
        output: Kind::Text,
        run: Runner::Sync(jwt_sign),
    },
];

/// Decode a key or IV argument written as text, hex or base64 (standard or URL-safe).
pub(crate) fn key_bytes(a: &Args, name: &str, format_arg: &str) -> Result<Vec<u8>> {
    let s = a.str(name);
    let bad = |what: &str| Error::Arg(format!("`{name}` is not valid {what}"));
    match a.str(format_arg) {
        "hex" => HEXLOWER_PERMISSIVE.decode(s.replace([' ', ':'], "").as_bytes()).map_err(|_| bad("hex")),
        "base64" => {
            let t: String = s.chars().filter(|c| !c.is_whitespace() && *c != '=').collect();
            let t = t.replace('-', "+").replace('_', "/");
            let padded = format!("{t}{}", "=".repeat((4 - t.len() % 4) % 4));
            BASE64.decode(padded.as_bytes()).map_err(|_| bad("base64"))
        }
        _ => Ok(s.as_bytes().to_vec()),
    }
}

fn b64url_decode(part: &str, what: &str) -> Result<Vec<u8>> {
    BASE64URL_NOPAD
        .decode(part.trim_end_matches('=').as_bytes())
        .map_err(|_| Error::op(format!("JWT {what} is not valid base64url")))
}

fn json_part(part: &str, what: &str) -> Result<Value> {
    let bytes = b64url_decode(part, what)?;
    serde_json::from_slice(&bytes).map(Value::from_json).map_err(|e| Error::op(format!("JWT {what} is not JSON: {e}")))
}

struct Token<'a> {
    signing_input: &'a str,
    header: Value,
    payload: Value,
    signature: &'a str,
}

fn split(token: &str) -> Result<Token<'_>> {
    let token = token.trim();
    let token = token.strip_prefix("Bearer ").unwrap_or(token).trim();
    let parts: Vec<&str> = token.split('.').collect();
    let [h, p, s] = parts[..] else {
        return Err(Error::op(format!(
            "a JWT has three parts separated by dots, this has {} (encrypted JWE tokens, with five, aren't supported)",
            parts.len()
        )));
    };
    Ok(Token {
        signing_input: &token[..h.len() + 1 + p.len()],
        header: json_part(h, "header")?,
        payload: json_part(p, "payload")?,
        signature: s,
    })
}

fn jwt_decode(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let t = split(&s)?;
    Ok(Value::Map(BTreeMap::from([
        ("header".into(), t.header),
        ("payload".into(), t.payload),
        ("signature".into(), Value::Text(t.signature.to_string())),
    ])))
}

fn hmac_sign(alg: &str, key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    macro_rules! mac {
        ($d:ty) => {{
            let mut m = <SimpleHmac<$d> as KeyInit>::new_from_slice(key).expect("HMAC takes keys of any length");
            m.update(data);
            m.finalize().into_bytes().to_vec()
        }};
    }
    Ok(match alg {
        "HS256" => mac!(sha2::Sha256),
        "HS384" => mac!(sha2::Sha384),
        "HS512" => mac!(sha2::Sha512),
        "none" => vec![],
        other => {
            return Err(Error::op(format!(
                "JWT algorithm {other:?} isn't supported for signing or checking (only HS256, HS384, HS512); jwt_decode still reads it"
            )));
        }
    })
}

/// Compare without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn jwt_verify(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let t = split(&s)?;
    let alg = match &t.header {
        Value::Map(m) => match m.get("alg") {
            Some(Value::Text(alg)) => alg.clone(),
            _ => return Err(Error::op("JWT header has no \"alg\"")),
        },
        _ => return Err(Error::op("JWT header is not a JSON object")),
    };
    if alg == "none" {
        return Err(Error::op("JWT is unsigned (alg \"none\")"));
    }
    let want = hmac_sign(&alg, &key_bytes(a, "secret", "secret_format")?, t.signing_input.as_bytes())?;
    let got = b64url_decode(t.signature, "signature")?;
    if !same(&want, &got) {
        return Err(Error::op("JWT signature doesn't match"));
    }
    Ok(t.payload)
}

fn jwt_sign(v: Value, a: &Args) -> Result<Value> {
    let payload = match v {
        Value::Map(_) => v.to_json(),
        other => {
            let s = other.into_text()?;
            serde_json::from_str(&s).map_err(|e| Error::op(format!("payload is not JSON: {e}")))?
        }
    };
    let alg = a.str("algorithm");
    let header = serde_json::json!({ "alg": alg, "typ": "JWT" });
    let enc = |j: &serde_json::Value| BASE64URL_NOPAD.encode(j.to_string().as_bytes());
    let signing_input = format!("{}.{}", enc(&header), enc(&payload));
    let sig = hmac_sign(alg, &key_bytes(a, "secret", "secret_format")?, signing_input.as_bytes())?;
    Ok(Value::Text(format!("{signing_input}.{}", BASE64URL_NOPAD.encode(&sig))))
}

#[cfg(test)]
mod tests {
    use crate::ops::test_util::{op, try_op};
    use crate::value::Value;

    // The example token from jwt.io.
    const JWT_IO: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";

    fn json(v: &Value) -> String {
        v.to_json().to_string()
    }

    #[test]
    fn decodes_tokens() {
        let v = op("jwt_decode", format!("Bearer {JWT_IO}\n"), &[]);
        assert_eq!(
            json(&v),
            r#"{"header":{"alg":"HS256","typ":"JWT"},"payload":{"iat":1516239022,"name":"John Doe","sub":"1234567890"},"signature":"SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"}"#
        );
        assert!(try_op("jwt_decode", "a.b", &[]).unwrap_err().to_string().contains("three parts"));
        assert!(try_op("jwt_decode", "e30.!!.x", &[]).unwrap_err().to_string().contains("payload"));
    }

    #[test]
    fn verifies_hmac_signatures() {
        let secret = |s: &str| ("secret", Value::from(s));
        let v = op("jwt_verify", JWT_IO, &[secret("your-256-bit-secret")]);
        assert_eq!(json(&v), r#"{"iat":1516239022,"name":"John Doe","sub":"1234567890"}"#);
        let e = try_op("jwt_verify", JWT_IO, &[secret("wrong")]).unwrap_err();
        assert!(e.to_string().contains("doesn't match"), "{e}");
        // The same secret given as hex and as base64.
        let hex = data_encoding::HEXLOWER.encode(b"your-256-bit-secret");
        op("jwt_verify", JWT_IO, &[secret(&hex), ("secret_format", "hex".into())]);
        op("jwt_verify", JWT_IO, &[secret("eW91ci0yNTYtYml0LXNlY3JldA"), ("secret_format", "base64".into())]);
        // A tampered payload fails.
        let parts: Vec<&str> = JWT_IO.split('.').collect();
        let forged = format!("{}.eyJzdWIiOiJhZG1pbiJ9.{}", parts[0], parts[2]);
        assert!(try_op("jwt_verify", forged, &[secret("your-256-bit-secret")]).is_err());
    }

    #[test]
    fn signs_and_round_trips() {
        let payload = r#"{"sub":"1234567890","name":"John Doe","iat":1516239022}"#;
        for alg in ["HS256", "HS384", "HS512"] {
            let tok = op("jwt_sign", payload, &[("secret", "k".into()), ("algorithm", alg.into())]);
            let back = op("jwt_verify", tok.clone(), &[("secret", "k".into())]);
            assert_eq!(json(&back), r#"{"iat":1516239022,"name":"John Doe","sub":"1234567890"}"#);
            assert!(try_op("jwt_verify", tok, &[("secret", "K".into())]).is_err());
        }
        let unsigned = op("jwt_sign", payload, &[("algorithm", "none".into())]).into_text().unwrap();
        assert!(unsigned.ends_with('.'));
        assert!(
            try_op("jwt_verify", unsigned, &[("secret", "k".into())]).unwrap_err().to_string().contains("unsigned")
        );
        assert!(try_op("jwt_sign", "not json", &[]).is_err());
    }
}
