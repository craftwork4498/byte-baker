//! Finding things in text: IP addresses, URLs, hashes, dates… and the
//! printable strings in binary data. A regex finds candidates and code
//! checks them (boundaries, ranges, known top-level domains).

use std::collections::{BTreeMap, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ops::Range;
use std::sync::OnceLock;

use super::prelude::*;
use super::text::compile;
use crate::registry::ArgKind;

const TYPES: &[&str] =
    &["ip", "ipv4", "ipv6", "email", "url", "domain", "mac", "hash", "md5", "sha1", "sha256", "path", "date"];

/// The types `extract_all` reports.
const ALL_TYPES: &[&str] = &["ipv4", "ipv6", "email", "url", "domain", "mac", "hash", "path", "date"];

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "extract",
        category: Category::Text,
        description: "Find every item of one type in text and return them as a list, in order. Types:\n\n\
            `ip` (v4 and v6), `ipv4`, `ipv6`, `email`, `url` (any `scheme://`; punctuation after it is left out), \
            `domain` (host names ending in a real top-level domain, including those in URLs and email addresses, or in a private or reserved one: `.local`, `.internal`, `.lan`, `.corp`, `.intranet`, `.localdomain`, `.localhost`, `.onion`, `.test`, `.example`, `.invalid`), \
            `mac` (`00:11:22:33:44:55`, `-` or Cisco `0011.2233.4455`), `hash` (32, 40, 56, 64, 96 or 128 hex digits), \
            `md5`, `sha1`, `sha256` (hex of that length), `path` (Windows, UNC and Unix file paths without spaces) \
            and `date` (dates and times that `date_parse` reads without a format).\n\n\
            Items are returned as written. Candidates are checked, so `999.1.1.1`, `1.2.3.4.5` and `notes.txt` \
            aren't found, but some file names do end in a top-level domain (`run.sh`, `main.py`). For defanged text \
            (`hxxp://evil[.]com`) use `refang` first; for binary data, `strings`. For anything else use \
            `regex_extract`. Indicators, IOCs.",
        args: &[
            ArgSpec { name: "type", kind: ArgKind::Choice(TYPES), default: Dflt::Required, help: "What to find" },
            ArgSpec::bool("unique", false, "Return each item once"),
        ],
        input: Kind::Text,
        output: Kind::List,
        run: Runner::Sync(|v, a| {
            let s = v.into_text()?;
            Ok(texts(&s, find(a.str("type"), &s)?, a.bool("unique")))
        }),
    },
    OpDef {
        name: "extract_all",
        category: Category::Text,
        description: "Find indicators of every type in text (IOC extraction). Returns a map from type (`ipv4`, `ipv6`, \
            `email`, `url`, `domain`, `mac`, `hash`, `path`, `date`) to a list of the different items found, in \
            order; types with none are left out. See `extract` for what each type finds.",
        args: &[],
        input: Kind::Text,
        output: Kind::Map,
        run: Runner::Sync(|v, _| {
            let s = v.into_text()?;
            let mut m = BTreeMap::new();
            for t in ALL_TYPES {
                let spans = find(t, &s)?;
                if !spans.is_empty() {
                    m.insert(t.to_string(), texts(&s, spans, true));
                }
            }
            Ok(Value::Map(m))
        }),
    },
    OpDef {
        name: "strings",
        category: Category::Text,
        description: "Find runs of printable text in binary data, like the `strings` command. Returns a list of text, \
            or with `offsets=true` a list of maps `{offset, text}`. Printable means ASCII space to `~`, and tab. \
            `utf16le` finds the two-byte text common in Windows programs.",
        args: &[
            ArgSpec::int("min", 4, "Shortest run to report, in characters"),
            ArgSpec::choice("encoding", &["ascii", "utf16le", "utf16be"], "ascii", "Character encoding to look for"),
            ArgSpec::bool("offsets", false, "Return {offset, text} maps with the byte offset of each run"),
        ],
        input: Kind::Bytes,
        output: Kind::List,
        run: Runner::Sync(strings),
    },
];

fn texts(s: &str, spans: Vec<Range<usize>>, unique: bool) -> Value {
    let mut seen = HashSet::new();
    Value::List(spans.into_iter().map(|r| &s[r]).filter(|t| !unique || seen.insert(*t)).map(Value::from).collect())
}

