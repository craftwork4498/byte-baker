//! Dates and times: parse, format, convert time zones, add durations and
//! take differences. Built on `jiff`, with the IANA time zone database
//! bundled so results are the same in the browser and on every OS.
//!
//! There is no date type in [`Value`]: a date is the map `date_parse`
//! returns, and every op also accepts a Unix time (a number) or text.

use std::collections::BTreeMap;

use jiff::fmt::{rfc2822, strtime};
use jiff::tz::{Offset, TimeZone};
use jiff::{Span, Timestamp, ZonedDateTime as Zoned};

use super::prelude::*;

/// Named input formats (anything containing `%` is a strftime pattern).
const PARSE_FORMATS: &str = "auto, iso8601, rfc2822, unix, unix_ms, unix_us, unix_ns, filetime, webkit, cocoa";

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "date_parse",
        category: Category::Time,
        description: "Parse a date and time (a timestamp) into a map:\n\n\
            `iso` (RFC 3339, e.g. `2024-06-19T12:00:00Z`), `unix` (whole seconds since 1970, rounded down), \
            `nanos` (the nanoseconds after that), `unix_ms`, `tz` (the zone: `UTC`, an IANA name such as \
            `Europe/London`, or an offset such as `+05:30`), `offset`, `year`, `month`, `day`, `hour`, \
            `minute`, `second`, `weekday` (`Monday`…), `yday` (day of the year, 1-366) and `week` (ISO week).\n\n\
            `format` is one of: `auto` (the default), `iso8601` (also RFC 3339 and RFC 9557, `T` or a space \
            between date and time, `,` or `.` before fractions), `rfc2822` (email and HTTP dates, \
            `Wed, 19 Jun 2024 12:00:00 GMT`), `unix`, `unix_ms`, `unix_us`, `unix_ns`, `filetime` (Windows: \
            100 ns ticks since 1601), `webkit` (Chrome: microseconds since 1601), `cocoa` (Apple: seconds since \
            2001), or a strftime pattern such as `%d/%b/%Y:%H:%M:%S %z`.\n\n\
            `auto` reads numbers as Unix times, choosing the unit by size (below 10^11 seconds, then \
            milliseconds, microseconds, nanoseconds), then tries ISO 8601, RFC 2822, the Apache/nginx log \
            format (`19/Jun/2024:12:00:00 +0000`), ctime (`Wed Jun 19 12:00:00 2024`), git (`2024-06-19 12:00:00 +0100`) and `2024/06/19 12:00:00`. \
            It doesn't guess between day-first and month-first dates such as `01/02/2024`: give a pattern.\n\n\
            `tz` is the zone for times written without an offset, and the zone Unix times are shown in \
            (default UTC). Syslog times have no year: add one first, \
            e.g. `prepend(\"2024 \") | date_parse(format=\"%Y %b %e %H:%M:%S\")`.\n\n\
            Also accepts a map from `date_parse` (returned as is). Timestamp, epoch, datetime, strptime.",
        args: &[
            ArgSpec::text("format", "auto", "Input format: auto, a named format, or a strftime pattern"),
            ArgSpec::text("tz", "UTC", "Zone for times without an offset (IANA name, UTC or +HH:MM)"),
        ],
        input: Kind::Any,
        output: Kind::Map,
        run: Runner::Sync(|v, a| Ok(date_map(&parse_value(&v, a.str("format"), a.str("tz"))?))),
    },
    OpDef {
        name: "date_format",
        category: Category::Time,
        description: "Write a date as text or a number. The input is a map from `date_parse`, a Unix time \
            (sized as `date_parse` does) or text it can parse.\n\n\
            `format` is one of: `iso8601` (the default; RFC 3339, e.g. `2024-06-19T13:00:00+01:00`, with `Z` for \
            UTC and fractions only when there are any), `rfc2822` (`Wed, 19 Jun 2024 13:00:00 +0100`), `http` \
            (RFC 9110, always GMT: `Wed, 19 Jun 2024 12:00:00 GMT`), `unix`, `unix_ms`, `unix_us`, `unix_ns`, \
            `filetime`, `webkit`, `cocoa` (integers, rounded down), or a strftime pattern such as \
            `%Y-%m-%d %H:%M:%S %Z` (`%Y` year, `%m` month, `%d` day, `%H:%M:%S` time, `%f` fraction, \
            `%z` offset, `%Z` zone abbreviation, `%Q` IANA name, `%a`/`%A` weekday, `%b`/`%B` month name, \
            `%j` day of year, `%s` Unix seconds).\n\n\
            `tz` converts to that zone first (an IANA name such as `America/New_York`, `UTC` or `+05:30`); \
            empty keeps the date's own zone. Time zone conversion, strftime.",
        args: &[
            ArgSpec::text("format", "iso8601", "Output format: a named format or a strftime pattern"),
            ArgSpec::text("tz", "", "Convert to this zone first (empty keeps the date's zone)"),
        ],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(|v, a| {
            let z = parse_value(&v, "auto", "UTC")?;
            let z = match a.str("tz") {
                "" => z,
                tz => z.with_time_zone(zone(tz)?),
            };
            format_date(&z, a.str("format"))
        }),
    },
    OpDef {
        name: "date_add",
        category: Category::Time,
        description: "Add a duration to a date and return the map `date_parse` gives. The input is anything \
            `date_format` takes.\n\n\
            `duration` is like `1h30m`, `90s`, `2 days`, `-1w`, `1y 2mo` or ISO 8601 (`P1DT12H`); a leading `-` \
            subtracts. Years, months, weeks and days follow the calendar in the date's zone, so adding `1d` \
            across a daylight-saving change keeps the clock time; hours and smaller are exact. Adding a month to \
            31 January gives the last day of February.",
        args: &[ArgSpec::text_req("duration", "Duration to add, e.g. 1h30m, -2d, P1M")],
        input: Kind::Any,
        output: Kind::Map,
        run: Runner::Sync(|v, a| {
            let z = parse_value(&v, "auto", "UTC")?;
            let span: Span = a
                .str("duration")
                .trim()
                .parse()
                .map_err(|e| Error::Arg(format!("duration {:?}: {e}", a.str("duration"))))?;
            let z = z.checked_add(span).map_err(|e| Error::op(format!("adding {span}: {e}")))?;
            Ok(date_map(&z))
        }),
    },
    OpDef {
        name: "date_diff",
        category: Category::Time,
        description: "The time from the first date to the second, given a list of two dates (anything \
            `date_format` takes), e.g. `jq(\"[.start, .end]\") | date_diff(unit=\"minutes\")`. Negative when \
            the second is earlier.\n\n\
            `unit` is `seconds` (the default), `ms`, `minutes`, `hours`, `days` or `weeks` (a number: an integer \
            when it divides exactly), `human` (`1d 2h 3m 4.5s`) or `iso` (ISO 8601, `P1DT2H3M4.5S`). Days are \
            24 hours. Elapsed time, duration, time between.",
        args: &[ArgSpec::choice(
            "unit",
            &["seconds", "ms", "minutes", "hours", "days", "weeks", "human", "iso"],
            "seconds",
            "Unit of the result",
        )],
        input: Kind::List,
        output: Kind::Any,
        run: Runner::Sync(|v, a| {
            let items = v.into_list()?;
            let [from, to] = items.as_slice() else {
                return Err(Error::op(format!("date_diff needs a list of two dates, got {}", items.len())));
            };
            let from = parse_value(from, "auto", "UTC")?.timestamp().as_nanosecond();
            let to = parse_value(to, "auto", "UTC")?.timestamp().as_nanosecond();
            Ok(duration_value(to - from, a.str("unit")))
        }),
    },
];

