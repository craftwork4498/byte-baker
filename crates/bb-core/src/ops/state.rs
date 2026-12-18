//! State across records: running totals, ranges, and comparisons with the
//! previous record. A recipe with any of these runs its records one at a
//! time, in input order (see `Plan::is_stateful`).

use std::collections::BTreeMap;

use super::data::get_path;
use super::math::num;
use super::prelude::*;
use crate::registry::ArgKind;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "acc_add",
        category: Category::State,
        description: "Add to a running total kept across records and return the new total, like awk's `s += $3`. \
                      Adds `amount`, or the value itself (as a number) when `amount` isn't given. \
                      Totals start at 0; read one later with acc_get.",
        args: &[
            ArgSpec::text_req("name", "Name of the total"),
            ArgSpec {
                name: "amount",
                kind: ArgKind::Float,
                default: Dflt::Null,
                help: "Amount to add (default: the value)",
            },
        ],
        input: Kind::Any,
        output: Kind::Number,
        run: Runner::Sync(acc_add),
    },
    OpDef {
        name: "acc_get",
        category: Category::State,
        description: "Read a value kept across records (by acc_add or acc_set), or `default` (0 if not given) when it isn't set.",
        args: &[
            ArgSpec::text_req("name", "Name of the value"),
            ArgSpec {
                name: "default",
                kind: ArgKind::Text,
                default: Dflt::Null,
                help: "Value when not set (default 0)",
            },
        ],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(|_, a| Ok(a.env().state().get(&key(a)).unwrap_or_else(|| default(a)))),
    },
    OpDef {
        name: "acc_set",
        category: Category::State,
        description: "Keep the current value across records under `name` (read it with acc_get); the value passes through.",
        args: &[ArgSpec::text_req("name", "Name of the value")],
        input: Kind::Any,
        output: Kind::Any,
        run: Runner::Sync(|v, a| {
            a.env().state().set(&key(a), v.clone());
            Ok(v)
        }),
    },
    OpDef {
        name: "between",
        category: Category::State,
        description: "True from a record matching `start` up to and including the next one matching `end`, like sed's \
                      `/start/,/end/` range: `where between(\"^BEGIN\", \"^END\")`. Both are regular expressions; \
                      `end` is checked from the record after the start, and a range left open runs to the end.",
        args: &[
            ArgSpec::text_req("start", "Regex that opens the range"),
            ArgSpec::text_req("end", "Regex that closes it"),
        ],
        input: Kind::Text,
        output: Kind::Bool,
        run: Runner::Sync(between),
    },
    OpDef {
        name: "changed",
        category: Category::State,
        description: "True when the value (or the field at `by`) differs from the previous record's, and for the first \
                      record: `where changed` drops adjacent repeats like `uniq`.",
        args: &[ArgSpec::text("by", "", "Path of the field to compare (empty = the whole value)")],
        input: Kind::Any,
        output: Kind::Bool,
        run: Runner::Sync(changed),
    },
    OpDef {
        name: "first_time",
        category: Category::State,
        description: "True the first time a value (or the field at `by`) is seen in the run: `where first_time` keeps \
                      the first of each, in input order, like awk's `!seen[$0]++`. Remembers every distinct key.",
        args: &[ArgSpec::text("by", "", "Path of the key (empty = the whole value)")],
        input: Kind::Any,
        output: Kind::Bool,
        run: Runner::Sync(first_time),
    },
    OpDef {
        name: "once",
        category: Category::State,
        description: "True only the first time it runs in a run, e.g. `if once { prepend(\"name,count\\n\") }` to add \
                      a header before the first output (awk's BEGIN), or after a `where`, before the first match.",
        args: &[],
        input: Kind::Any,
        output: Kind::Bool,
        run: Runner::Sync(|_, a| {
            Ok(Value::Bool(a.env().state().update(&instance(a), |slot| slot.replace(Value::Null).is_none())))
        }),
    },
];

/// User-named values (`acc_*`) and per-op state (`@id`) can't collide: the
/// latter start with `@`.
fn key(a: &Args) -> String {
    a.str("name").to_string()
}

fn instance(a: &Args) -> String {
    format!("@{}", a.str("@id"))
}

fn default(a: &Args) -> Value {
    match a.get("default") {
        Value::Null => Value::Int(0),
        v => v.clone(),
    }
}

fn acc_add(v: Value, a: &Args) -> Result<Value> {
    let amount = match a.get("amount") {
        Value::Null => v,
        amount => amount.clone(),
    };
    let add = amount.as_f64()?;
    let name = key(a);
    a.env().state().update(&name, |slot| {
        let total = match slot.as_ref() {
            None => 0.0,
            Some(t) => t.as_f64().map_err(|_| Error::op(format!("`{name}` holds {}, not a number", t.kind())))?,
        };
        let new = num(total + add);
        *slot = Some(new.clone());
        Ok(new)
    })
}

fn between(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let start = super::text::compile(a.str("start"))?;
    let end = super::text::compile(a.str("end"))?;
    let id = instance(a);
    let state = a.env().state();
    let open = state.get(&id).is_some();
    let inside = if open {
        if end.is_match(&s) {
            state.update(&id, |slot| *slot = None);
        }
        true
    } else if start.is_match(&s) {
        state.set(&id, Value::Null);
        true
    } else {
        false
    };
    Ok(Value::Bool(inside))
}

