//! The variables pane: run-wide values for `$name`, like `bytebaker run -v name=value`.

use std::collections::BTreeMap;
use std::rc::Rc;

use bb_core::Value;
use leptos::prelude::*;

use crate::St;

const STORAGE_KEY: &str = "byte-baker.vars";

/// One row of the pane. `id` keeps rows stable while their text changes.
#[derive(Clone, Debug, PartialEq)]
pub struct VarRow {
    pub id: u64,
    pub name: String,
    pub value: String,
}

/// The rows as edited, in order.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Vars {
    pub rows: Vec<VarRow>,
    next_id: u64,
}

/// Same rule as `bytebaker run -v`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

impl Vars {
    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, String)>) -> Self {
        let mut v = Vars::default();
        for (name, value) in pairs {
            v.push(name, value);
        }
        v
    }

    pub fn push(&mut self, name: String, value: String) {
        self.rows.push(VarRow { id: self.next_id, name, value });
        self.next_id += 1;
    }

    fn row_mut(&mut self, id: u64) -> Option<&mut VarRow> {
        self.rows.iter_mut().find(|r| r.id == id)
    }

    /// Rows with a valid name, as (name, value).
    pub fn pairs(&self) -> Vec<(String, String)> {
        self.rows.iter().filter(|r| valid_name(&r.name)).map(|r| (r.name.clone(), r.value.clone())).collect()
    }

    /// The values the recipe sees. A later row with the same name wins, as
    /// with repeated `-v` flags.
    pub fn globals(&self) -> Option<Rc<BTreeMap<String, Value>>> {
        let pairs = self.pairs();
        (!pairs.is_empty()).then(|| Rc::new(pairs.into_iter().map(|(k, v)| (k, Value::Text(v))).collect()))
    }

    /// Why a row's name can't be used, if it can't.
    fn problem(&self, row: &VarRow) -> Option<&'static str> {
        if row.name.is_empty() {
            None
        } else if !valid_name(&row.name) {
            Some("Names may only contain letters, digits and _")
        } else if ["file", "name", "line", "index"].contains(&row.name.as_str()) {
            Some("A built-in variable: the recipe always sees the built-in value")
        } else if self.rows.iter().skip_while(|r| r.id != row.id).skip(1).any(|r| r.name == row.name) {
            Some("Overridden by a later row with the same name")
        } else {
            None
        }
    }

    /// `-v name=value` flags for the CLI.
    pub fn cli_flags(&self) -> String {
        self.pairs().iter().map(|(k, v)| format!(" -v {}", shell_quote(&format!("{k}={v}")))).collect()
    }

    pub fn load() -> Vars {
        crate::util::local_get(STORAGE_KEY)
            .and_then(|s| serde_json::from_str::<Vec<(String, String)>>(&s).ok())
            .map(Vars::from_pairs)
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let pairs: Vec<(&str, &str)> = self.rows.iter().map(|r| (r.name.as_str(), r.value.as_str())).collect();
        crate::util::local_set(STORAGE_KEY, &serde_json::to_string(&pairs).unwrap_or_default());
    }
}

/// Quote for a POSIX shell, only when needed.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "_-=.,/:@%+".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