// ---------- reading dates ----------

/// A time zone by name: `UTC` (or `Z`, `GMT`), an offset (`+05:30`,
/// `-0800`, `+01`), or an IANA name.
fn zone(name: &str) -> Result<TimeZone> {
    let name = name.trim();
    match name {
        "" | "UTC" | "utc" | "Z" | "z" | "GMT" => return Ok(TimeZone::UTC),
        _ => {}
    }
    if let Some(off) = parse_offset(name) {
        return Ok(TimeZone::fixed(off));
    }
    TimeZone::get(name).map_err(|_| {
        Error::Arg(format!("unknown time zone {name:?} (try an IANA name such as Europe/London, or +01:00)"))
    })
}

/// `+HH`, `+HHMM`, `+HH:MM` (or with `-`).
fn parse_offset(s: &str) -> Option<Offset> {
    let (sign, rest) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    let digits: String = rest.chars().filter(|c| *c != ':').collect();
    if !digits.bytes().all(|b| b.is_ascii_digit()) || !matches!(digits.len(), 2 | 4) {
        return None;
    }
    let h: i32 = digits[..2].parse().ok()?;
    let m: i32 = if digits.len() == 4 { digits[2..].parse().ok()? } else { 0 };
    if h > 25 || m > 59 {
        return None;
    }
    Offset::from_seconds(sign * (h * 3600 + m * 60)).ok()
}

