//! Tidying and comparing text: case styles, wrapping, padding, stripping
//! markup, Unicode normalisation and edit distance.

use super::prelude::*;
use super::text::compile;
use crate::registry::ArgKind;

/// Widest `pad` and `wrap`, so a typo can't use up the memory.
const MAX_WIDTH: i64 = 1_000_000;
/// Most work `distance` will do: the product of the two lengths.
const MAX_CELLS: usize = 400_000_000;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "change_case",
        category: Category::Text,
        description: "Change the case style of text: `title` (`Hello There World`), `sentence` (`Hello there. World`), \
            `swap` (upper to lower and back), `snake` (`hello_there_world`), `kebab` (`hello-there-world`), `constant` \
            (`HELLO_THERE_WORLD`), `camel` (`helloThereWorld`) or `pascal` (`HelloThereWorld`). The last five are for \
            identifiers: each line is split into words at spaces, punctuation and changes of case \
            (`parseHTTPHeader` is parse, HTTP, header) and joined again. See also `upper` and `lower`.",
        args: &[ArgSpec {
            name: "to",
            kind: ArgKind::Choice(&["title", "sentence", "swap", "snake", "kebab", "constant", "camel", "pascal"]),
            default: Dflt::Required,
            help: "Case style",
        }],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, a| Ok(change_case(&v.into_text()?, a.str("to")).into())),
    },
    OpDef {
        name: "wrap",
        category: Category::Text,
        description: "Break long lines so none is longer than `width` characters. `words` breaks at spaces (a longer \
            word stays whole); `chars` breaks anywhere, as for base64 or PEM. Shorter lines aren't joined. \
            Fold, reflow.",
        args: &[
            ArgSpec::int("width", 76, "Longest line, in characters"),
            ArgSpec::choice("at", &["words", "chars"], "words", "Where lines may break"),
        ],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(wrap),
    },
    OpDef {
        name: "pad",
        category: Category::Text,
        description: "Pad text to at least `width` characters, for columns or leading zeros \
            (`pad(8, with=\"0\", side=\"start\")`). Longer text is unchanged. Align, justify, zero-fill.",
        args: &[
            ArgSpec {
                name: "width",
                kind: ArgKind::Int,
                default: Dflt::Required,
                help: "Length to reach, in characters",
            },
            ArgSpec::text("with", " ", "Text to pad with, repeated"),
            ArgSpec::choice("side", &["end", "start", "both"], "end", "Where the padding goes (both centres the text)"),
        ],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(pad),
    },
    OpDef {
        name: "number_lines",
        category: Category::Text,
        description: "Put a line number before each line, like `nl` or `cat -n`. (With `--lines` or in \
            per-line mode, use `format(\"{$line}: {}\")` instead.)",
        args: &[
            ArgSpec::int("start", 1, "Number of the first line"),
            ArgSpec::text("separator", "\t", "Text between the number and the line"),
        ],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, a| {
            let mut n = a.int("start");
            let mut out = String::new();
            for line in v.into_text()?.split_inclusive('\n') {
                out += &format!("{n}{}{line}", a.str("separator"));
                n = n.saturating_add(1);
            }
            Ok(out.into())
        }),
    },
    OpDef {
        name: "strip",
        category: Category::Text,
        description: "Remove one kind of clutter: `ansi` (terminal colours and other escape sequences), `html` (tags, \
            comments, and the contents of script and style; follow with `html_unescape` for `&amp;` and the like), \
            `nul` (NUL bytes, also from binary data) or `control` (control characters except tab and line endings). \
            `html` is for reading, not for making untrusted HTML safe. Remove colour codes, tags, null bytes.",
        args: &[ArgSpec {
            name: "what",
            kind: ArgKind::Choice(&["ansi", "html", "nul", "control"]),
            default: Dflt::Required,
            help: "What to remove",
        }],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(strip),
    },
    OpDef {
        name: "normalise_unicode",
        category: Category::Text,
        description: "Put Unicode text in a normal form (normalize), so text that looks the same compares the same. \
            `nfc` combines letters and accents, `nfd` separates them; `nfkc` and `nfkd` also replace \
            compatibility characters, such as full-width letters, ligatures (`ﬁ`) and `²`.",
        args: &[ArgSpec::choice("form", &["nfc", "nfd", "nfkc", "nfkd"], "nfc", "Normal form")],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(|v, a| Ok(normalise(&v.into_text()?, a.str("form")).into())),
    },
    OpDef {
        name: "remove_diacritics",
        category: Category::Text,
        description: "Remove accents and other marks from letters: `Crème Brûlée` becomes `Creme Brulee`. Also \
            replaces letters that have a stroke or are joined, which aren't accents in Unicode: `ø` `ł` `đ` `ħ` \
            become `o` `l` `d` `h`, `ß` `æ` `œ` become `ss` `ae` `oe`. Strip accents.",
        args: &[],
        input: Kind::Text,
        output: Kind::Text,
        run: Runner::Sync(remove_diacritics),
    },
    OpDef {
        name: "distance",
        category: Category::Text,
        description: "How different the text is from another, in characters. `levenshtein` is the fewest insertions, \
            deletions and replacements to turn one into the other; `hamming` counts the positions that differ, and \
            needs equal lengths. Finds typos and look-alike domains: \
            `where (distance(\"example.com\") | compare(\"<=\", 2))`. Edit distance, similarity.",
        args: &[
            ArgSpec::text_req("to", "Text to compare with"),
            ArgSpec::choice("metric", &["levenshtein", "hamming"], "levenshtein", "Kind of distance"),
        ],
        input: Kind::Text,
        output: Kind::Number,
        run: Runner::Sync(distance),
    },
];

