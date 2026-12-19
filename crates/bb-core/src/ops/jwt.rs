//! JSON Web Tokens: decode, verify (HMAC, RSA, RSA-PSS, ECDSA) and sign (HMAC).

use std::collections::BTreeMap;

use data_encoding::BASE64URL_NOPAD;
use hmac::{KeyInit, Mac, SimpleHmac};

use super::keys::{KEY_FORMATS, PublicKey, key_bytes};
use super::prelude::*;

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
        description: "Check a JSON Web Token's signature and return its payload; fails if it doesn't match. \
                      HS256/384/512 use `secret`. RS256/384/512, PS256/384/512, ES256 and ES384 take the public key \
                      in `secret`: PEM (public key or certificate), a JWK, or a JWK set (the key is picked by the \
                      token's kid). Times (exp, nbf) are not checked. \
                      Use in a condition with `try` or `if (try { jwt_verify(...) })`.",
        args: &[
            ArgSpec::text_req("secret", "Shared secret (HS*), or public key / JWK / JWKS (RS*, PS*, ES*)"),
            ArgSpec::choice("secret_format", KEY_FORMATS, "text", "How an HS* secret is written"),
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
    let Value::Map(header) = &t.header else { return Err(Error::op("JWT header is not a JSON object")) };
    let Some(Value::Text(alg)) = header.get("alg") else { return Err(Error::op("JWT header has no \"alg\"")) };
    let sig = b64url_decode(t.signature, "signature")?;
    let msg = t.signing_input.as_bytes();
    let ok = match alg.as_str() {
        "none" => return Err(Error::op("JWT is unsigned (alg \"none\")")),
        alg if alg.starts_with("HS") => same(&hmac_sign(alg, &key_bytes(a, "secret", "secret_format")?, msg)?, &sig),
        alg => {
            let kid = match header.get("kid") {
                Some(Value::Text(k)) => Some(k.as_str()),
                _ => None,
            };
            let key = PublicKey::load(a.str("secret"), kid)?;
            key.verify(alg, msg, &sig)?
        }
    };
    if !ok {
        return Err(Error::op("JWT signature doesn't match"));
    }
    Ok(t.payload)
}

impl PublicKey {
    fn verify(&self, alg: &str, msg: &[u8], sig: &[u8]) -> Result<bool> {
        use rsa::signature::Verifier;
        let wrong = |key: &str| Error::op(format!("JWT algorithm {alg} needs a different key (this is {key})"));
        Ok(match (self, alg) {
            (PublicKey::Rsa(k), "RS256" | "RS384" | "RS512") => {
                let Ok(sig) = rsa::pkcs1v15::Signature::try_from(sig) else { return Ok(false) };
                match alg {
                    "RS256" => rsa::pkcs1v15::VerifyingKey::<sha2::Sha256>::new(k.clone()).verify(msg, &sig).is_ok(),
                    "RS384" => rsa::pkcs1v15::VerifyingKey::<sha2::Sha384>::new(k.clone()).verify(msg, &sig).is_ok(),
                    _ => rsa::pkcs1v15::VerifyingKey::<sha2::Sha512>::new(k.clone()).verify(msg, &sig).is_ok(),
                }
            }
            (PublicKey::Rsa(k), "PS256" | "PS384" | "PS512") => {
                let Ok(sig) = rsa::pss::Signature::try_from(sig) else { return Ok(false) };
                match alg {
                    "PS256" => rsa::pss::VerifyingKey::<sha2::Sha256>::new(k.clone()).verify(msg, &sig).is_ok(),
                    "PS384" => rsa::pss::VerifyingKey::<sha2::Sha384>::new(k.clone()).verify(msg, &sig).is_ok(),
                    _ => rsa::pss::VerifyingKey::<sha2::Sha512>::new(k.clone()).verify(msg, &sig).is_ok(),
                }
            }
            (PublicKey::P256(k), "ES256") => {
                p256::ecdsa::Signature::from_slice(sig).is_ok_and(|s| k.verify(msg, &s).is_ok())
            }
            (PublicKey::P384(k), "ES384") => {
                p384::ecdsa::Signature::from_slice(sig).is_ok_and(|s| k.verify(msg, &s).is_ok())
            }
            (_, "RS256" | "RS384" | "RS512" | "PS256" | "PS384" | "PS512" | "ES256" | "ES384") => {
                return Err(wrong(self.describe()));
            }
            (_, other) => {
                return Err(Error::op(format!(
                    "JWT algorithm {other:?} isn't supported (HS*, RS*, PS*, ES256 and ES384 are); jwt_decode still reads it"
                )));
            }
        })
    }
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
    fn verifies_rsa_and_ecdsa_tokens() {
        // Tokens signed with openssl, and the public keys as PEM and as a JWK set.
        let jwks = include_str!("testdata/jwt/jwks.json");
        let pem = |alg: &str| match alg {
            "ES256" => include_str!("testdata/jwt/ec256.pub.pem"),
            "ES384" => include_str!("testdata/jwt/ec384.pub.pem"),
            _ => include_str!("testdata/jwt/rsa.pub.pem"),
        };
        let mut n = 0;
        for line in include_str!("testdata/jwt/tokens.txt").lines() {
            let (alg, token) = line.split_once(' ').unwrap();
            for key in [pem(alg), jwks] {
                let v = op("jwt_verify", token, &[("secret", key.into())]);
                assert_eq!(json(&v), r#"{"admin":false,"sub":"ann"}"#, "{alg}");
            }
            // A changed payload, or the wrong key, fails.
            let parts: Vec<&str> = token.split('.').collect();
            let forged = format!("{}.eyJzdWIiOiJyb290In0.{}", parts[0], parts[2]);
            assert!(try_op("jwt_verify", forged, &[("secret", pem(alg).into())]).is_err(), "{alg}");
            let other = if alg.starts_with("ES") { pem("RS256") } else { pem("ES256") };
            assert!(try_op("jwt_verify", token, &[("secret", other.into())]).is_err(), "{alg}");
            n += 1;
        }
        assert_eq!(n, 5);
        // A JWK set without the token's kid.
        let rs = include_str!("testdata/jwt/tokens.txt").lines().next().unwrap().split_once(' ').unwrap().1;
        let e = try_op(
            "jwt_verify",
            rs,
            &[("secret", r#"{"keys":[{"kty":"RSA","kid":"x","n":"AQAB","e":"AQAB"}]}"#.into())],
        );
        assert!(e.unwrap_err().to_string().contains("no key with kid"));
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