/// Nanoseconds per unit of a numeric format, and its epoch's distance
/// from the Unix epoch in those units.
fn numeric_format(format: &str) -> Option<(i128, i128)> {
    Some(match format {
        "unix" => (1_000_000_000, 0),
        "unix_ms" => (1_000_000, 0),
        "unix_us" => (1_000, 0),
        "unix_ns" => (1, 0),
        // 100 ns ticks since 1601-01-01.
        "filetime" => (100, 116_444_736_000_000_000),
        // Microseconds since 1601-01-01.
        "webkit" => (1_000, 11_644_473_600_000_000),
        // Seconds since 2001-01-01: the epoch is after Unix's.
        "cocoa" => (1_000_000_000, -978_307_200),
        _ => return None,
    })
}

/// The unit `auto` picks for a bare number.
fn auto_unit(n: f64) -> &'static str {
    match n.abs() {
        x if x < 1e11 => "unix",
        x if x < 1e14 => "unix_ms",
        x if x < 1e17 => "unix_us",
        _ => "unix_ns",
    }
}

fn from_number(v: &Value, format: &str, tz: &TimeZone) -> Result<Zoned> {
    let f = v.as_f64()?;
    let format = if format == "auto" { auto_unit(f) } else { format };
    let (unit, epoch) = numeric_format(format).ok_or_else(|| Error::Arg(format!("unknown format {format:?}")))?;
    let nanos = match v {
        Value::Int(i) => (i128::from(*i) - epoch) * unit,
        // Far outside any date, and small enough for the arithmetic below.
        _ if !f.is_finite() || f.abs() > 1e20 => return Err(Error::op(format!("{f} is not a time"))),
        // Whole units exactly, the fraction to the nearest nanosecond.
        _ => (f.trunc() as i128 - epoch) * unit + (f.fract() * unit as f64).round() as i128,
    };
    let ts = Timestamp::from_nanosecond(nanos).map_err(|e| Error::op(format!("{f} as {format}: {e}")))?;
    Ok(ts.to_zoned_datetime(tz.clone()))
}

/// A number written as text: optional sign, digits, optional fraction.
fn numeric_text(s: &str) -> Option<Value> {
    let body = s.strip_prefix(['-', '+']).unwrap_or(s);
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    if int.is_empty() || !int.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if s.contains('.') { s.parse().ok().map(Value::Float) } else { s.parse().ok().map(Value::Int) }
}

/// strftime patterns `auto` tries after ISO 8601 and RFC 2822.
const AUTO_PATTERNS: &[&str] = &[
    "%d/%b/%Y:%H:%M:%S %z", // Apache and nginx access logs
    "%a %b %e %H:%M:%S %Y", // ctime, asctime
    "%Y-%m-%d %H:%M:%S %z", // git
    "%Y/%m/%d %H:%M:%S",
    "%Y/%m/%d %H:%M",
    "%Y/%m/%d",
];

fn from_text(s: &str, format: &str, tz: &TimeZone) -> Result<Zoned> {
    let s = s.trim();
    if numeric_format(format).is_some() {
        let n = numeric_text(s).ok_or_else(|| Error::op(format!("{s:?} is not a number")))?;
        return from_number(&n, format, tz);
    }
    let found = match format {
        "auto" => {
            if let Some(n) = numeric_text(s) {
                return from_number(&n, "auto", tz);
            }
            iso(s, tz)
                .or_else(|| rfc2822::parse(s).ok())
                .or_else(|| AUTO_PATTERNS.iter().find_map(|p| pattern(s, p, tz).ok()))
        }
        "iso8601" => iso(s, tz),
        "rfc2822" => Some(rfc2822::parse(s).map_err(|e| Error::op(format!("{s:?} as RFC 2822: {e}")))?),
        p if p.contains('%') => Some(pattern(s, p, tz)?),
        other => {
            return Err(Error::Arg(format!("unknown format {other:?}: use {PARSE_FORMATS}, or a strftime pattern")));
        }
    };
    found.ok_or_else(|| match format {
        "auto" => Error::op(format!("can't read {s:?} as a date (give a format, e.g. format=\"%d.%m.%Y %H:%M\")")),
        f => Error::op(format!("can't read {s:?} as {f}")),
    })
}

