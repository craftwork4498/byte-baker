//! `diff`: Myers' O(ND) algorithm in linear space, over tokens (lines, words
//! or characters) numbered as integers. Written by hand because the `similar`
//! crate added 90 KB (gzipped) to the web app.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::prelude::*;

/// Edits to search for in one go before settling for a good split rather
/// than the best one. Bounds the time to about (tokens x this).
const MAX_COST: usize = 1024;

pub static OPS: &[OpDef] = &[OpDef {
    name: "diff",
    category: Category::Text,
    description: "Compare a list of two texts, old then new, e.g. from `bytebaker run --slurp -e diff old new` or a \
        `fork`. `by=\"lines\"` gives a unified diff (as `diff -u`, without the file names); `words` and `chars` give \
        the whole text with `[-removed-]` and `{+added+}` marked, like `git diff --word-diff`. Equal texts give \
        empty text for `lines`, and the text itself otherwise.\n\n\
        `list=true` returns a list of `{change, text}` maps instead, where `change` is `same`, `removed` or `added`.",
    args: &[
        ArgSpec::choice("by", &["lines", "words", "chars"], "lines", "Unit to compare"),
        ArgSpec::int("context", 3, "Unchanged lines to show around each change (by=lines)"),
        ArgSpec::bool("list", false, "Return a list of changes"),
    ],
    input: Kind::List,
    output: Kind::Any,
    run: Runner::Sync(diff),
}];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Change {
    Same,
    Removed,
    Added,
}

fn diff(v: Value, a: &Args) -> Result<Value> {
    let texts = v.into_list()?.into_iter().map(Value::into_text).collect::<Result<Vec<_>>>()?;
    let [old, new] = texts.as_slice() else {
        return Err(Error::op(format!("diff needs a list of two texts, got {}", texts.len())));
    };
    let by = a.str("by");
    let changes = compare(&tokens(old, by), &tokens(new, by));
    if by == "lines" && !a.bool("list") {
        let context = usize::try_from(a.int("context")).map_err(|_| Error::Arg("context can't be negative".into()))?;
        return Ok(unified(&changes, context).into());
    }
    // Neighbouring tokens with the same change are joined.
    let mut runs: Vec<(Change, String)> = Vec::new();
    for (change, text) in changes {
        match runs.last_mut() {
            Some((c, t)) if *c == change => t.push_str(text),
            _ => runs.push((change, text.to_string())),
        }
    }
    if a.bool("list") {
        let item = |(change, text): (Change, String)| {
            let change = match change {
                Change::Same => "same",
                Change::Removed => "removed",
                Change::Added => "added",
            };
            Value::Map([("change".into(), change.into()), ("text".into(), text.into())].into())
        };
        return Ok(Value::List(runs.into_iter().map(item).collect()));
    }
    let mark = |(change, text): (Change, String)| match change {
        Change::Same => text,
        Change::Removed => format!("[-{text}-]"),
        Change::Added => format!("{{+{text}+}}"),
    };
    Ok(runs.into_iter().map(mark).collect::<String>().into())
}

/// Lines with their endings, characters, or alternate runs of space and
/// non-space.
fn tokens<'a>(s: &'a str, by: &str) -> Vec<&'a str> {
    match by {
        "chars" => s.char_indices().map(|(i, c)| &s[i..i + c.len_utf8()]).collect(),
        "words" => {
            let mut out = Vec::new();
            let mut rest = s;
            while let Some(first) = rest.chars().next() {
                let space = first.is_whitespace();
                let end = rest.find(|c: char| c.is_whitespace() != space).unwrap_or(rest.len());
                out.push(&rest[..end]);
                rest = &rest[end..];
            }
            out
        }
        _ => s.split_inclusive('\n').collect(),
    }
}

/// Every token of both texts, in order: removals before additions.
fn compare<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<(Change, &'a str)> {
    let mut ids: HashMap<&str, usize> = HashMap::new();
    let mut number = |l: &[&'a str]| -> Vec<usize> {
        l.iter()
            .map(|t| {
                let next = ids.len();
                *ids.entry(t).or_insert(next)
            })
            .collect()
    };
    let (a, b) = (number(old), number(new));
    let (mut removed, mut added) = (vec![false; a.len()], vec![false; b.len()]);
    mark(&a, &b, &mut removed, &mut added);
    let mut out = Vec::with_capacity(old.len().max(new.len()));
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && removed[i] {
            out.push((Change::Removed, old[i]));
            i += 1;
        } else if j < b.len() && added[j] {
            out.push((Change::Added, new[j]));
            j += 1;
        } else {
            out.push((Change::Same, old[i]));
            i += 1;
            j += 1;
        }
    }
    out
}

