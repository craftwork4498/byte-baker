//! Network values as data: URLs, IP addresses, CIDR ranges, MAC addresses
//! and defanging. Nothing here touches the network (that's `net.rs`).

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::prelude::*;
use super::text::compile;

/// Most addresses `cidr_expand` will list, whatever its `limit`.
const MAX_EXPAND: i64 = 1 << 24;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "url_parse",
        category: Category::Network,
        description: "Split a URL into a map: `url` (normalised), `scheme`, `username`, `has_password`, `host`, `port` \
            (the scheme's default if not written), `path`, `query`, `params` (the decoded query parameters: a map, \
            with a list for a repeated name) and `fragment`. Parts that aren't there are null. The URL is read as a \
            browser would, so the host is in lower case and punycode, and `http://0x7f.1/` has the host \
            `127.0.0.1`. The password itself isn't shown. Makes no request. URI, query string.",
        args: &[],
        input: Kind::Text,
        output: Kind::Map,
        run: Runner::Sync(url_parse),
    },
    OpDef {
        name: "defang",
        category: Category::Network,
        description: "Make the URLs, domains, email and IP addresses in text safe to share, so they can't be clicked: \
            `http://evil.com/a.php` becomes `hxxp://evil[.]com/a.php`, `bob@evil.com` becomes `bob[@]evil[.]com`, \
            `1.2.3.4` becomes `1[.]2[.]3[.]4` and `2001:db8::1` becomes `2001[:]db8[:][:]1`. Other text is unchanged. \
            `refang` undoes it.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(defang),
    },
    OpDef {
        name: "refang",
        category: Category::Network,
        description: "Turn defanged text back into real addresses (fang): `hxxp` and `fxp`, `[.]` `(.)` `{.}` `[dot]`, \
            `[@]` `[at]`, `[:]`, `[://]` and `[/]`. Use it before `extract` on threat reports.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(refang),
    },
    OpDef {
        name: "ip_parse",
        category: Category::Network,
        description: "Describe an IP address, and convert it between formats. Returns a map: `address` (the usual \
            form; IPv6 compressed), `version` (4 or 6), `type`, `expanded` (IPv6 in full), `integer`, `hex`, `binary`, \
            `reverse` (the name for a PTR lookup) and `ipv4` (the address inside a mapped, 6to4 or NAT64 IPv6 \
            address, else null). An IPv6 `integer` is text when it's too big for a number.\n\n\
            `type` is `global`, `private`, `loopback`, `link_local`, `shared` (carrier NAT, 100.64.0.0/10), \
            `unique_local`, `multicast`, `broadcast`, `documentation`, `benchmarking`, `unspecified`, `mapped`, \
            `nat64`, `6to4`, `teredo` or `reserved`.\n\n\
            Accepts any form `ping` does, to see through obfuscated addresses: `127.1`, `0x7f000001`, `2130706433`, \
            and `0177.0.0.1` (a leading 0 means octal). Also `[::1]` and `fe80::1%eth0`.",
        args: &[],
        input: Kind::Any,
        output: Kind::Map,
        run: Runner::Sync(|v, _| Ok(ip_map(loose_ip(&v.into_text()?)?))),
    },
    OpDef {
        name: "cidr_parse",
        category: Category::Network,
        description: "Describe a CIDR range such as `192.168.1.0/24` (or `192.168.1.0/255.255.255.0`, or one address). \
            Returns a map: `cidr`, `version`, `prefix`, `network` (the first address), `last` (the last; for IPv4 the \
            broadcast address), `netmask`, `first_host`, `last_host`, `hosts` (usable addresses) and `count` (all \
            addresses). Address bits after the prefix are cleared. Counts too big for a number are text. Subnet calculator.",
        args: &[],
        input: Kind::Text,
        output: Kind::Map,
        run: Runner::Sync(|v, _| cidr_map(&v.into_text()?)),
    },
    OpDef {
        name: "cidr_expand",
        category: Category::Network,
        description: "List every address in a CIDR range (`10.0.0.0/30`) or a range written `10.0.0.1-10.0.0.9`.",
        args: &[ArgSpec::int("limit", 65536, "Fail if there are more addresses than this")],
        input: Kind::Text,
        output: Kind::List,
        run: Runner::Sync(|v, a| {
            let s = v.into_text()?;
            let r = parse_range(&s)?;
            let limit = a.int("limit").clamp(0, MAX_EXPAND);
            if r.last - r.first >= limit as u128 {
                return Err(Error::op(format!("{} has more than {limit} addresses", s.trim())));
            }
            Ok(Value::List((r.first..=r.last).map(|n| from_int(n, r.v6).to_string().into()).collect()))
        }),
    },
    OpDef {
        name: "in_cidr",
        category: Category::Network,
        description: "True if an IP address is in any of the given ranges, e.g. \
            `where (get(\"ip\") | in_cidr(\"10.0.0.0/8, 192.168.0.0/16\"))`. Ranges are CIDR, `first-last` or single \
            addresses, separated by commas or spaces. An IPv4 address written as IPv6 (`::ffff:10.0.0.1`) counts as \
            IPv4. Input that isn't an IP address is an error. IP range, subnet membership.",
        args: &[ArgSpec::text_req("ranges", "Ranges, separated by commas or spaces")],
        input: Kind::Text,
        output: Kind::Bool,
        run: Runner::Sync(|v, a| {
            let s = v.into_text()?;
            let ip = strict_ip(&s).ok_or_else(|| Error::op(format!("{:?} is not an IP address", s.trim())))?;
            let (n, v6) = to_int(ip.to_canonical());
            let mut found = false;
            // Every range is checked, so a typo is reported whatever the input.
            for r in a.str("ranges").split([',', ' ', '\n', '\t']).filter(|r| !r.is_empty()) {
                let r = parse_range(r)?;
                found |= r.v6 == v6 && (r.first..=r.last).contains(&n);
            }
            Ok(Value::Bool(found))
        }),
    },
    OpDef {
        name: "mac_format",
        category: Category::Network,
        description: "Rewrite a MAC address in one style: `colon` (`00:1a:2b:3c:4d:5e`), `hyphen` (`00-1a-…`), `dot` \
            (Cisco, `001a.2b3c.4d5e`) or `plain` (`001a2b3c4d5e`). Reads any of them.",
        args: &[
            ArgSpec::choice("format", &["colon", "hyphen", "dot", "plain"], "colon", "Style to write"),
            ArgSpec::bool("upper", false, "Upper-case hex"),
        ],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(mac_format),
    },
];

