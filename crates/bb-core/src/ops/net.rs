use std::collections::BTreeMap;

use futures::future::LocalBoxFuture;

use super::prelude::*;
use crate::exec::Ctx;

const RECORD_TYPES: &[&str] = &["A", "AAAA", "CNAME", "MX", "NS", "TXT", "SOA", "PTR", "SRV", "CAA", "HTTPS"];

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "dns_lookup",
        category: Category::Network,
        description: "Resolve a domain name. Uses DNS-over-HTTPS by default (works in the browser); \
                      `system` uses the OS resolver (CLI only, A/AAAA only). PTR accepts an IP address.",
        args: &[
            ArgSpec::choice("type", RECORD_TYPES, "A", "Record type"),
            ArgSpec::choice("resolver", &["doh", "system"], "doh", "Resolver"),
            ArgSpec::choice("output", &["data", "records"], "data", "List of record data, or full records (maps)"),
        ],
        input: Kind::Text,
        output: Kind::List,
        run: Runner::Async(dns_lookup),
    },
    OpDef {
        name: "http_request",
        category: Category::Network,
        description: "Make an HTTP request. Returns a map {status, headers, body}. `{}` in the URL is replaced by \
                      the input (an empty URL uses the input as the URL). In the browser, requests are subject to CORS.",
        args: &[
            ArgSpec::choice("method", &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"], "GET", "Method"),
            ArgSpec::text("url", "", "URL template"),
            ArgSpec::text("headers", "", "One `Name: value` per line"),
            ArgSpec::choice("body", &["none", "input", "text"], "none", "Request body source"),
            ArgSpec::text("body_text", "", "Body when body=text ({} is replaced by the input)"),
        ],
        input: Kind::Any,
        output: Kind::Map,
        run: Runner::Async(http_request),
    },
    OpDef {
        name: "http_get",
        category: Category::Network,
        description: "Fetch a URL and return the response body. `{}` in the URL is replaced by the input \
                      (an empty URL uses the input as the URL). Fails on non-2xx status.",
        args: &[ArgSpec::text("url", "", "URL template")],
        input: Kind::Any,
        output: Kind::Bytes,
        run: Runner::Async(http_get),
    },
];

fn check_net(ctx: &Ctx) -> Result<()> {
    if ctx.allow_net() { Ok(()) } else { Err(Error::NetDisabled) }
}

fn build_url(tpl: &str, input: &Value, env: &crate::exec::Env) -> Result<String> {
    if tpl.is_empty() {
        input.clone().into_text().map(|s| s.trim().to_string())
    } else {
        super::text::template(tpl, input, env)
    }
}

fn net_err(e: reqwest::Error) -> Error {
    let mut msg = e.to_string();
    if cfg!(target_arch = "wasm32") && e.is_request() {
        msg.push_str(" (in the browser this is often a CORS restriction; try the CLI)");
    }
    Error::Net(msg)
}

pub(super) fn ptr_name(input: &str) -> String {
    match input.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => {
            let o = ip.octets();
            format!("{}.{}.{}.{}.in-addr.arpa", o[3], o[2], o[1], o[0])
        }
        Ok(std::net::IpAddr::V6(ip)) => {
            let hex = data_encoding::HEXLOWER.encode(&ip.octets());
            let mut parts: Vec<String> = hex.chars().rev().map(String::from).collect();
            parts.push("ip6.arpa".into());
            parts.join(".")
        }
        Err(_) => input.to_string(),
    }
}

fn dns_lookup(v: Value, a: Args, ctx: Ctx) -> LocalBoxFuture<'static, Result<Value>> {
    Box::pin(async move {
        check_net(&ctx)?;
        let name = v.into_text()?.trim().trim_end_matches('.').to_string();
        if name.is_empty() {
            return Err(Error::op("empty domain name"));
        }
        let rtype = a.str("type").to_string();
        let name = if rtype == "PTR" { ptr_name(&name) } else { name };
        let full = a.str("output") == "records";

        if a.str("resolver") == "system" {
            return system_lookup(&name, &rtype, full).await;
        }

        let resp = ctx
            .http()
            .get(format!(
                "{}?name={}&type={}",
                ctx.doh_url(),
                percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC),
                rtype
            ))
            .header("accept", "application/dns-json")
            .send()
            .await
            .map_err(net_err)?;
        if !resp.status().is_success() {
            return Err(Error::Net(format!("DoH server returned HTTP {}", resp.status())));
        }
        let body = resp.text().await.map_err(net_err)?;
        let j: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| Error::Net(format!("bad DoH response: {e}")))?;
        let status = j["Status"].as_i64().unwrap_or(-1);
        match status {
            0 | 3 => {} // NOERROR, NXDOMAIN (empty answer)
            2 => return Err(Error::Net("SERVFAIL".into())),
            5 => return Err(Error::Net("REFUSED".into())),
            s => return Err(Error::Net(format!("DNS error status {s}"))),
        }
        let want = rtype_code(&rtype);
        let answers = j["Answer"].as_array().cloned().unwrap_or_default();
        let out = answers
            .into_iter()
            .filter(|ans| want.is_none() || ans["type"].as_i64() == want)
            .map(|ans| {
                let data = ans["data"].as_str().unwrap_or_default();
                // TXT data comes back quoted.
                let data = if rtype == "TXT" { data.trim_matches('"').replace("\" \"", "") } else { data.to_string() };
                if full {
                    let mut m = BTreeMap::new();
                    m.insert(
                        "name".into(),
                        Value::from(ans["name"].as_str().unwrap_or_default().trim_end_matches('.')),
                    );
                    m.insert("type".into(), Value::from(rtype.as_str()));
                    m.insert("ttl".into(), Value::Int(ans["TTL"].as_i64().unwrap_or(0)));
                    m.insert("data".into(), Value::Text(data));
                    Value::Map(m)
                } else {
                    Value::Text(data)
                }
            })
            .collect();
        Ok(Value::List(out))
    })
}