/// Mark the tokens of `a` that were removed and those of `b` that were added.
fn mark(mut a: &[usize], mut b: &[usize], mut removed: &mut [bool], mut added: &mut [bool]) {
    loop {
        let same = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        (a, b) = (&a[same..], &b[same..]);
        (removed, added) = (&mut removed[same..], &mut added[same..]);
        let same = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
        (a, b) = (&a[..a.len() - same], &b[..b.len() - same]);
        if a.is_empty() || b.is_empty() {
            removed[..a.len()].fill(true);
            added[..b.len()].fill(true);
            return;
        }
        // Solve the part before the split, then go round again for the rest.
        let (x, y) = split(a, b);
        let (removed_head, removed_tail) = removed.split_at_mut(x);
        let (added_head, added_tail) = added.split_at_mut(y);
        mark(&a[..x], &b[..y], removed_head, added_head);
        (a, b, removed, added) = (&a[x..], &b[y..], removed_tail, added_tail);
    }
}

/// A point in the middle of a shortest edit path, found by searching from
/// both ends at once. `a` and `b` aren't empty and share no first or last
/// token, so the point is never a corner.
fn split(a: &[usize], b: &[usize]) -> (usize, usize) {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let delta = n - m;
    let limit = (((n + m + 1) / 2) as usize).min(MAX_COST) as isize;
    let size = 2 * limit as usize + 3;
    let at = |k: isize| (k + limit + 1) as usize;
    // Furthest x reached on each diagonal k = x - y, from the start and (as a
    // distance from the end, on diagonals counted from there) from the end.
    let (mut fwd, mut back) = (vec![0isize; size], vec![0isize; size]);
    for d in 0..=limit {
        for k in (-d..=d).step_by(2) {
            let mut x = if k == -d || (k != d && fwd[at(k - 1)] < fwd[at(k + 1)]) {
                fwd[at(k + 1)]
            } else {
                fwd[at(k - 1)] + 1
            };
            let mut y = x - k;
            while x < n && y < m && x >= 0 && y >= 0 && a[x as usize] == b[y as usize] {
                (x, y) = (x + 1, y + 1);
            }
            fwd[at(k)] = x;
            let other = delta - k;
            if delta % 2 != 0 && other.abs() < d && x + back[at(other)] >= n && x <= n && (0..=m).contains(&y) {
                return (x as usize, y as usize);
            }
        }
        for k in (-d..=d).step_by(2) {
            let mut x = if k == -d || (k != d && back[at(k - 1)] < back[at(k + 1)]) {
                back[at(k + 1)]
            } else {
                back[at(k - 1)] + 1
            };
            let mut y = x - k;
            while x < n && y < m && y >= 0 && a[(n - 1 - x) as usize] == b[(m - 1 - y) as usize] {
                (x, y) = (x + 1, y + 1);
            }
            back[at(k)] = x;
            let other = delta - k;
            if delta % 2 == 0 && other.abs() <= d && x + fwd[at(other)] >= n && x <= n && (0..=m).contains(&y) {
                return ((n - x) as usize, (m - y) as usize);
            }
        }
    }
    // Very different: split at the point furthest from the start.
    (-limit..=limit)
        .step_by(2)
        .map(|k| (fwd[at(k)], fwd[at(k)] - k))
        .filter(|&(x, y)| x <= n && (0..=m).contains(&y) && x + y < n + m)
        .max_by_key(|(x, y)| x + y)
        .map_or((a.len(), 0), |(x, y)| (x as usize, y as usize))
}