fn pick(v: Value, a: &Args) -> Value {
    match a.str("by") {
        "" => v,
        path => get_path(&v, path).cloned().unwrap_or(Value::Null),
    }
}

fn changed(v: Value, a: &Args) -> Result<Value> {
    let k = pick(v, a);
    Ok(Value::Bool(a.env().state().update(&instance(a), |slot| {
        let differs = slot.as_ref() != Some(&k);
        *slot = Some(k);
        differs
    })))
}

fn first_time(v: Value, a: &Args) -> Result<Value> {
    // Keys are kept as their JSON, in a map used as a set.
    let k = pick(v, a).render_json(false);
    Ok(Value::Bool(a.env().state().update(&instance(a), |slot| {
        let seen = match slot.get_or_insert_with(|| Value::Map(BTreeMap::new())) {
            Value::Map(m) => m,
            _ => unreachable!("first_time keeps a map"),
        };
        seen.insert(k, Value::Null).is_none()
    })))
}

#[cfg(test)]
mod tests {
    use crate::{Ctx, Env, Plan, Value, dsl};

    /// Run `src` over `records` in order with one shared state, like the CLI
    /// does for stateful recipes; dropped records are left out.
    fn over(src: &str, records: &[&str]) -> Vec<String> {
        let plan = Plan::new(&dsl::parse(src).unwrap()).unwrap();
        assert!(plan.is_stateful());
        let env = Env::default();
        let ctx = Ctx::new(false);
        records
            .iter()
            .filter_map(|r| futures::executor::block_on(plan.run(Value::from(*r), &ctx, &env)).unwrap())
            .map(|v| v.into_text().unwrap())
            .collect()
    }

    #[test]
    fn running_totals() {
        assert_eq!(over("fields | get(\"1\") | acc_add(\"t\")", &["a 2", "b 3", "c 4.5"]), ["2", "5", "9.5"]);
        assert_eq!(over("acc_add(\"n\", amount=1) | format(\"{}\")", &["x", "y", "z"]), ["1", "2", "3"]);
        // A total read back in another step, and kept beside the record.
        let src = "fork { branch {} branch { length | acc_add(\"bytes\") } } | format(\"{0} ({1})\")";
        assert_eq!(over(src, &["ab", "cde"]), ["ab (2)", "cde (5)"]);
        assert_eq!(over("acc_get(\"missing\")", &["x"]), ["0"]);
        assert_eq!(over("acc_get(\"missing\", default=\"none\")", &["x"]), ["none"]);
        // The previous record, kept with acc_set.
        let src =
            "fork { branch { acc_get(\"prev\", default=\"-\") } branch { acc_set(\"prev\") } } | format(\"{0}>{1}\")";
        assert_eq!(over(src, &["a", "b", "c"]), ["->a", "a>b", "b>c"]);
        assert!(
            futures::executor::block_on(async {
                let plan = Plan::new(&dsl::parse("acc_set(\"t\") | acc_add(\"t\")").unwrap()).unwrap();
                plan.run(Value::from("word"), &Ctx::new(false), &Env::default()).await
            })
            .is_err()
        );
    }

    #[test]
    fn ranges_like_sed() {
        let lines = ["a", "BEGIN", "b", "END", "c", "BEGIN", "d"];
        assert_eq!(over("where between(\"^BEGIN\", \"^END\")", &lines), ["BEGIN", "b", "END", "BEGIN", "d"]);
        // The end is only looked for after the start: one line can't open and close a range.
        assert_eq!(over("where between(\"x\", \"x\")", &["x", "y", "x", "z"]), ["x", "y", "x"]);
        // Two ranges in one recipe keep their own state.
        let src = "where between(\"^a\", \"^b\") | where not between(\"1\", \"2\")";
        assert_eq!(over(src, &["a", "1", "x", "2", "y", "b", "z"]), ["a", "y", "b"]);
    }

    #[test]
    fn adjacent_repeats_and_first_sightings() {
        assert_eq!(over("where changed", &["a", "a", "b", "a", "a"]), ["a", "b", "a"]);
        assert_eq!(over("where first_time", &["a", "a", "b", "a", "c", "b"]), ["a", "b", "c"]);
        let recs = ["x 1", "y 1", "z 2", "w 1"];
        assert_eq!(over("where (fields | changed(by=\"1\"))", &recs), ["x 1", "z 2", "w 1"]);
        assert_eq!(over("where (fields | first_time(by=\"1\"))", &recs), ["x 1", "z 2"]);
    }

    #[test]
    fn once_for_headers() {
        let src = "if once { prepend(\"HEAD \") }";
        assert_eq!(over(src, &["a", "b"]), ["HEAD a", "b"]);
        // After a where, before the first record that gets through.
        let src = "where contains(\"!\") | if once { prepend(\"> \") }";
        assert_eq!(over(src, &["a", "b!", "c!"]), ["> b!", "c!"]);
    }

    #[test]
    fn plans_know_they_are_stateful() {
        for (src, stateful) in [
            ("upper", false),
            ("where changed", true),
            ("map { acc_add(\"t\") }", true),
            ("if is_utf8 { upper } else { once }", true),
            ("-acc_add(\"t\")", false),
        ] {
            assert_eq!(Plan::new(&dsl::parse(src).unwrap()).unwrap().is_stateful(), stateful, "{src}");
        }
    }
}