fn rtype_code(t: &str) -> Option<i64> {
    Some(match t {
        "A" => 1,
        "NS" => 2,
        "CNAME" => 5,
        "SOA" => 6,
        "PTR" => 12,
        "MX" => 15,
        "TXT" => 16,
        "AAAA" => 28,
        "SRV" => 33,
        "HTTPS" => 65,
        "CAA" => 257,
        _ => return None,
    })
}

#[cfg(not(target_arch = "wasm32"))]
async fn system_lookup(name: &str, rtype: &str, full: bool) -> Result<Value> {
    let want_v4 = match rtype {
        "A" => true,
        "AAAA" => false,
        other => return Err(Error::Arg(format!("system resolver supports only A/AAAA, not {other}"))),
    };
    let addrs = tokio::net::lookup_host((name, 0)).await.map_err(|e| Error::Net(e.to_string()))?;
    let mut out: Vec<Value> = Vec::new();
    for addr in addrs {
        if addr.is_ipv4() == want_v4 {
            let ip = Value::Text(addr.ip().to_string());
            let v = if full {
                Value::Map(BTreeMap::from([
                    ("name".into(), Value::from(name)),
                    ("type".into(), Value::from(rtype)),
                    ("data".into(), ip),
                ]))
            } else {
                ip
            };
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    Ok(Value::List(out))
}

#[cfg(target_arch = "wasm32")]
async fn system_lookup(_: &str, _: &str, _: bool) -> Result<Value> {
    Err(Error::Arg("the system resolver is not available in the browser; use resolver=\"doh\"".into()))
}

fn parse_headers(s: &str) -> Result<Vec<(String, String)>> {
    s.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .ok_or_else(|| Error::Arg(format!("bad header line {l:?} (expected `Name: value`)")))
        })
        .collect()
}

async fn send(v: Value, a: &Args, ctx: &Ctx) -> Result<reqwest::Response> {
    check_net(ctx)?;
    let url = build_url(a.str("url"), &v, a.env())?;
    let method = reqwest::Method::from_bytes(a.opt_str("method").unwrap_or("GET").as_bytes())
        .map_err(|e| Error::Arg(e.to_string()))?;
    let mut req = ctx.http().request(method, &url);
    for (k, val) in parse_headers(a.str("headers"))? {
        req = req.header(k, val);
    }
    match a.str("body") {
        "input" => req = req.body(v.into_bytes()),
        "text" => req = req.body(super::text::template(a.str("body_text"), &v, a.env())?),
        _ => {}
    }
    req.send().await.map_err(net_err)
}

fn http_request(v: Value, a: Args, ctx: Ctx) -> LocalBoxFuture<'static, Result<Value>> {
    Box::pin(async move {
        let resp = send(v, &a, &ctx).await?;
        let status = resp.status().as_u16();
        let mut headers = BTreeMap::new();
        for (k, val) in resp.headers() {
            headers.insert(k.as_str().to_string(), Value::Text(String::from_utf8_lossy(val.as_bytes()).into_owned()));
        }
        let body = resp.bytes().await.map_err(net_err)?.to_vec();
        Ok(Value::Map(BTreeMap::from([
            ("status".into(), Value::Int(status as i64)),
            ("headers".into(), Value::Map(headers)),
            ("body".into(), Value::Bytes(body)),
        ])))
    })
}

fn http_get(v: Value, a: Args, ctx: Ctx) -> LocalBoxFuture<'static, Result<Value>> {
    Box::pin(async move {
        let resp = send(v, &a, &ctx).await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(Error::Net(format!("HTTP {status}")));
        }
        Ok(Value::Bytes(resp.bytes().await.map_err(net_err)?.to_vec()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Node, Recipe, run};

    #[test]
    fn ptr_names() {
        assert_eq!(ptr_name("1.2.3.4"), "4.3.2.1.in-addr.arpa");
        assert!(ptr_name("::1").starts_with("1.0.0.0."));
        assert_eq!(ptr_name("example.com"), "example.com");
    }

    #[test]
    fn net_disabled() {
        let r = Recipe { steps: vec![Node::op("dns_lookup")] };
        let e = futures::executor::block_on(run(&r, "example.com".into(), &Ctx::new(false))).unwrap_err();
        assert_eq!(e.error, Error::NetDisabled);
    }

    #[tokio::test]
    #[ignore = "network"]
    async fn doh_lookup() {
        let r = Recipe { steps: vec![Node::op_with("dns_lookup", [("type", "A".into())])] };
        let v = run(&r, "one.one.one.one".into(), &Ctx::default()).await.unwrap();
        assert!(v.unwrap().into_list().unwrap().contains(&Value::from("1.1.1.1")));
    }
}