/// Unified diff hunks, as `diff -u` writes them after its two header lines.
fn unified(changes: &[(Change, &str)], context: usize) -> String {
    let mut out = String::new();
    // Line numbers, counted from 0, at the start of `at`.
    let (mut at, mut old, mut new) = (0, 0, 0);
    let next_change = |from: usize| changes[from..].iter().position(|(c, _)| *c != Change::Same).map(|i| from + i);
    while let Some(first) = next_change(at) {
        let start = first.saturating_sub(context).max(at);
        // Take in later changes while the context between them would touch.
        let mut last = first;
        while let Some(next) = next_change(last + 1).filter(|n| n - last - 1 <= context.saturating_mul(2)) {
            last = next;
        }
        let end = last.saturating_add(context).saturating_add(1).min(changes.len());
        (old, new) = (old + start - at, new + start - at);
        let hunk = &changes[start..end];
        let old_len = hunk.iter().filter(|(c, _)| *c != Change::Added).count();
        let new_len = hunk.iter().filter(|(c, _)| *c != Change::Removed).count();
        let range = |from: usize, len: usize| match len {
            0 => format!("{from},0"),
            1 => format!("{}", from + 1),
            _ => format!("{},{len}", from + 1),
        };
        let _ = writeln!(out, "@@ -{} +{} @@", range(old, old_len), range(new, new_len));
        for (change, line) in hunk {
            out.push(match change {
                Change::Same => ' ',
                Change::Removed => '-',
                Change::Added => '+',
            });
            out.push_str(line);
            if !line.ends_with('\n') {
                out.push_str("\n\\ No newline at end of file\n");
            }
        }
        (at, old, new) = (end, old + old_len, new + new_len);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::test_util::{op, try_op};

    fn pair(a: &str, b: &str) -> Value {
        Value::List(vec![a.into(), b.into()])
    }

    #[test]
    fn unified_diffs() {
        assert_eq!(
            op("diff", pair("a\nb\nc\nd\n", "a\nx\nc\nd\n"), &[("context", 1i64.into())]),
            Value::from("@@ -1,3 +1,3 @@\n a\n-b\n+x\n c\n")
        );
        assert_eq!(op("diff", pair("a\n", "a\n"), &[]), Value::from(""));
        assert_eq!(op("diff", pair("", "a\n"), &[]), Value::from("@@ -0,0 +1 @@\n+a\n"));
        assert_eq!(
            op("diff", pair("a", "a\n"), &[]),
            Value::from("@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+a\n")
        );
        assert!(op("diff", pair("a\n", "b\n"), &[("context", i64::MAX.into())]).into_text().is_ok());
        assert!(try_op("diff", pair("a", "b"), &[("context", (-1i64).into())]).is_err());
        assert!(try_op("diff", Value::List(vec!["a".into()]), &[]).is_err());
    }

    #[test]
    fn inline_and_list() {
        let by = |a: &str, b: &str, by: &str| op("diff", pair(a, b), &[("by", by.into())]);
        assert_eq!(by("the old way", "the new way", "words"), Value::from("the [-old-]{+new+} way"));
        assert_eq!(by("cat", "cart", "chars"), Value::from("ca{+r+}t"));
        assert_eq!(by("é", "e", "chars"), Value::from("[-é-]{+e+}"));
        assert_eq!(by("same", "same", "words"), Value::from("same"));
        assert_eq!(
            op("diff", pair("a\nb\n", "a\n"), &[("list", true.into())]).render_json(false),
            r#"[{"change":"same","text":"a\n"},{"change":"removed","text":"b\n"}]"#
        );
    }

    /// The fewest removals and additions, by dynamic programming.
    fn best(a: &[&str], b: &[&str]) -> usize {
        let mut row = vec![0usize; b.len() + 1];
        for x in a {
            let mut diagonal = 0;
            for (j, y) in b.iter().enumerate() {
                let up = row[j + 1];
                row[j + 1] = if x == y { diagonal + 1 } else { up.max(row[j]) };
                diagonal = up;
            }
        }
        a.len() + b.len() - 2 * row[b.len()]
    }

    #[test]
    fn edits_are_correct_and_minimal() {
        // A small generator, so the test is the same every time.
        let mut seed = 1u32;
        let mut random = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        for round in 0..3000 {
            let letters = ["a", "b", "c", "d", "e", "f"];
            let mut text =
                |max: u32| (0..random(max)).map(|_| letters[random(2 + round % 5) as usize]).collect::<Vec<_>>();
            let (a, b) = (text(25), text(25));
            let changes = compare(&a, &b);
            let side = |drop: Change| changes.iter().filter(|(c, _)| *c != drop).map(|(_, t)| *t).collect::<Vec<_>>();
            assert_eq!((side(Change::Added), side(Change::Removed)), (a.clone(), b.clone()));
            let edits = changes.iter().filter(|(c, _)| *c != Change::Same).count();
            assert_eq!(edits, best(&a, &b), "{a:?} {b:?}");
        }
        // Far more edits than the search limit: still correct.
        let a: Vec<String> = (0..9000).map(|i| (i * 7919 % 9001).to_string()).collect();
        let b: Vec<String> = (0..9000).map(|i| (i * 104_729 % 9001).to_string()).collect();
        let (a, b): (Vec<&str>, Vec<&str>) = (a.iter().map(|s| &**s).collect(), b.iter().map(|s| &**s).collect());
        let changes = compare(&a, &b);
        let side = |drop: Change| changes.iter().filter(|(c, _)| *c != drop).map(|(_, t)| *t).collect::<Vec<_>>();
        assert!(side(Change::Added) == a && side(Change::Removed) == b);
    }
}