/// ISO 8601 / RFC 3339 / RFC 9557: with a zone annotation, with an offset,
/// or civil (in `tz`), date and time or date alone.
fn iso(s: &str, tz: &TimeZone) -> Option<Zoned> {
    if let Ok(z) = s.parse::<Zoned>() {
        return Some(z);
    }
    if let Ok(ts) = s.parse::<Timestamp>() {
        // Keep the written offset as the date's zone.
        let off = offset_of(s);
        return Some(ts.to_zoned_datetime(off.map_or(TimeZone::UTC, TimeZone::fixed)));
    }
    if let Ok(dt) = s.parse::<jiff::civil::DateTime>() {
        return dt.to_zoned_datetime(tz.clone()).ok();
    }
    None
}

/// The UTC offset written at the end of an ISO 8601 time, if not `Z`.
fn offset_of(s: &str) -> Option<Offset> {
    let tail = s.get(s.len().saturating_sub(6)..)?;
    let at = tail.rfind(['+', '-'])?;
    parse_offset(&tail[at..]).filter(|o| o.seconds() != 0 || !s.ends_with(['Z', 'z']))
}

/// Parse with a strftime pattern. The zone comes from the input (`%z`,
/// `%Q`) when it has one, else `tz`; a date alone means midnight.
fn pattern(s: &str, p: &str, tz: &TimeZone) -> Result<Zoned> {
    let tm = strtime::parse(p, s).map_err(|e| Error::op(format!("{s:?} doesn't match {p:?}: {e}")))?;
    if let Ok(z) = tm.to_zoned_datetime() {
        return Ok(z);
    }
    if let (Some(off), Ok(ts)) = (tm.offset(), tm.to_timestamp()) {
        return Ok(ts.to_zoned_datetime(TimeZone::fixed(off)));
    }
    let dt = match tm.to_datetime() {
        Ok(dt) => dt,
        Err(_) => tm
            .to_date()
            .map_err(|e| Error::op(format!("{s:?} with {p:?}: {e}")))?
            .to_datetime(jiff::civil::Time::midnight()),
    };
    dt.to_zoned_datetime(tz.clone()).map_err(|e| Error::op(format!("{s:?}: {e}")))
}

/// Whether `date_parse` reads this text without a format.
pub(super) fn readable(s: &str) -> bool {
    from_text(s, "auto", &TimeZone::UTC).is_ok()
}

/// A date from any value the ops accept.
fn parse_value(v: &Value, format: &str, tz: &str) -> Result<Zoned> {
    let tz = zone(tz)?;
    match v {
        Value::Map(m) => from_map(m),
        Value::Int(_) | Value::Float(_) if format == "auto" || numeric_format(format).is_some() => {
            from_number(v, format, &tz)
        }
        // A number with a text format: 20240619 as %Y%m%d.
        Value::Int(_) | Value::Float(_) => from_text(&v.clone().into_text()?, format, &tz),
        Value::Text(s) => from_text(s, format, &tz),
        Value::Bytes(_) => from_text(&v.clone().into_text()?, format, &tz),
        other => {
            Err(Error::op(format!("expected a date (text, a number or a map from date_parse), got {}", other.kind())))
        }
    }
}

/// The map `date_parse` returns, read back from `unix`, `nanos` and `tz`.
fn from_map(m: &BTreeMap<String, Value>) -> Result<Zoned> {
    let int = |k: &str| match m.get(k) {
        Some(Value::Int(i)) => Ok(Some(*i)),
        None => Ok(None),
        Some(v) => Err(Error::op(format!("date map: {k:?} should be an integer, got {}", v.kind()))),
    };
    let unix = int("unix")?.ok_or_else(|| Error::op("a date map needs a \"unix\" key, as date_parse gives"))?;
    let nanos = i128::from(unix) * 1_000_000_000 + i128::from(int("nanos")?.unwrap_or(0));
    let tz = match m.get("tz") {
        Some(v) => zone(&v.clone().into_text()?)?,
        None => TimeZone::UTC,
    };
    let ts = Timestamp::from_nanosecond(nanos).map_err(|e| Error::op(format!("date map: {e}")))?;
    Ok(ts.to_zoned_datetime(tz))
}