#[component]
pub fn VarsPane(st: St) -> impl IntoView {
    // Variables the recipe reads that no row sets.
    let missing = Memo::new(move |_| {
        let set: Vec<String> = st.vars.with(|v| v.pairs().into_iter().map(|(k, _)| k).collect());
        st.recipe.with(|r| r.free_variables()).into_iter().filter(|n| !set.contains(n)).collect::<Vec<_>>()
    });
    let open = RwSignal::new(st.vars.with_untracked(|v| !v.rows.is_empty()) || !missing.get_untracked().is_empty());
    let add = move |name: String| {
        st.vars.update(|v| v.push(name, String::new()));
        open.set(true);
    };
    view! {
        <div class="pane vars-pane">
            <div class="pane-head">
                <button class="icon" title=move || if open.get() { "Collapse" } else { "Expand" }
                    on:click=move |_| open.update(|o| *o = !*o)>
                    {move || if open.get() { "▾" } else { "▸" }}
                </button>
                <h2 on:click=move |_| open.update(|o| *o = !*o) style="cursor:pointer">"Variables"</h2>
                <span class="meta">{move || {
                    let n = st.vars.with(|v| v.pairs().len());
                    let m = missing.get().len();
                    match (n, m) {
                        (0, 0) => "none".to_string(),
                        (n, 0) => format!("{n} set"),
                        (n, m) => format!("{n} set · {m} unset"),
                    }
                }}</span>
                <span class="spacer"></span>
                <button class="subtle" title="Add a variable (like bytebaker run -v name=value)"
                    on:click=move |_| add(String::new())>"+ Add"</button>
            </div>
            <Show when=move || open.get()>
                <div class="vars">
                    <For each=move || st.vars.with(|v| v.rows.iter().map(|r| r.id).collect::<Vec<_>>())
                        key=|id| *id
                        children=move |id| {
                            let get = move |f: fn(&VarRow) -> String| {
                                st.vars.with(|v| v.rows.iter().find(|r| r.id == id).map(f).unwrap_or_default())
                            };
                            let problem = move || st.vars.with(|v| v.rows.iter().find(|r| r.id == id).and_then(|r| v.problem(r)));
                            view! {
                                <div class="var-row">
                                    <span class="dollar">"$"</span>
                                    <input type="text" class="var-name" placeholder="name" spellcheck="false"
                                        class:invalid=move || problem().is_some()
                                        title=move || problem().unwrap_or("Variable name")
                                        prop:value=move || get(|r| r.name.clone())
                                        on:input=move |ev| {
                                            let s = event_target_value(&ev);
                                            st.vars.update(|v| if let Some(r) = v.row_mut(id) { r.name = s });
                                        } />
                                    <span class="eq">"="</span>
                                    <input type="text" class="var-value" placeholder="value" spellcheck="false"
                                        prop:value=move || get(|r| r.value.clone())
                                        on:input=move |ev| {
                                            let s = event_target_value(&ev);
                                            st.vars.update(|v| if let Some(r) = v.row_mut(id) { r.value = s });
                                        } />
                                    <button class="icon" title="Remove"
                                        on:click=move |_| st.vars.update(|v| v.rows.retain(|r| r.id != id))>"✕"</button>
                                </div>
                            }
                        } />
                    {move || {
                        let m = missing.get();
                        if m.is_empty() {
                            st.vars.with(|v| v.rows.is_empty()).then(|| view! {
                                <div class="hint">
                                    "Values for " <code>"$name"</code> " and " <code>"{$name}"</code>
                                    " in the recipe, like " <code>"bytebaker run -v name=value"</code>
                                    ". Built-ins: " <code>"$file $name $line $index"</code> "."
                                </div>
                            }.into_any())
                        } else {
                            Some(view! {
                                <div class="hint">
                                    "The recipe reads " {m.into_iter().map(|n| {
                                        let label = format!("${n}");
                                        view! {
                                            <button class="chip" title="Add this variable"
                                                on:click=move |_| add(n.clone())>{label}</button>
                                        }
                                    }).collect_view()} " but it isn't set."
                                </div>
                            }.into_any())
                        }
                    }}
                </div>
            </Show>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows() {
        let mut v =
            Vars::from_pairs([("a".into(), "1".into()), ("bad name".into(), "x".into()), ("a".into(), "2".into())]);
        v.push(String::new(), "ignored".into());
        assert_eq!(v.pairs(), [("a".to_string(), "1".to_string()), ("a".to_string(), "2".to_string())]);
        assert_eq!(v.globals().unwrap()["a"], Value::from("2"));
        assert!(v.problem(&v.rows[0]).unwrap().contains("Overridden"));
        assert!(v.problem(&v.rows[1]).unwrap().contains("letters"));
        assert_eq!(v.problem(&v.rows[2]), None);
        assert_eq!(v.problem(&v.rows[3]), None);
        assert_eq!(v.cli_flags(), " -v a=1 -v a=2");
        let v = Vars::from_pairs([("line".into(), "9".into())]);
        assert!(v.problem(&v.rows[0]).unwrap().contains("built-in"));
    }

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("x=1"), "x=1");
        assert_eq!(shell_quote("x=a b"), "'x=a b'");
        assert_eq!(shell_quote("x=it's"), r"'x=it'\''s'");
        assert_eq!(shell_quote(""), "''");
    }
}