fn opt(s: Option<&str>) -> Value {
    s.map_or(Value::Null, Value::from)
}

fn map(items: Vec<(&str, Value)>) -> Value {
    Value::Map(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

// ---------- URLs ----------

fn url_parse(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let mut u = url::Url::parse(s.trim()).map_err(|e| match e {
        url::ParseError::RelativeUrlWithoutBase => {
            Error::op(format!("{:?} has no scheme (add one with prepend(\"https://\"))", s.trim()))
        }
        e => Error::op(format!("not a URL: {e}")),
    })?;
    let mut params: BTreeMap<String, Value> = BTreeMap::new();
    for (k, v) in u.query_pairs() {
        let v = Value::from(v.as_ref());
        match params.get_mut(k.as_ref()) {
            None => {
                params.insert(k.into_owned(), v);
            }
            Some(Value::List(l)) => l.push(v),
            Some(one) => *one = Value::List(vec![std::mem::replace(one, Value::Null), v]),
        }
    }
    let has_password = u.password().is_some();
    // `url` would otherwise show the password. Can't fail when there is one.
    let _ = u.set_password(None);
    Ok(map(vec![
        ("url", u.as_str().into()),
        ("scheme", u.scheme().into()),
        ("username", opt(Some(u.username()).filter(|n| !n.is_empty()))),
        ("has_password", Value::Bool(has_password)),
        ("host", opt(u.host_str().map(|h| h.trim_start_matches('[').trim_end_matches(']')))),
        ("port", u.port_or_known_default().map_or(Value::Null, |p| Value::Int(p.into()))),
        ("path", u.path().into()),
        ("query", opt(u.query())),
        ("params", Value::Map(params)),
        ("fragment", opt(u.fragment())),
    ]))
}

fn defang(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let mut spans = Vec::new();
    // Earlier types win where they overlap: a URL's host isn't also a domain.
    for (rank, what) in ["url", "email", "ip", "domain"].into_iter().enumerate() {
        spans.extend(super::extract::find(what, &s)?.into_iter().map(|r| (r, rank)));
    }
    spans.sort_by_key(|(r, rank)| (*rank, r.start));
    let mut taken: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
    for (r, rank) in spans {
        let clash = taken.range(..r.end).next_back().is_some_and(|(_, (end, _))| *end > r.start);
        if !clash {
            taken.insert(r.start, (r.end, rank));
        }
    }
    let mut out = String::with_capacity(s.len() + s.len() / 8);
    let mut at = 0;
    for (start, (end, rank)) in taken {
        out.push_str(&s[at..start]);
        let item = &s[start..end];
        match rank {
            0 => defang_url(item, &mut out),
            _ => out.push_str(&item.replace('.', "[.]").replace(':', "[:]").replace('@', "[@]")),
        }
        at = end;
    }
    out.push_str(&s[at..]);
    Ok(out.into())
}

fn defang_url(u: &str, out: &mut String) {
    let Some((scheme, rest)) = u.split_once("://") else {
        out.push_str(u);
        return;
    };
    let lower = scheme.to_ascii_lowercase();
    match lower.as_str() {
        "http" => out.push_str("hxxp://"),
        "https" => out.push_str("hxxps://"),
        "ftp" => out.push_str("fxp://"),
        "ftps" => out.push_str("fxps://"),
        // Already defanged.
        "hxxp" | "hxxps" | "fxp" | "fxps" => {
            out.push_str(u);
            return;
        }
        _ => {
            out.push_str(scheme);
            out.push_str("[://]");
        }
    }
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(host_end);
    if host.contains("[.]") {
        out.push_str(host);
    } else {
        out.push_str(&host.replace('.', "[.]").replace('@', "[@]"));
    }
    out.push_str(tail);
}

fn refang(v: Value, _: &Args) -> Result<Value> {
    let mut s = v.into_text()?;
    for (pattern, with) in [
        (r"(?i)\bh(?:xx|\*\*)p(s?)(\[?:)", "http$1$2"),
        (r"(?i)\bfxp(s?)(\[?:)", "ftp$1$2"),
        (r"\[://\]", "://"),
        (r"\[:\]", ":"),
        (r"\[/\]", "/"),
        (r"[\[({]\.[\])}]", "."),
        (r"(?i)\s*[\[({]dot[\])}]\s*", "."),
        (r"[\[({]@[\])}]", "@"),
        (r"(?i)\s*[\[({]at[\])}]\s*", "@"),
    ] {
        let re = compile(pattern)?;
        if re.is_match(&s) {
            s = re.replace_all(&s, with).into_owned();
        }
    }
    Ok(s.into())
}

// ---------- IP addresses ----------

/// An address in standard form, perhaps in brackets or with a zone.
fn strict_ip(s: &str) -> Option<IpAddr> {
    let s = s.trim();
    let s = s.strip_prefix('[').and_then(|t| t.strip_suffix(']')).unwrap_or(s);
    match s.split_once('%') {
        Some((ip, zone)) if !zone.is_empty() => ip.parse::<Ipv6Addr>().ok().map(IpAddr::V6),
        _ => s.parse().ok(),
    }
}

/// Any form C's `inet_aton` takes, or a big integer for IPv6.
fn loose_ip(s: &str) -> Result<IpAddr> {
    let bad = || Error::op(format!("{:?} is not an IP address", s.trim()));
    if let Some(ip) = strict_ip(s) {
        return Ok(ip);
    }
    let number = |p: &str| -> Option<u128> {
        let (digits, radix) = match p.strip_prefix("0x").or(p.strip_prefix("0X")) {
            Some(h) => (h, 16),
            None if p.len() > 1 && p.starts_with('0') => (&p[1..], 8),
            None => (p, 10),
        };
        if digits.is_empty() || digits.starts_with('+') { None } else { u128::from_str_radix(digits, radix).ok() }
    };
    let parts = s.trim().split('.').map(number).collect::<Option<Vec<_>>>().ok_or_else(bad)?;
    let (last, first) = parts.split_last().ok_or_else(bad)?;
    if first.is_empty() && *last > u32::MAX.into() {
        return Ok(IpAddr::V6(Ipv6Addr::from(*last)));
    }
    // The last part fills the bytes the others leave: 127.1 is 127.0.0.1.
    if first.len() > 3 || first.iter().any(|p| *p > 255) || *last >= 1 << (8 * (4 - first.len())) {
        return Err(bad());
    }
    let high = first.iter().enumerate().fold(0u128, |n, (i, p)| n | p << (24 - 8 * i));
    Ok(from_int(high | last, false))
}

fn to_int(ip: IpAddr) -> (u128, bool) {
    match ip {
        IpAddr::V4(ip) => (u32::from(ip).into(), false),
        IpAddr::V6(ip) => (ip.into(), true),
    }
}

/// `n` must fit in 32 bits for IPv4.
fn from_int(n: u128, v6: bool) -> IpAddr {
    if v6 { IpAddr::V6(n.into()) } else { IpAddr::V4(Ipv4Addr::from(n as u32)) }
}

/// A number if it fits, else decimal text.
fn big(n: u128) -> Value {
    i64::try_from(n).map_or_else(|_| n.to_string().into(), Value::Int)
}

fn ipv4_type(ip: Ipv4Addr) -> &'static str {
    match ip.octets() {
        [0, 0, 0, 0] => "unspecified",
        [255, 255, 255, 255] => "broadcast",
        _ if ip.is_loopback() => "loopback",
        _ if ip.is_private() => "private",
        _ if ip.is_link_local() => "link_local",
        _ if ip.is_multicast() => "multicast",
        _ if ip.is_documentation() => "documentation",
        [100, 64..=127, ..] => "shared",
        [198, 18 | 19, ..] => "benchmarking",
        [0 | 240..=255, ..] | [192, 0, 0, _] => "reserved",
        _ => "global",
    }
}

/// The type, and any IPv4 address inside.
fn ipv6_type(ip: Ipv6Addr) -> (&'static str, Option<Ipv4Addr>) {
    let s = ip.segments();
    let v4 = |hi: u16, lo: u16| Some(Ipv4Addr::from(u32::from(hi) << 16 | u32::from(lo)));
    match s {
        _ if ip.is_unspecified() => ("unspecified", None),
        _ if ip.is_loopback() => ("loopback", None),
        [0, 0, 0, 0, 0, 0xffff, a, b] => ("mapped", v4(a, b)),
        [0x64, 0xff9b, 0, 0, 0, 0, a, b] => ("nat64", v4(a, b)),
        [0x2002, a, b, ..] => ("6to4", v4(a, b)),
        [0x2001, 0, ..] => ("teredo", None),
        [0x2001, 0xdb8, ..] | [0x3fff, 0..=0xfff, ..] => ("documentation", None),
        [0xfc00..=0xfdff, ..] => ("unique_local", None),
        [0xfe80..=0xfebf, ..] => ("link_local", None),
        [0xff00..=0xffff, ..] => ("multicast", None),
        [0x2000..=0x3fff, ..] => ("global", None),
        _ => ("reserved", None),
    }
}

fn ip_map(ip: IpAddr) -> Value {
    let (n, v6) = to_int(ip);
    let (kind, inner) = match ip {
        IpAddr::V4(ip) => (ipv4_type(ip), None),
        IpAddr::V6(ip) => ipv6_type(ip),
    };
    let expanded = match ip {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => ip.segments().map(|s| format!("{s:04x}")).join(":"),
    };
    map(vec![
        ("address", ip.to_string().into()),
        ("version", Value::Int(if v6 { 6 } else { 4 })),
        ("type", kind.into()),
        ("expanded", expanded.into()),
        ("integer", big(n)),
        ("hex", if v6 { format!("{n:032x}") } else { format!("{n:08x}") }.into()),
        ("binary", if v6 { format!("{n:0128b}") } else { format!("{n:032b}") }.into()),
        ("reverse", ptr_name(&ip.to_string()).into()),
        ("ipv4", inner.map_or(Value::Null, |i| i.to_string().into())),
    ])
}

struct IpRange {
    first: u128,
    last: u128,
    v6: bool,
    /// Prefix length, unless written as `first-last`.
    prefix: Option<u32>,
}

/// `address/prefix`, `address/netmask`, `first-last` or one address.
fn parse_range(s: &str) -> Result<IpRange> {
    let s = s.trim();
    let bad = |why: &str| Error::Arg(format!("{s:?} is not an IP range: {why}"));
    let addr = |t: &str| strict_ip(t).map(to_int).ok_or_else(|| bad("expected an address such as 10.0.0.0/8"));
    if let Some((a, b)) = s.split_once('-') {
        let ((first, v6), (last, last_v6)) = (addr(a)?, addr(b)?);
        return match () {
            () if v6 != last_v6 => Err(bad("it mixes IPv4 and IPv6")),
            () if first > last => Err(bad("the last address is before the first")),
            () => Ok(IpRange { first, last, v6, prefix: None }),
        };
    }
    let (base, prefix) = s.split_once('/').map_or((s, None), |(a, p)| (a, Some(p)));
    let (n, v6) = addr(base)?;
    let bits: u32 = if v6 { 128 } else { 32 };
    let prefix = match prefix {
        None => bits,
        Some(p) if p.contains('.') && !v6 => {
            let mask = p.parse::<Ipv4Addr>().map(u32::from).map_err(|_| bad("bad netmask"))?;
            if mask.leading_ones() + mask.trailing_zeros() != 32 && mask != 0 {
                return Err(bad("the netmask has a gap in it"));
            }
            mask.leading_ones()
        }
        Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => {
            p.parse().ok().filter(|p| *p <= bits).ok_or_else(|| bad("the prefix is too long"))?
        }
        Some(_) => return Err(bad("bad prefix")),
    };
    // The bits after the prefix. A shift by 128 would overflow.
    let host = u128::MAX.checked_shr(128 - bits + prefix).unwrap_or(0);
    Ok(IpRange { first: n & !host, last: n | host, v6, prefix: Some(prefix) })
}

fn cidr_map(s: &str) -> Result<Value> {
    let r = parse_range(s)?;
    let prefix = r.prefix.ok_or_else(|| Error::op("cidr_parse needs a CIDR range, not first-last"))?;
    let text = |n: u128| Value::from(from_int(n, r.v6).to_string());
    let host = r.last - r.first;
    // IPv4 ranges set aside their first and last address, except /31 and /32.
    let spare = u128::from(!r.v6 && prefix < 31);
    // Only ::/0 has more addresses than fit in 128 bits.
    let count = |less: u128| match host.checked_add(1) {
        Some(n) => big(n - less),
        None => "340282366920938463463374607431768211456".into(),
    };
    let all = if r.v6 { u128::MAX } else { u32::MAX.into() };
    Ok(map(vec![
        ("cidr", format!("{}/{prefix}", from_int(r.first, r.v6)).into()),
        ("version", Value::Int(if r.v6 { 6 } else { 4 })),
        ("prefix", Value::Int(prefix.into())),
        ("network", text(r.first)),
        ("last", text(r.last)),
        ("netmask", text(all & !host)),
        ("first_host", text(r.first + spare)),
        ("last_host", text(r.last - spare)),
        ("hosts", count(2 * spare)),
        ("count", count(0)),
    ]))
}

fn mac_format(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let s = s.trim();
    let hex: String = s.chars().filter(|c| !matches!(c, ':' | '-' | '.')).collect();
    if hex.len() != 12 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::op(format!("{s:?} is not a MAC address")));
    }
    let hex = if a.bool("upper") { hex.to_uppercase() } else { hex.to_lowercase() };
    let groups = |n: usize, sep: &str| (0..12).step_by(n).map(|i| &hex[i..i + n]).collect::<Vec<_>>().join(sep);
    Ok(match a.str("format") {
        "hyphen" => groups(2, "-"),
        "dot" => groups(4, "."),
        "plain" => hex,
        _ => groups(2, ":"),
    }
    .into())
}