fn before(s: &str, at: usize) -> Option<char> {
    s[..at].chars().next_back()
}

fn after(s: &str, at: usize) -> Option<char> {
    s[at..].chars().next()
}

fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// Where the items of a type are in `s`, in order.
pub(super) fn find(what: &str, s: &str) -> Result<Vec<Range<usize>>> {
    Ok(match what {
        "ipv4" => ipv4(s)?,
        "ipv6" => ipv6(s)?,
        "ip" => {
            // An IPv4 address at the end of an IPv6 one isn't a separate item.
            let v6 = ipv6(s)?;
            let v4 = ipv4(s)?.into_iter().filter(|r| !v6.iter().any(|o| o.start <= r.start && r.end <= o.end));
            let mut all: Vec<_> = v4.collect();
            all.extend(v6.iter().cloned());
            all.sort_by_key(|r| r.start);
            all
        }
        "email" => email(s)?,
        "url" => url(s)?,
        "domain" => domain(s)?,
        "mac" => mac(s)?,
        "hash" => hex_runs(s, &[32, 40, 56, 64, 96, 128])?,
        "md5" => hex_runs(s, &[32])?,
        "sha1" => hex_runs(s, &[40])?,
        "sha256" => hex_runs(s, &[64])?,
        "path" => path(s)?,
        "date" => date(s)?,
        other => return Err(Error::Arg(format!("unknown type {other:?}"))),
    })
}

fn ipv4(s: &str) -> Result<Vec<Range<usize>>> {
    let ok = |r: &Range<usize>| {
        let prev = before(s, r.start);
        let mut next = s[r.end..].chars();
        let next = (next.next(), next.next());
        !is_word(prev)
            && prev != Some('.')
            && !is_word(next.0)
            && !(next.0 == Some('.') && next.1.is_some_and(|c| c.is_ascii_digit()))
            && s[r.clone()].parse::<Ipv4Addr>().is_ok()
    };
    Ok(compile(r"[0-9]{1,3}(?:\.[0-9]{1,3}){3}")?.find_iter(s).map(|m| m.range()).filter(ok).collect())
}

fn ipv6(s: &str) -> Result<Vec<Range<usize>>> {
    let mut out = Vec::new();
    for m in compile("[0-9A-Fa-f:.]*:[0-9A-Fa-f:.]+")?.find_iter(s) {
        // The longest address is 45 characters; the rest is for punctuation.
        if m.len() > 60 || is_word(before(s, m.start())) || is_word(after(s, m.end())) {
            continue;
        }
        // Punctuation around it: "at ::1." or "fe80::1: timeout".
        let t = m.as_str().trim_end_matches('.');
        let t = if t.ends_with(':') && !t.ends_with("::") { &t[..t.len() - 1] } else { t };
        if t.matches(':').count() >= 2 && t != "::" && t.parse::<Ipv6Addr>().is_ok() {
            out.push(m.start()..m.start() + t.len());
        }
    }
    Ok(out)
}

fn email(s: &str) -> Result<Vec<Range<usize>>> {
    let re = compile(
        r"[A-Za-z0-9_%+-][A-Za-z0-9._%+-]*@(?:[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?\.)+[A-Za-z][A-Za-z0-9-]*[A-Za-z0-9]",
    )?;
    Ok(re.find_iter(s).map(|m| m.range()).filter(|r| known_tld(&s[r.clone()])).collect())
}

