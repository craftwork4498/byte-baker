//! Per-step previews: the value after each top-level step of a run, shown
//! under its card; clicking one shows the full value in the Output pane.

use bb_core::Value;

use crate::util;

/// A short summary of one step's result.
#[derive(Clone, Debug, PartialEq)]
pub struct StepPreview {
    /// The value's type (`text[62]`), or `dropped`.
    pub what: String,
    /// The start of the value, on one line.
    pub snippet: String,
    pub ms: f64,
}

/// Collects previews during a traced run (see [`bb_core::run_traced`]).
pub struct Tracer {
    /// By top-level step index; `None` for steps that didn't run.
    pub steps: Vec<Option<StepPreview>>,
    /// The step whose full value the Output pane should show.
    selected: Option<usize>,
    pub picked: Option<(usize, Option<Value>)>,
    /// Added to the indexes reported by the run (for the steps after `collect`).
    offset: usize,
    last: f64,
}

impl Tracer {
    pub fn new(selected: Option<usize>) -> Tracer {
        Tracer { steps: Vec::new(), selected, picked: None, offset: 0, last: util::now_ms() }
    }

    /// Start timing a run whose step 0 is recipe step `offset`.
    pub fn start(&mut self, offset: usize) {
        self.offset = offset;
        self.last = util::now_ms();
    }

    /// Record step `i` of the current run.
    pub fn step(&mut self, i: usize, v: Option<&Value>) {
        let now = util::now_ms();
        let ms = now - self.last;
        self.last = now;
        self.record(i + self.offset, v, ms);
    }

    pub fn record(&mut self, i: usize, v: Option<&Value>, ms: f64) {
        let preview = match v {
            Some(v) => StepPreview { what: v.type_label(), snippet: snippet(v), ms },
            None => StepPreview { what: "dropped".into(), snippet: String::new(), ms },
        };
        if self.steps.len() <= i {
            self.steps.resize(i + 1, None);
        }
        self.steps[i] = Some(preview);
        if self.selected == Some(i) {
            self.picked = Some((i, v.cloned()));
        }
    }
}

const SNIPPET_CHARS: usize = 120;

/// The start of a value on one line: text as is (newlines shown as ⏎),
/// bytes that aren't UTF-8 as hex, lists and maps as JSON.
pub fn snippet(v: &Value) -> String {
    let text = match v {
        Value::Text(s) => s.clone(),
        Value::Bytes(b) => match std::str::from_utf8(&b[..b.len().min(SNIPPET_CHARS * 4)]) {
            Ok(s) => s.to_string(),
            Err(e) if e.valid_up_to() > 0 && e.error_len().is_none() => {
                // Cut off mid-character by the limit above.
                String::from_utf8_lossy(&b[..e.valid_up_to()]).into_owned()
            }
            Err(_) => b.iter().take(SNIPPET_CHARS / 3).map(|x| format!("{x:02x} ")).collect::<String>(),
        },
        other => other.render_json(false),
    };
    let mut out = String::new();
    for (n, c) in text.chars().enumerate() {
        if n == SNIPPET_CHARS {
            out.push('…');
            break;
        }
        match c {
            '\n' => out.push('⏎'),
            '\r' | '\t' => out.push(' '),
            c if c.is_control() => out.push('·'),
            c => out.push(c),
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::snippet;
    use bb_core::Value;

    #[test]
    fn snippets_fit_on_one_line() {
        assert_eq!(snippet(&Value::from("a\nb\tc")), "a⏎b c");
        assert_eq!(snippet(&Value::Bytes(vec![0xff, 0x00, 0x41])), "ff 00 41");
        assert_eq!(snippet(&Value::Bytes(b"hi\x01".to_vec())), "hi·");
        assert_eq!(snippet(&Value::List(vec![Value::Int(1), "x".into()])), r#"[1,"x"]"#);
        let long = snippet(&Value::from("é".repeat(500)));
        assert_eq!(long.chars().count(), 121);
        assert!(long.ends_with('…'));
    }
}