/// Split an identifier or phrase into words.
fn words(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = vec![String::new()];
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            out.push(String::new());
            continue;
        }
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
        // `aB`, `1B`, and the `H` of `HTTPHeader`.
        if c.is_uppercase()
            && prev.is_some_and(|p| p.is_lowercase() || p.is_numeric() || (p.is_uppercase() && next_lower))
        {
            out.push(String::new());
        }
        out.last_mut().expect("never empty").push(c);
    }
    out.retain(|w| !w.is_empty());
    out
}

fn capitalise(w: &str) -> String {
    let mut chars = w.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect()).unwrap_or_default()
}

fn change_case(s: &str, to: &str) -> String {
    let join = |sep: &str, f: &dyn Fn((usize, &String)) -> String| {
        s.split_inclusive('\n')
            .map(|line| {
                let body = line.trim_end_matches(['\n', '\r']);
                let joined = words(body).iter().enumerate().map(f).collect::<Vec<_>>().join(sep);
                joined + &line[body.len()..]
            })
            .collect::<String>()
    };
    match to {
        "snake" => join("_", &|(_, w)| w.to_lowercase()),
        "kebab" => join("-", &|(_, w)| w.to_lowercase()),
        "constant" => join("_", &|(_, w)| w.to_uppercase()),
        "camel" => join("", &|(i, w)| if i == 0 { w.to_lowercase() } else { capitalise(w) }),
        "pascal" => join("", &|(_, w)| capitalise(w)),
        "swap" => s
            .chars()
            .flat_map(
                |c| if c.is_uppercase() { c.to_lowercase().collect::<Vec<_>>() } else { c.to_uppercase().collect() },
            )
            .collect(),
        style => {
            // Upper-case the next letter after a space (title) or a full stop (sentence).
            let title = style == "title";
            let (mut start, mut stopped) = (true, false);
            let mut out = String::with_capacity(s.len());
            for c in s.chars() {
                if c.is_alphanumeric() {
                    if start {
                        out.extend(c.to_uppercase())
                    } else {
                        out.extend(c.to_lowercase())
                    }
                    start = false;
                } else {
                    out.push(c);
                    // `3.14` and `don't` don't start anything.
                    let space = c.is_whitespace();
                    start |= if title { space || matches!(c, '-' | '/' | '(' | '"' | '_') } else { space && stopped };
                }
                stopped = matches!(c, '.' | '!' | '?') || (stopped && !c.is_alphanumeric());
            }
            out
        }
    }
}