// ---------- writing dates ----------

fn offset_text(off: Offset) -> String {
    let s = off.seconds();
    let (sign, s) = if s < 0 { ('-', -s) } else { ('+', s) };
    match s % 60 {
        0 => format!("{sign}{:02}:{:02}", s / 3600, s / 60 % 60),
        sec => format!("{sign}{:02}:{:02}:{sec:02}", s / 3600, s / 60 % 60),
    }
}

fn zone_name(z: &Zoned) -> String {
    match z.time_zone().iana_name() {
        Some(n) => n.to_string(),
        None if z.offset().seconds() == 0 => "UTC".into(),
        None => offset_text(z.offset()),
    }
}

/// RFC 3339 in the date's own offset, `Z` for UTC.
fn iso_text(z: &Zoned) -> String {
    if z.offset().seconds() == 0 && zone_name(z) == "UTC" {
        z.timestamp().to_string()
    } else {
        z.timestamp().display_with_offset(z.offset()).to_string()
    }
}

fn date_map(z: &Zoned) -> Value {
    let ns = z.timestamp().as_nanosecond();
    let int = |n: i128| Value::Int(n as i64);
    let small = |n: i8| Value::Int(i64::from(n));
    let mut m = BTreeMap::new();
    m.insert("iso".into(), Value::Text(iso_text(z)));
    m.insert("unix".into(), int(ns.div_euclid(1_000_000_000)));
    m.insert("nanos".into(), int(ns.rem_euclid(1_000_000_000)));
    m.insert("unix_ms".into(), int(ns.div_euclid(1_000_000)));
    m.insert("tz".into(), Value::Text(zone_name(z)));
    m.insert("offset".into(), Value::Text(offset_text(z.offset())));
    m.insert("year".into(), Value::Int(i64::from(z.year())));
    m.insert("month".into(), small(z.month()));
    m.insert("day".into(), small(z.day()));
    m.insert("hour".into(), small(z.hour()));
    m.insert("minute".into(), small(z.minute()));
    m.insert("second".into(), small(z.second()));
    m.insert("weekday".into(), Value::Text(format!("{:?}", z.weekday())));
    m.insert("yday".into(), Value::Int(i64::from(z.day_of_year())));
    m.insert("week".into(), small(z.date().iso_week_date().week()));
    Value::Map(m)
}

fn format_date(z: &Zoned, format: &str) -> Result<Value> {
    if let Some((unit, epoch)) = numeric_format(format) {
        let n = z.timestamp().as_nanosecond().div_euclid(unit) + epoch;
        return i64::try_from(n)
            .map(Value::Int)
            .map_err(|_| Error::op(format!("{} doesn't fit {format}", iso_text(z))));
    }
    let text = match format {
        "iso8601" => iso_text(z),
        "rfc2822" => rfc2822::to_string(z).map_err(|e| Error::op(format!("RFC 2822: {e}")))?,
        "http" => rfc2822::DateTimePrinter::new()
            .timestamp_to_rfc9110_string(&z.timestamp())
            .map_err(|e| Error::op(format!("HTTP date: {e}")))?,
        p if p.contains('%') => strtime::format(p, z).map_err(|e| Error::op(format!("format {p:?}: {e}")))?,
        other => {
            return Err(Error::Arg(format!(
                "unknown format {other:?}: use iso8601, rfc2822, http, unix, unix_ms, unix_us, unix_ns, filetime, webkit, cocoa, or a strftime pattern"
            )));
        }
    };
    Ok(Value::Text(text))
}

// ---------- durations ----------

/// Seconds with a fraction, without trailing zeros: `4`, `4.5`, `0.000001`.
fn seconds_text(ns: i128) -> String {
    let (s, frac) = (ns / 1_000_000_000, ns % 1_000_000_000);
    if frac == 0 {
        return s.to_string();
    }
    let f = format!("{frac:09}");
    format!("{s}.{}", f.trim_end_matches('0'))
}