fn url(s: &str) -> Result<Vec<Range<usize>>> {
    let re = compile(r#"\b[A-Za-z][A-Za-z0-9+.-]{0,30}://[^\s<>"'`{}|\\^]+"#)?;
    Ok(re.find_iter(s).map(|m| m.start()..m.start() + trim_url(m.as_str()).len()).collect())
}

/// Drop punctuation that belongs to the sentence, not the URL, including a
/// closing bracket that was opened before it: `(see http://a.b/c).`
fn trim_url(u: &str) -> &str {
    let count = |c: char| u.matches(c).count();
    let (round, square) = (count('('), count('['));
    let (mut close_round, mut close_square) = (count(')'), count(']'));
    let mut end = u.len();
    while let Some(c) = u[..end].chars().next_back() {
        match c {
            '.' | ',' | ';' | ':' | '!' | '?' => {}
            ')' if close_round > round => close_round -= 1,
            ']' if close_square > square => close_square -= 1,
            _ => break,
        }
        end -= c.len_utf8();
    }
    &u[..end]
}

/// Endings that aren't in IANA's list but do name hosts: reserved ones (RFC
/// 6761, RFC 7686, ICANN's `internal`), then others common on private networks.
/// Not `home`, because of Java's `user.home`.
const PRIVATE_TLDS: &[&str] = &[
    "LOCAL",
    "INTERNAL",
    "LOCALHOST",
    "ONION",
    "TEST",
    "EXAMPLE",
    "INVALID", // reserved
    "LAN",
    "CORP",
    "INTRANET",
    "LOCALDOMAIN",
];

/// Whether the text after the last `.` is a top-level domain.
fn known_tld(host: &str) -> bool {
    static TLDS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    let tlds = TLDS.get_or_init(|| {
        include_str!("data_files/tlds-alpha-by-domain.txt")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .chain(PRIVATE_TLDS.iter().copied())
            .collect()
    });
    host.rsplit_once('.').is_some_and(|(_, t)| tlds.contains(t.to_ascii_uppercase().as_str()))
}

fn domain(s: &str) -> Result<Vec<Range<usize>>> {
    let re = compile(r"[A-Za-z0-9_](?:[A-Za-z0-9_-]*[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)+")?;
    let ok = |r: &Range<usize>| {
        let prev = before(s, r.start);
        // `/setup.sh` is a file, `//example.sh` a host.
        let in_path = prev == Some('\\') || (prev == Some('/') && !s[..r.start].ends_with("//"));
        let next = after(s, r.end);
        !in_path
            && !is_word(prev)
            && !matches!(prev, Some('.' | '-'))
            && !is_word(next)
            // The name part of an address, or a method call.
            && !matches!(next, Some('@' | '('))
            && known_tld(&s[r.clone()])
    };
    Ok(re.find_iter(s).map(|m| m.range()).filter(ok).collect())
}

fn mac(s: &str) -> Result<Vec<Range<usize>>> {
    let h = "[0-9A-Fa-f]{2}";
    let re = compile(&format!(r"{h}(?::{h}){{5}}|{h}(?:-{h}){{5}}|[0-9A-Fa-f]{{4}}(?:\.[0-9A-Fa-f]{{4}}){{2}}"))?;
    let ok = |r: &Range<usize>| {
        // Not part of something longer, such as a certificate fingerprint.
        let sep = s[r.clone()].chars().find(|c| !c.is_ascii_hexdigit());
        let mut next = s[r.end..].chars();
        let next = (next.next(), next.next());
        !is_word(before(s, r.start))
            && !(before(s, r.start) == sep && s[..r.start - 1].ends_with(|c: char| c.is_ascii_hexdigit()))
            && !is_word(next.0)
            && !(next.0 == sep && next.1.is_some_and(|c| c.is_ascii_hexdigit()))
    };
    Ok(re.find_iter(s).map(|m| m.range()).filter(ok).collect())
}

fn hex_runs(s: &str, lengths: &[usize]) -> Result<Vec<Range<usize>>> {
    let ok = |r: &Range<usize>| lengths.contains(&r.len()) && !is_word(before(s, r.start)) && !is_word(after(s, r.end));
    Ok(compile("[0-9A-Fa-f]{32,}")?.find_iter(s).map(|m| m.range()).filter(ok).collect())
}

fn path(s: &str) -> Result<Vec<Range<usize>>> {
    let re = compile(
        r#"[A-Za-z]:\\[^\s"'<>|?*:]*|\\\\[^\s\\"'<>|?*:]+\\[^\s"'<>|?*:]+|(?:~|\.{1,2})?(?:/[\w.@%+=,~#-]+)+/?"#,
    )?;
    let mut out = Vec::new();
    for m in re.find_iter(s) {
        let prev = before(s, m.start());
        if prev.is_none_or(|c| c.is_whitespace() || "\"'`=(:[>,;|".contains(c)) {
            let t = m.as_str().trim_end_matches(['.', ',', ';', ')', ']']);
            if t.len() > 1 {
                out.push(m.start()..m.start() + t.len());
            }
        }
    }
    Ok(out)
}

fn date(s: &str) -> Result<Vec<Range<usize>>> {
    let re = compile(concat!(
        // ISO 8601 and close relatives, git's `2024-06-19 12:00:00 +0100`.
        r"\d{4}-\d{2}-\d{2}(?:[Tt ]\d{2}:\d{2}(?::\d{2}(?:[.,]\d{1,9})?)?(?:[Zz]\b| ?[+-]\d{2}:?\d{2}\b)?)?",
        r"|\d{4}/\d{2}/\d{2}(?: \d{2}:\d{2}(?::\d{2})?)?",
        // Apache and nginx.
        r"|\d{2}/[A-Z][a-z]{2}/\d{4}:\d{2}:\d{2}:\d{2} [+-]\d{4}",
        // RFC 2822 and HTTP.
        r"|(?:[A-Z][a-z]{2}, )?\d{1,2} [A-Z][a-z]{2} \d{4} \d{2}:\d{2}(?::\d{2})? (?:[+-]\d{4}|GMT)",
        // ctime.
        r"|[A-Z][a-z]{2} [A-Z][a-z]{2} [ \d]\d \d{2}:\d{2}:\d{2} \d{4}",
    ))?;
    let ok = |r: &Range<usize>| {
        !is_word(before(s, r.start)) && !is_word(after(s, r.end)) && super::time::readable(&s[r.clone()])
    };
    Ok(re.find_iter(s).map(|m| m.range()).filter(ok).collect())
}

fn strings(v: Value, a: &Args) -> Result<Value> {
    let data = v.into_bytes();
    let min = usize::try_from(a.int("min"))
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| Error::Arg("min must be 1 or more".into()))?;
    let encoding = a.str("encoding");
    let width = if encoding == "ascii" { 1 } else { 2 };
    let printable = |b: u8| (b == b'\t' || (b' '..=b'~').contains(&b)).then_some(b as char);
    let char_at = |i: usize| match (encoding, data.get(i..i + width)?) {
        ("utf16le", &[lo, 0]) => printable(lo),
        ("utf16be", &[0, lo]) => printable(lo),
        ("ascii", &[b]) => printable(b),
        _ => None,
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let start = i;
        let mut text = String::new();
        while let Some(c) = char_at(i) {
            text.push(c);
            i += width;
        }
        if text.is_empty() {
            i += 1;
        } else if text.len() >= min {
            out.push(if a.bool("offsets") {
                Value::Map([("offset".into(), Value::from(start)), ("text".into(), text.into())].into())
            } else {
                text.into()
            });
        } else if width == 2 {
            // Too short: the text may start at the other byte alignment.
            i = start + 1;
        }
    }
    Ok(Value::List(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::test_util::{op, try_op};

    #[track_caller]
    fn check(what: &str, input: &str, want: &[&str]) {
        let got = op("extract", input, &[("type", what.into())]);
        assert_eq!(got, Value::List(want.iter().map(|s| Value::from(*s)).collect()), "{what}: {input}");
    }

    #[test]
    fn addresses() {
        check(
            "ipv4",
            "from 10.0.0.1:22, 192.168.1.254. bad 999.1.1.1 1.2.3 1.2.3.4.5 v1.2.3.4",
            &["10.0.0.1", "192.168.1.254"],
        );
        check("ipv4", "10.0.0.0/8 [8.8.8.8]", &["10.0.0.0", "8.8.8.8"]);
        check(
            "ipv6",
            "at ::1. [2001:db8::1]:80 fe80::1%eth0 12:34:56 std::vec foo::bar a :: b",
            &["::1", "2001:db8::1", "fe80::1"],
        );
        check("ipv6", "fe80::2: timeout", &["fe80::2"]);
        check("ip", "::ffff:1.2.3.4 then 5.6.7.8 and ::2", &["::ffff:1.2.3.4", "5.6.7.8", "::2"]);
        check(
            "mac",
            "00:11:22:aa:BB:cc 00-11-22-33-44-55 0011.2233.4455",
            &["00:11:22:aa:BB:cc", "00-11-22-33-44-55", "0011.2233.4455"],
        );
        check("mac", "AA:BB:CC:DD:EE:FF:00:11:22:33 00:11-22:33:44:55", &[]);
    }

    #[test]
    fn names_and_urls() {
        check(
            "email",
            "To: <bob.smith+x@mail.example.co.uk>, a@b, x@y.notatld; to=eve@evil.com.",
            &["bob.smith+x@mail.example.co.uk", "eve@evil.com"],
        );
        check(
            "url",
            r#"See (https://a.com/x_(y)?q=1&r=2), "http://[::1]:80/", ftp://h/f. <a href='https://b.org/'>"#,
            &["https://a.com/x_(y)?q=1&r=2", "http://[::1]:80/", "ftp://h/f", "https://b.org/"],
        );
        check(
            "domain",
            "evil.com, https://www.Example.org/setup.sh me.uk@site.net notes.txt _dmarc.a.io time.now() 1.2.3.4",
            &["evil.com", "www.Example.org", "site.net", "_dmarc.a.io"],
        );
        check(
            "domain",
            "dc01.corp.local db.prod.INTERNAL nas.lan abc.onion user.home settings.local.json",
            &["dc01.corp.local", "db.prod.INTERNAL", "nas.lan", "abc.onion"],
        );
        check("email", "root@mail.corp.local", &["root@mail.corp.local"]);
        check("domain", "xn--bcher-kva.example.com. foo.bar.nope", &["xn--bcher-kva.example.com"]);
    }

    #[test]
    fn hashes_paths_and_dates() {
        let (md5, sha256) = ("d41d8cd98f00b204e9800998ecf8427e", "a".repeat(64));
        let text = format!("{md5} {sha256} {}", "b".repeat(33));
        check("hash", &text, &[md5, &sha256]);
        check("sha256", &text, &[&sha256]);
        check("sha1", &text, &[]);
        check(
            "path",
            r#"open("/etc/passwd"), C:\Windows\cmd.exe; \\srv\share\f.txt >/dev/null ~/x ./run.sh and/or https://a.com/b </p> /"#,
            &["/etc/passwd", r"C:\Windows\cmd.exe", r"\\srv\share\f.txt", "/dev/null", "~/x", "./run.sh"],
        );
        check(
            "date",
            "2024-06-19T12:00:00Z x 2024-06-19 12:00:00,123 [19/Jun/2024:12:00:00 +0100] Wed, 19 Jun 2024 12:00:00 GMT; \
             Wed Jun 19 12:00:00 2024 2024/06/19 2024-13-45 2024-06-19 12:00:00 +0200",
            &[
                "2024-06-19T12:00:00Z",
                "2024-06-19 12:00:00,123",
                "19/Jun/2024:12:00:00 +0100",
                "Wed, 19 Jun 2024 12:00:00 GMT",
                "Wed Jun 19 12:00:00 2024",
                "2024/06/19",
                "2024-06-19 12:00:00 +0200",
            ],
        );
    }

    #[test]
    fn unique_and_all() {
        let s = "1.1.1.1 a.com 1.1.1.1";
        assert_eq!(
            op("extract", s, &[("type", "ip".into()), ("unique", true.into())]),
            Value::List(vec!["1.1.1.1".into()])
        );
        assert_eq!(op("extract_all", s, &[]).render_json(false), r#"{"domain":["a.com"],"ipv4":["1.1.1.1"]}"#);
        assert_eq!(op("extract_all", "", &[]).render_json(false), "{}");
        assert!(try_op("extract", s, &[]).is_err());
        // Multi-byte neighbours don't split characters.
        check("ip", "é1.2.3.4é →1.2.3.4→", &["1.2.3.4"]);
        check("mac", "é00:11:22:33:44:55→", &[]);
        for t in TYPES {
            op("extract", "→:.é@/\\:/→".repeat(50), &[("type", (*t).into())]);
        }
    }

    #[test]
    fn strings_in_binary() {
        let data = b"\x7fELF\x00\x01hello\tworld\x00abc\x00\x00w\x00i\x00d\x00e\x00\xff\xfftail".to_vec();
        let run = |args: &[(&'static str, Value)]| op("strings", Value::Bytes(data.clone()), args).render_json(false);
        assert_eq!(run(&[]), r#"["hello\tworld","tail"]"#);
        assert_eq!(run(&[("min", 3i64.into())]), r#"["ELF","hello\tworld","abc","tail"]"#);
        assert_eq!(run(&[("encoding", "utf16le".into())]), r#"["wide"]"#);
        assert_eq!(
            run(&[("encoding", "utf16le".into()), ("offsets", true.into())]),
            r#"[{"offset":23,"text":"wide"}]"#
        );
        assert!(try_op("strings", "x", &[("min", 0i64.into())]).is_err());
    }
}