fn width(a: &Args) -> Result<usize> {
    match a.int("width") {
        n @ 1..=MAX_WIDTH => Ok(n as usize),
        n => Err(Error::Arg(format!("width must be between 1 and {MAX_WIDTH}, not {n}"))),
    }
}

fn wrap(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let width = width(a)?;
    let mut out = String::with_capacity(s.len() + s.len() / width + 1);
    for line in s.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let end = &line[body.len()..];
        if body.chars().count() <= width {
            out.push_str(line);
            continue;
        }
        if a.str("at") == "chars" {
            for (i, c) in body.chars().enumerate() {
                if i > 0 && i % width == 0 {
                    out.push('\n');
                }
                out.push(c);
            }
        } else {
            // The indent stays on the first line.
            let indent = &body[..body.len() - body.trim_start().len()];
            out.push_str(indent);
            let mut col = indent.chars().count();
            for (i, word) in body.split_whitespace().enumerate() {
                let n = word.chars().count();
                if i > 0 && col + 1 + n > width {
                    out.push('\n');
                    col = 0;
                } else if i > 0 {
                    out.push(' ');
                    col += 1;
                }
                out.push_str(word);
                col += n;
            }
        }
        out.push_str(end);
    }
    Ok(out.into())
}

fn pad(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let with = a.str("with");
    if with.is_empty() {
        return Err(Error::Arg("`with` can't be empty".into()));
    }
    let need = width(a)?.saturating_sub(s.chars().count());
    let fill = |n: usize| with.chars().cycle().take(n).collect::<String>();
    Ok(match a.str("side") {
        "start" => fill(need) + &s,
        "both" => fill(need / 2) + &s + &fill(need - need / 2),
        _ => s + &fill(need),
    }
    .into())
}