/// The name a reverse DNS lookup asks for; anything but an IP address as it is.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::test_util::{op, try_op};

    fn get(name: &str, input: &str, key: &str) -> Value {
        op(name, input, &[]).into_map().unwrap()[key].clone()
    }

    #[test]
    fn ptr_names() {
        assert_eq!(ptr_name("1.2.3.4"), "4.3.2.1.in-addr.arpa");
        assert!(ptr_name("::1").starts_with("1.0.0.0."));
        assert_eq!(ptr_name("example.com"), "example.com");
    }

    #[test]
    fn urls() {
        let v = op("url_parse", "HTTPS://bob:pw@Bücher.example:8443/a%20b?x=1&y=a+b&x=2#top", &[]);
        assert_eq!(
            v.render_json(false),
            r#"{"fragment":"top","has_password":true,"host":"xn--bcher-kva.example","params":{"x":["1","2"],"y":"a b"},"path":"/a%20b","port":8443,"query":"x=1&y=a+b&x=2","scheme":"https","url":"https://bob@xn--bcher-kva.example:8443/a%20b?x=1&y=a+b&x=2#top","username":"bob"}"#
        );
        assert_eq!(get("url_parse", "http://0x7f.1/", "host"), Value::from("127.0.0.1"));
        assert_eq!(get("url_parse", "http://[::1]/", "host"), Value::from("::1"));
        assert_eq!(get("url_parse", "http://a.b", "port"), Value::Int(80));
        assert_eq!(get("url_parse", "mailto:a@b.c", "host"), Value::Null);
        assert!(try_op("url_parse", "a.com/x", &[]).unwrap_err().to_string().contains("no scheme"));
    }

    #[test]
    fn defanging() {
        let text = "Go to https://evil.com/a.php?u=b.c, mail bob@evil.com from 1.2.3.4 or 2001:db8::1 (www.bad.org). v1.2 notes.txt ssh://h.io";
        let safe = "Go to hxxps://evil[.]com/a.php?u=b.c, mail bob[@]evil[.]com from 1[.]2[.]3[.]4 or 2001[:]db8[:][:]1 (www[.]bad[.]org). v1.2 notes.txt ssh[://]h[.]io";
        assert_eq!(op("defang", text, &[]), Value::from(safe));
        assert_eq!(op("refang", safe, &[]), Value::from(text));
        assert_eq!(op("defang", "hxxp://evil[.]com/x", &[]), Value::from("hxxp://evil[.]com/x"));
        assert_eq!(
            op("refang", "hXXps[:]//a(.)b{.}c [dot] com, x [at] y[.]z, h**p://q", &[]),
            Value::from("https://a.b.c.com, x@y.z, http://q")
        );
    }

    #[test]
    fn addresses() {
        for s in ["127.0.0.1", "127.1", "0x7f.1", "0177.0.0.01", "2130706433", "0x7f000001", " 127.0.1 "] {
            assert_eq!(get("ip_parse", s, "address"), Value::from("127.0.0.1"), "{s}");
        }
        assert_eq!(op("ip_parse", Value::Int(2130706433), &[]).into_map().unwrap()["type"], Value::from("loopback"));
        for s in ["", "1.2.3.4.5", "256.1.1.1", "1.2.3.256", "08.1.1.1", "x", "0x", "+1", "1..2", "1.2.65536", "-1"] {
            assert!(try_op("ip_parse", s, &[]).is_err(), "{s}");
        }
        let v = op("ip_parse", "[2001:db8::ff]", &[]);
        assert_eq!(
            v.into_map()
                .unwrap()
                .into_iter()
                .filter(|(k, _)| k != "binary")
                .map(|(k, v)| format!("{k}={}", v.into_text().unwrap()))
                .collect::<Vec<_>>()
                .join(" "),
            "address=2001:db8::ff expanded=2001:0db8:0000:0000:0000:0000:0000:00ff hex=20010db80000000000000000000000ff \
             integer=42540766411282592856903984951653826815 ipv4=null \
             reverse=f.f.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.8.b.d.0.1.0.0.2.ip6.arpa type=documentation version=6"
        );
        assert_eq!(get("ip_parse", "42540766411282592856903984951653826815", "address"), Value::from("2001:db8::ff"));
        for (s, kind, inner) in [
            ("::ffff:1.2.3.4", "mapped", "1.2.3.4"),
            ("2002:102:304::", "6to4", "1.2.3.4"),
            ("64:ff9b::1.2.3.4", "nat64", "1.2.3.4"),
        ] {
            assert_eq!((get("ip_parse", s, "type"), get("ip_parse", s, "ipv4")), (kind.into(), inner.into()), "{s}");
        }
        for (s, kind) in [
            ("8.8.8.8", "global"),
            ("10.1.2.3", "private"),
            ("172.32.0.1", "global"),
            ("100.64.0.1", "shared"),
            ("169.254.1.1", "link_local"),
            ("224.0.0.1", "multicast"),
            ("240.0.0.1", "reserved"),
            ("fe80::1%eth0", "link_local"),
            ("fd00::1", "unique_local"),
            ("2606:4700::1", "global"),
        ] {
            assert_eq!(get("ip_parse", s, "type"), Value::from(kind), "{s}");
        }
    }

    #[test]
    fn cidrs() {
        assert_eq!(
            op("cidr_parse", "192.168.1.77/24", &[]).render_json(false),
            r#"{"cidr":"192.168.1.0/24","count":256,"first_host":"192.168.1.1","hosts":254,"last":"192.168.1.255","last_host":"192.168.1.254","netmask":"255.255.255.0","network":"192.168.1.0","prefix":24,"version":4}"#
        );
        assert_eq!(get("cidr_parse", "10.0.0.0/255.240.0.0", "cidr"), Value::from("10.0.0.0/12"));
        assert_eq!(get("cidr_parse", "10.0.0.0/31", "hosts"), Value::Int(2));
        assert_eq!(get("cidr_parse", "0.0.0.0/0", "count"), Value::Int(1 << 32));
        assert_eq!(get("cidr_parse", "1.2.3.4/0.0.0.0", "cidr"), Value::from("0.0.0.0/0"));
        assert_eq!(get("cidr_parse", "::/0", "count"), Value::from("340282366920938463463374607431768211456"));
        assert_eq!(get("cidr_parse", "2001:db8::/126", "last_host"), Value::from("2001:db8::3"));
        assert_eq!(get("cidr_parse", "::1", "count"), Value::Int(1));
        for s in ["10.0.0.0/33", "10.0.0.0/255.0.255.0", "10/8", "x/8", "10.0.0.0/", "10.0.0.0/-1", "1.1.1.1-1.1.1.2"] {
            assert!(try_op("cidr_parse", s, &[]).is_err(), "{s}");
        }
        assert_eq!(
            op("cidr_expand", "10.0.0.0/30", &[]).render_json(false),
            r#"["10.0.0.0","10.0.0.1","10.0.0.2","10.0.0.3"]"#
        );
        assert_eq!(op("cidr_expand", "::fffe - ::1:0", &[]).render_json(false), r#"["::fffe","::ffff","::1:0"]"#);
        assert!(try_op("cidr_expand", "10.0.0.0/8", &[]).is_err());
        assert!(try_op("cidr_expand", "::/0", &[("limit", i64::MAX.into())]).is_err());
        assert_eq!(op("cidr_expand", "255.255.255.255", &[]).render_json(false), r#"["255.255.255.255"]"#);

        let within = |ip: &str, r: &str| op("in_cidr", ip, &[("ranges", r.into())]);
        assert_eq!(within("10.9.8.7", "192.168.0.0/16, 10.0.0.0/8"), Value::Bool(true));
        assert_eq!(within("::ffff:10.9.8.7", "10.0.0.0/8"), Value::Bool(true));
        assert_eq!(within("11.0.0.1", "10.0.0.0/8 ::/0 12.0.0.1-12.0.0.9"), Value::Bool(false));
        assert!(try_op("in_cidr", "x", &[("ranges", "10.0.0.0/8".into())]).is_err());
        assert!(try_op("in_cidr", "10.0.0.1", &[("ranges", "10.0.0.0/8,oops".into())]).is_err());
    }

    #[test]
    fn macs() {
        let f = |s: &str, f: &str, up: bool| op("mac_format", s, &[("format", f.into()), ("upper", up.into())]);
        assert_eq!(f("001A.2b3c.4d5e", "colon", false), Value::from("00:1a:2b:3c:4d:5e"));
        assert_eq!(f("00:1a:2b:3c:4d:5e", "hyphen", true), Value::from("00-1A-2B-3C-4D-5E"));
        assert_eq!(f("00-1a-2b-3c-4d-5e", "dot", false), Value::from("001a.2b3c.4d5e"));
        assert_eq!(f("001a2b3c4d5e", "plain", true), Value::from("001A2B3C4D5E"));
        assert!(try_op("mac_format", "00:11", &[]).is_err());
    }
}