fn duration_value(ns: i128, unit: &str) -> Value {
    let per = match unit {
        "ms" => 1_000_000,
        "minutes" => 60_000_000_000,
        "hours" => 3_600_000_000_000,
        "days" => 86_400_000_000_000,
        "weeks" => 604_800_000_000_000,
        "human" | "iso" => return Value::Text(duration_text(ns, unit == "iso")),
        _ => 1_000_000_000,
    };
    if ns % per == 0 {
        i64::try_from(ns / per).map_or(Value::Float(ns as f64 / per as f64), Value::Int)
    } else {
        Value::Float(ns as f64 / per as f64)
    }
}

/// `1d 2h 3m 4.5s`, or ISO 8601 `P1DT2H3M4.5S`. Days are 24 hours.
fn duration_text(ns: i128, iso: bool) -> String {
    let sign = if ns < 0 { "-" } else { "" };
    let ns = ns.abs();
    let day = 86_400_000_000_000;
    let (d, rest) = (ns / day, ns % day);
    let (h, rest) = (rest / 3_600_000_000_000, rest % 3_600_000_000_000);
    let (m, rest) = (rest / 60_000_000_000, rest % 60_000_000_000);
    let s = seconds_text(rest);
    if iso {
        let mut out = format!("{sign}P");
        if d > 0 {
            out += &format!("{d}D");
        }
        if h > 0 || m > 0 || rest > 0 || d == 0 {
            out.push('T');
            if h > 0 {
                out += &format!("{h}H");
            }
            if m > 0 {
                out += &format!("{m}M");
            }
            if rest > 0 || (d == 0 && h == 0 && m == 0) {
                out += &format!("{s}S");
            }
        }
        return out;
    }
    let mut parts = Vec::new();
    for (n, u) in [(d, "d"), (h, "h"), (m, "m")] {
        if n > 0 {
            parts.push(format!("{n}{u}"));
        }
    }
    if rest > 0 || parts.is_empty() {
        parts.push(format!("{s}s"));
    }
    format!("{sign}{}", parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::test_util::{op, try_op};

    fn parse(input: impl Into<Value>, args: &[(&'static str, Value)]) -> BTreeMap<String, Value> {
        match op("date_parse", input, args) {
            Value::Map(m) => m,
            v => panic!("not a map: {v:?}"),
        }
    }

    fn iso_of(input: impl Into<Value>, args: &[(&'static str, Value)]) -> String {
        parse(input, args)["iso"].clone().into_text().unwrap()
    }

    #[test]
    fn auto_reads_common_forms() {
        let want = "2024-06-19T12:00:00Z";
        for s in [
            "2024-06-19T12:00:00Z",
            "2024-06-19 12:00:00Z",
            "2024-06-19T12:00:00",
            "2024-06-19 12:00:00",
            "Wed, 19 Jun 2024 12:00:00 GMT",
            "Wed, 19 Jun 2024 12:00:00 +0000",
            "19/Jun/2024:12:00:00 +0000",
            "Wed Jun 19 12:00:00 2024",
            "2024/06/19 12:00:00",
            "1718798400",
            "1718798400000",
            "1718798400000000",
            "1718798400000000000",
        ] {
            assert_eq!(iso_of(s, &[]), want, "{s}");
        }
        assert_eq!(iso_of(Value::Int(1_718_798_400), &[]), want);
        assert_eq!(iso_of("2024-06-19", &[]), "2024-06-19T00:00:00Z");
        assert_eq!(iso_of("2024-06-19 12:00:00,25", &[]), "2024-06-19T12:00:00.25Z");
        assert_eq!(iso_of(Value::Float(1_718_798_400.5), &[]), "2024-06-19T12:00:00.5Z");
        assert!(try_op("date_parse", "01/02/2024", &[]).is_err());
        assert!(try_op("date_parse", "not a date", &[]).unwrap_err().to_string().contains("give a format"));
    }

    #[test]
    fn keeps_the_written_offset_and_zone() {
        let m = parse("2024-06-19T13:00:00+01:00", &[]);
        assert_eq!(m["iso"], Value::from("2024-06-19T13:00:00+01:00"));
        assert_eq!(m["unix"], Value::Int(1_718_798_400));
        assert_eq!(m["tz"], Value::from("+01:00"));
        assert_eq!(m["hour"], Value::Int(13));
        let m = parse("2024-06-19T13:00:00+01:00[Europe/London]", &[]);
        assert_eq!(m["tz"], Value::from("Europe/London"));
        // Civil times are in `tz`, with its DST rules.
        let m = parse("2024-06-19 13:00", &[("tz", "Europe/London".into())]);
        assert_eq!((m["unix"].clone(), m["offset"].clone()), (Value::Int(1_718_798_400), Value::from("+01:00")));
        let m = parse("2024-01-19 13:00", &[("tz", "Europe/London".into())]);
        assert_eq!(m["offset"], Value::from("+00:00"));
        assert!(try_op("date_parse", "2024", &[("tz", "Mars/Olympus".into())]).is_err());
    }

    #[test]
    fn map_fields() {
        let m = parse("2024-06-19T12:34:56.789Z", &[]);
        let ints = |k: &str| m[k].clone();
        assert_eq!(ints("nanos"), Value::Int(789_000_000));
        assert_eq!(ints("unix_ms"), Value::Int(1_718_800_496_789));
        assert_eq!((ints("year"), ints("month"), ints("day")), (Value::Int(2024), Value::Int(6), Value::Int(19)));
        assert_eq!((ints("minute"), ints("second")), (Value::Int(34), Value::Int(56)));
        assert_eq!(m["weekday"], Value::from("Wednesday"));
        assert_eq!((ints("yday"), ints("week")), (Value::Int(171), Value::Int(25)));
        // Before 1970: whole seconds round down, nanos stay positive.
        let m = parse("1969-12-31T23:59:59.5Z", &[]);
        assert_eq!((m["unix"].clone(), m["nanos"].clone()), (Value::Int(-1), Value::Int(500_000_000)));
        // A map passes through date_parse and date_format unchanged.
        let v = op("date_parse", "2024-06-19T13:00:00+01:00[Europe/London]", &[]);
        assert_eq!(op("date_parse", v.clone(), &[]), v);
        assert_eq!(op("date_format", v, &[]), Value::from("2024-06-19T13:00:00+01:00"));
    }

    #[test]
    fn epochs_match_reference_values() {
        // FILETIME and WebKit values from Python:
        //   (datetime(2024,6,19,12,tzinfo=timezone.utc) - datetime(1601,1,1,tzinfo=timezone.utc)) // timedelta(microseconds=1)
        let cases = [
            ("filetime", 133_632_720_000_000_000i64),
            ("webkit", 13_363_272_000_000_000),
            ("cocoa", 740_491_200),
            ("unix_ms", 1_718_798_400_000),
            ("unix_ns", 1_718_798_400_000_000_000),
        ];
        for (format, n) in cases {
            assert_eq!(iso_of(Value::Int(n), &[("format", format.into())]), "2024-06-19T12:00:00Z", "{format}");
            assert_eq!(iso_of(n.to_string(), &[("format", format.into())]), "2024-06-19T12:00:00Z", "{format}");
            assert_eq!(
                op("date_format", "2024-06-19T12:00:00Z", &[("format", format.into())]),
                Value::Int(n),
                "{format}"
            );
        }
    }

    #[test]
    fn numbers_with_patterns_and_out_of_range() {
        assert_eq!(iso_of(Value::Int(20_240_619), &[("format", "%Y%m%d".into())]), "2024-06-19T00:00:00Z");
        for v in [Value::Float(1e30), Value::Float(f64::NAN), Value::Int(i64::MAX)] {
            for format in ["unix", "cocoa", "filetime"] {
                let _ = try_op("date_parse", v.clone(), &[("format", format.into())]);
            }
        }
        assert!(try_op("date_parse", Value::Float(1e30), &[]).is_err());
        assert!(try_op("date_parse", "9".repeat(400), &[]).is_err());
    }

    #[test]
    fn patterns_and_formats() {
        let iso = iso_of("19.06.2024 14:00", &[("format", "%d.%m.%Y %H:%M".into()), ("tz", "Europe/Berlin".into())]);
        assert_eq!(iso, "2024-06-19T14:00:00+02:00");
        assert_eq!(iso_of("2024 Jun  9 08:01:02", &[("format", "%Y %b %e %H:%M:%S".into())]), "2024-06-09T08:01:02Z");
        assert_eq!(iso_of("19/06/2024", &[("format", "%d/%m/%Y".into())]), "2024-06-19T00:00:00Z");
        assert!(try_op("date_parse", "2024-06-19", &[("format", "%d/%m/%Y".into())]).is_err());

        let fmt =
            |f: &str, tz: &str| op("date_format", "2024-06-19T12:00:00Z", &[("format", f.into()), ("tz", tz.into())]);
        assert_eq!(fmt("iso8601", "America/New_York"), Value::from("2024-06-19T08:00:00-04:00"));
        assert_eq!(fmt("iso8601", "+05:30"), Value::from("2024-06-19T17:30:00+05:30"));
        assert_eq!(fmt("rfc2822", "Europe/London"), Value::from("Wed, 19 Jun 2024 13:00:00 +0100"));
        assert_eq!(fmt("http", "Europe/London"), Value::from("Wed, 19 Jun 2024 12:00:00 GMT"));
        assert_eq!(fmt("%Y-%m-%d %H:%M:%S %Z", "Asia/Tokyo"), Value::from("2024-06-19 21:00:00 JST"));
        assert_eq!(fmt("%A %j %s", ""), Value::from("Wednesday 171 1718798400"));
        assert_eq!(fmt("unix", ""), Value::Int(1_718_798_400));
        assert!(try_op("date_format", "2024-06-19", &[("format", "nope".into())]).is_err());
        assert!(try_op("date_format", "2024-06-19", &[("tz", "Nowhere".into())]).is_err());
    }

    #[test]
    fn add_follows_the_calendar() {
        let add = |d: &str, by: &str, tz: &str| {
            let v = op("date_parse", d, &[("tz", tz.into())]);
            op("date_add", v, &[("duration", by.into())]).into_map().unwrap()["iso"].clone().into_text().unwrap()
        };
        assert_eq!(add("2024-06-19T12:00:00Z", "1h30m", "UTC"), "2024-06-19T13:30:00Z");
        assert_eq!(add("2024-06-19T12:00:00Z", "-2d", "UTC"), "2024-06-17T12:00:00Z");
        assert_eq!(add("2024-06-19T12:00:00Z", "P1DT12H", "UTC"), "2024-06-21T00:00:00Z");
        assert_eq!(add("2024-01-31T00:00:00Z", "1mo", "UTC"), "2024-02-29T00:00:00Z");
        // Across the end of British Summer Time: a day keeps the clock time, 24h doesn't.
        assert_eq!(add("2024-10-26 12:00", "1d", "Europe/London"), "2024-10-27T12:00:00+00:00");
        assert_eq!(add("2024-10-26 12:00", "24h", "Europe/London"), "2024-10-27T11:00:00+00:00");
        assert!(try_op("date_add", "2024-06-19", &[("duration", "soon".into())]).is_err());
    }

    #[test]
    fn diff_units() {
        let pair = |a: &str, b: &str| Value::List(vec![a.into(), b.into()]);
        let diff = |unit: &str| {
            op("date_diff", pair("2024-06-19T12:00:00Z", "2024-06-20T14:03:04.5+00:00"), &[("unit", unit.into())])
        };
        assert_eq!(diff("seconds"), Value::Float(93_784.5));
        assert_eq!(diff("ms"), Value::Int(93_784_500));
        assert_eq!(diff("human"), Value::from("1d 2h 3m 4.5s"));
        assert_eq!(diff("iso"), Value::from("P1DT2H3M4.5S"));
        let d = |a: &str, b: &str, unit: &str| op("date_diff", pair(a, b), &[("unit", unit.into())]);
        assert_eq!(d("2024-06-19", "2024-06-26", "weeks"), Value::Int(1));
        assert_eq!(d("2024-06-19T12:00:00Z", "2024-06-19T11:00:00Z", "minutes"), Value::Int(-60));
        assert_eq!(d("2024-06-19", "2024-06-19", "iso"), Value::from("PT0S"));
        assert_eq!(d("2024-06-19", "2024-06-19", "human"), Value::from("0s"));
        assert_eq!(d("2024-06-19T00:00:00Z", "2024-06-18T23:00:00Z", "human"), Value::from("-1h"));
        // Mixed inputs: a Unix time and text.
        assert_eq!(
            op("date_diff", Value::List(vec![Value::Int(0), "1970-01-02".into()]), &[("unit", "days".into())]),
            Value::Int(1)
        );
        assert!(try_op("date_diff", Value::List(vec!["2024-06-19".into()]), &[]).is_err());
    }
}