fn strip(v: Value, a: &Args) -> Result<Value> {
    let what = a.str("what");
    if what == "nul"
        && let Value::Bytes(mut b) = v
    {
        b.retain(|b| *b != 0);
        return Ok(Value::Bytes(b));
    }
    let s = v.into_text()?;
    Ok(match what {
        "nul" => s.replace('\0', ""),
        "control" => s.chars().filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r')).collect(),
        "ansi" => {
            // CSI (colours, cursor), OSC (titles, links), other strings, and short escapes.
            let re = compile(concat!(
                r"(?:\x1b\[|\x{9b})[0-?]*[ -/]*[@-~]",
                r"|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)",
                r"|\x1b[PX^_][^\x1b]*\x1b\\",
                r"|\x1b[ -/]*[0-~]",
            ))?;
            re.replace_all(&s, "").into_owned()
        }
        _ => {
            let blocks =
                compile(r"(?is)<!--.*?-->|<script(?:\s[^>]*)?>.*?</script\s*>|<style(?:\s[^>]*)?>.*?</style\s*>")?;
            let tags = compile(r#"</?[A-Za-z!?](?:"[^"]*"|'[^']*'|[^'">])*>"#)?;
            tags.replace_all(&blocks.replace_all(&s, ""), "").into_owned()
        }
    }
    .into())
}

fn normalise(s: &str, form: &str) -> String {
    use icu_normalizer::{ComposingNormalizer, DecomposingNormalizer};
    match form {
        "nfd" => DecomposingNormalizer::new_nfd().normalize(s),
        "nfkc" => ComposingNormalizer::new_nfkc().normalize(s),
        "nfkd" => DecomposingNormalizer::new_nfkd().normalize(s),
        _ => ComposingNormalizer::new_nfc().normalize(s),
    }
    .into_owned()
}

fn remove_diacritics(v: Value, _: &Args) -> Result<Value> {
    let s = v.into_text()?;
    if s.is_ascii() {
        return Ok(s.into());
    }
    let bare = normalise(&s, "nfd");
    let bare = compile(r"\p{Mn}+")?.replace_all(&bare, "");
    let mut out = String::with_capacity(bare.len());
    for c in bare.chars() {
        let plain = match c {
            'ø' => "o",
            'Ø' => "O",
            'ł' => "l",
            'Ł' => "L",
            'đ' | 'ð' => "d",
            'Đ' | 'Ð' => "D",
            'ħ' => "h",
            'Ħ' => "H",
            'ŧ' => "t",
            'Ŧ' => "T",
            'ı' => "i",
            'ß' => "ss",
            'ẞ' => "SS",
            'æ' => "ae",
            'Æ' => "AE",
            'œ' => "oe",
            'Œ' => "OE",
            'þ' => "th",
            'Þ' => "Th",
            c => {
                out.push(c);
                continue;
            }
        };
        out.push_str(plain);
    }
    // Put back what NFD took apart without marks, such as Korean syllables.
    Ok(normalise(&out, "nfc").into())
}

fn distance(v: Value, a: &Args) -> Result<Value> {
    let (x, y): (Vec<char>, Vec<char>) = (v.into_text()?.chars().collect(), a.str("to").chars().collect());
    if a.str("metric") == "hamming" {
        if x.len() != y.len() {
            return Err(Error::op(format!("hamming distance needs equal lengths, got {} and {}", x.len(), y.len())));
        }
        return Ok(Value::from(x.iter().zip(&y).filter(|(a, b)| a != b).count()));
    }
    if x.len().saturating_mul(y.len()) > MAX_CELLS {
        return Err(Error::op(format!("texts of {} and {} characters are too long to compare", x.len(), y.len())));
    }
    // One row of the table: the distance from x[..=i] to each prefix of y.
    let mut row: Vec<usize> = (0..=y.len()).collect();
    for (i, a) in x.iter().enumerate() {
        let mut diagonal = i;
        row[0] = i + 1;
        for (j, b) in y.iter().enumerate() {
            let replace = diagonal + usize::from(a != b);
            diagonal = row[j + 1];
            row[j + 1] = replace.min(row[j] + 1).min(diagonal + 1);
        }
    }
    Ok(Value::from(row[y.len()]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::test_util::{op, try_op};

    fn text(name: &str, input: &str, args: &[(&'static str, Value)]) -> String {
        op(name, input, args).into_text().unwrap()
    }

    #[test]
    fn cases() {
        let case = |s: &str, to: &str| text("change_case", s, &[("to", to.into())]);
        for (to, want) in [
            ("snake", "parse_http_header2_value"),
            ("kebab", "parse-http-header2-value"),
            ("constant", "PARSE_HTTP_HEADER2_VALUE"),
            ("camel", "parseHttpHeader2Value"),
            ("pascal", "ParseHttpHeader2Value"),
        ] {
            assert_eq!(case("parseHTTPHeader2Value", to), want);
            assert_eq!(case(" parse http-header2_value", to), want);
        }
        assert_eq!(case("oneTwo\r\nThree Four\n", "snake"), "one_two\r\nthree_four\n");
        assert_eq!(case("don't STOP well-known 3rd", "title"), "Don't Stop Well-Known 3rd");
        assert_eq!(case("hELLO THERE. it IS 3.14! ok", "sentence"), "Hello there. It is 3.14! Ok");
        assert_eq!(case("Straße É", "swap"), "sTRASSE é");
        assert_eq!(case("", "camel"), "");
    }

    #[test]
    fn layout() {
        let wrap = |s: &str, w: i64, at: &str| text("wrap", s, &[("width", w.into()), ("at", at.into())]);
        assert_eq!(wrap("the quick brown fox\nshort\n", 10, "words"), "the quick\nbrown fox\nshort\n");
        assert_eq!(wrap("  a bb unbreakable c", 5, "words"), "  a\nbb\nunbreakable\nc");
        assert_eq!(wrap("abcdefg", 3, "chars"), "abc\ndef\ng");
        assert_eq!(wrap("ééé", 3, "chars"), "ééé");
        assert!(try_op("wrap", "x", &[("width", 0i64.into())]).is_err());

        let pad = |s: &str, w: i64, with: &str, side: &str| {
            text("pad", s, &[("width", w.into()), ("with", with.into()), ("side", side.into())])
        };
        assert_eq!(pad("7f", 8, "0", "start"), "0000007f");
        assert_eq!(pad("é", 4, "-=", "end"), "é-=-");
        assert_eq!(pad("ab", 5, " ", "both"), " ab  ");
        assert_eq!(pad("long", 2, " ", "end"), "long");
        assert!(try_op("pad", "x", &[("width", i64::MAX.into())]).is_err());
        assert!(try_op("pad", "x", &[("width", 3i64.into()), ("with", "".into())]).is_err());

        assert_eq!(text("number_lines", "a\n\nb", &[("start", 9i64.into())]), "9\ta\n10\t\n11\tb");
    }

    #[test]
    fn stripping() {
        let strip = |s: &str, what: &str| text("strip", s, &[("what", what.into())]);
        assert_eq!(
            strip(
                "\x1b[1;31mred\x1b[0m \x1b]0;title\x07x \x1b]8;;http://a\x1b\\link\x1b]8;;\x1b\\ \x1b(B\x1b=ok",
                "ansi"
            ),
            "red x link ok"
        );
        assert_eq!(
            strip(
                "<p class=\"a>b\">Hi &amp; <b>bye</b></p><!-- <x> --><SCRIPT src=x>if (a<b) {}</script >\n1 < 2 > 1",
                "html"
            ),
            "Hi &amp; bye\n1 < 2 > 1"
        );
        assert_eq!(strip("a\0b\x07\tc\n", "control"), "ab\tc\n");
        assert_eq!(strip("a\0b", "nul"), "ab");
        assert_eq!(op("strip", Value::Bytes(vec![0, 255, 0]), &[("what", "nul".into())]), Value::Bytes(vec![255]));
    }

    #[test]
    fn unicode() {
        let form = |s: &str, f: &str| text("normalise_unicode", s, &[("form", f.into())]);
        assert_eq!(form("e\u{301}", "nfc"), "é");
        assert_eq!(form("é", "nfd"), "e\u{301}");
        assert_eq!(form("ﬁ ² Ａ é", "nfkc"), "fi 2 A é");
        assert_eq!(form("ﬁ é", "nfkd"), "fi e\u{301}");
        assert_eq!(
            text("remove_diacritics", "Crème Brûlée Łódź Ærø straße 한국어 日本", &[]),
            "Creme Brulee Lodz AEro strasse 한국어 日本"
        );
    }

    #[test]
    fn distances() {
        let d = |a: &str, b: &str| op("distance", a, &[("to", b.into())]);
        assert_eq!(d("kitten", "sitting"), Value::Int(3));
        assert_eq!(d("", "abc"), Value::Int(3));
        assert_eq!(d("abc", ""), Value::Int(3));
        assert_eq!(d("paypa1.com", "paypal.com"), Value::Int(1));
        assert_eq!(d("é", "e"), Value::Int(1));
        assert_eq!(op("distance", "karolin", &[("to", "kathrin".into()), ("metric", "hamming".into())]), Value::Int(3));
        assert!(try_op("distance", "a", &[("to", "ab".into()), ("metric", "hamming".into())]).is_err());
        assert!(try_op("distance", "a".repeat(30_000), &[("to", "b".repeat(30_000).into())]).is_err());
    }
}
