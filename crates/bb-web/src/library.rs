//! Saved recipes: a named library in localStorage, with favourites and
//! export/import as a JSON bundle or `.bbk` files.

use bb_core::{Recipe, dsl};
use leptos::prelude::*;
use serde_json::{Value as Json, json};

use crate::{St, Tab, util, vars};

const LIBRARY_KEY: &str = "byte-baker.library";
const MAX_NAME: usize = 100;

/// One saved recipe. Names are unique within a library.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub name: String,
    /// The recipe in canonical DSL form (`dsl::print`).
    pub recipe: String,
    pub per_line: bool,
    pub vars: Vec<(String, String)>,
    pub favourite: bool,
    /// Milliseconds since the Unix epoch.
    pub updated: f64,
}

impl Saved {
    fn to_json(&self) -> Json {
        json!({
            "name": self.name,
            "recipe": self.recipe,
            "per_line": self.per_line,
            "vars": self.vars,
            "favourite": self.favourite,
            "updated": self.updated,
        })
    }

    /// Anything without a name or a recipe that parses is skipped.
    fn from_json(v: &Json) -> Option<Saved> {
        let name = clean_name(v.get("name")?.as_str()?).ok()?;
        let recipe = dsl::print(&dsl::parse(v.get("recipe")?.as_str()?).ok()?);
        let vars = v
            .get("vars")
            .and_then(|v| serde_json::from_value::<Vec<(String, String)>>(v.clone()).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|(k, _)| vars::valid_name(k))
            .collect();
        Some(Saved {
            name,
            recipe,
            per_line: v.get("per_line").and_then(Json::as_bool).unwrap_or(false),
            vars,
            favourite: v.get("favourite").and_then(Json::as_bool).unwrap_or(false),
            updated: v.get("updated").and_then(Json::as_f64).unwrap_or(0.0),
        })
    }

    /// The same recipe, settings and variables (name, favourite and time aside).
    pub fn same_content(&self, recipe: &str, per_line: bool, vars: &[(String, String)]) -> bool {
        self.recipe == recipe && self.per_line == per_line && self.vars == vars
    }

    /// A one-line summary: the steps' first lines, joined with `|`.
    pub fn summary(&self) -> String {
        let s = self
            .recipe
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#') && *l != "}")
            .collect::<Vec<_>>()
            .join(" | ");
        if s.chars().count() > 90 { format!("{}…", s.chars().take(89).collect::<String>()) } else { s }
    }

    /// The recipe as a runnable `.bbk` script.
    pub fn script(&self) -> String {
        let lines = if self.per_line { " --lines" } else { "" };
        let mut out = format!("#!/usr/bin/env -S bytebaker run{lines}\n");
        for (k, v) in &self.vars {
            out.push_str(&format!("# var {k}={v}\n"));
        }
        out.push_str(&self.recipe);
        out
    }

    pub fn file_name(&self) -> String {
        let stem: String =
            self.name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
        let stem = stem.trim_matches('-');
        format!("{}.bbk", if stem.is_empty() { "recipe" } else { stem })
    }
}

/// Trim a name and check it's usable.
pub fn clean_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        Err("Give the recipe a name".into())
    } else if name.chars().count() > MAX_NAME {
        Err(format!("Names can be at most {MAX_NAME} characters"))
    } else {
        Ok(name.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Library {
    pub items: Vec<Saved>,
}

impl Library {
    pub fn get(&self, name: &str) -> Option<&Saved> {
        self.items.iter().find(|s| s.name == name)
    }

    fn get_mut(&mut self, name: &str) -> Option<&mut Saved> {
        self.items.iter_mut().find(|s| s.name == name)
    }

    /// Favourites first, then by name (case-insensitive).
    pub fn sorted(&self) -> Vec<&Saved> {
        let mut v: Vec<&Saved> = self.items.iter().collect();
        v.sort_by_cached_key(|s| (!s.favourite, s.name.to_lowercase(), s.name.clone()));
        v
    }

    /// `base`, or `base (2)`, `base (3)`… if that's taken.
    pub fn unique_name(&self, base: &str) -> String {
        if self.get(base).is_none() {
            return base.to_string();
        }
        (2..).map(|n| format!("{base} ({n})")).find(|n| self.get(n).is_none()).expect("unbounded")
    }

    /// The saved recipe with exactly this content, if any.
    pub fn find_content(&self, recipe: &str, per_line: bool, vars: &[(String, String)]) -> Option<&Saved> {
        self.items.iter().find(|s| s.same_content(recipe, per_line, vars))
    }

    /// Save under `name`, replacing a recipe of that name (keeping its
    /// favourite mark). Returns whether one was replaced.
    pub fn save(
        &mut self,
        name: &str,
        recipe: &Recipe,
        per_line: bool,
        vars: Vec<(String, String)>,
        now: f64,
    ) -> Result<bool, String> {
        let name = clean_name(name)?;
        let recipe = dsl::print(recipe);
        if let Some(s) = self.get_mut(&name) {
            *s = Saved { name, recipe, per_line, vars, favourite: s.favourite, updated: now };
            return Ok(true);
        }
        self.items.push(Saved { name, recipe, per_line, vars, favourite: false, updated: now });
        Ok(false)
    }

    pub fn rename(&mut self, old: &str, new: &str) -> Result<(), String> {
        let new = clean_name(new)?;
        if new == old {
            return Ok(());
        }
        if self.get(&new).is_some() {
            return Err(format!("There is already a recipe called \u{201c}{new}\u{201d}"));
        }
        self.get_mut(old).ok_or("No such recipe")?.name = new;
        Ok(())
    }

    pub fn remove(&mut self, name: &str) {
        self.items.retain(|s| s.name != name);
    }

    pub fn toggle_favourite(&mut self, name: &str) {
        if let Some(s) = self.get_mut(name) {
            s.favourite = !s.favourite;
        }
    }

    /// Copy `name` as "name copy" (or "name copy (2)"…). Returns the new name.
    pub fn duplicate(&mut self, name: &str, now: f64) -> Option<String> {
        let src = self.get(name)?.clone();
        let new = self.unique_name(&format!("{} copy", src.name));
        self.items.push(Saved { name: new.clone(), favourite: false, updated: now, ..src });
        Some(new)
    }

    pub fn to_json(&self) -> String {
        json!({
            "byte-baker": "recipes",
            "version": 1,
            "recipes": self.items.iter().map(Saved::to_json).collect::<Vec<_>>(),
        })
        .to_string()
    }

    pub fn from_json(s: &str) -> Option<Library> {
        let v: Json = serde_json::from_str(s).ok()?;
        let mut lib = Library::default();
        for item in v.get("recipes")?.as_array()? {
            if let Some(saved) = Saved::from_json(item) {
                lib.add(saved);
            }
        }
        Some(lib)
    }

    /// Add `saved`, unless an identical one is already saved under that
    /// name; a different one with a taken name gets a new name. Returns
    /// whether it was added.
    fn add(&mut self, mut saved: Saved) -> bool {
        if let Some(have) = self.get(&saved.name) {
            if have.same_content(&saved.recipe, saved.per_line, &saved.vars) {
                return false;
            }
            saved.name = self.unique_name(&saved.name);
        }
        self.items.push(saved);
        true
    }

    /// Import an exported bundle or a `.bbk` script. Returns how many
    /// recipes were added.
    pub fn import(&mut self, file_name: &str, text: &str, now: f64) -> Result<usize, String> {
        if text.trim_start().starts_with('{') {
            let other = Library::from_json(text).ok_or("This isn't a Byte Baker recipe bundle")?;
            return Ok(other.items.into_iter().filter(|s| self.add(s.clone())).count());
        }
        let recipe = dsl::parse(text).map_err(|e| format!("{file_name}: {e}"))?;
        let args = dsl::shebang_args(text);
        let per_line = args.iter().any(|a| a == "--lines" || a == "-l");
        let vars = text
            .lines()
            .take_while(|l| l.starts_with('#'))
            .filter_map(|l| l.strip_prefix("# var ")?.split_once('='))
            .filter(|(k, _)| vars::valid_name(k))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let stem = file_name.rsplit_once('.').map_or(file_name, |(s, _)| s);
        let name = clean_name(stem).unwrap_or_else(|_| "Imported recipe".into());
        let saved = Saved { name, recipe: dsl::print(&recipe), per_line, vars, favourite: false, updated: now };
        Ok(usize::from(self.add(saved)))
    }

    pub fn load() -> Library {
        util::local_get(LIBRARY_KEY).and_then(|s| Library::from_json(&s)).unwrap_or_default()
    }

    fn store(&self) {
        util::local_set(LIBRARY_KEY, &self.to_json());
    }
}

fn now() -> f64 {
    js_sys::Date::now()
}

fn confirm(msg: &str) -> bool {
    web_sys::window().and_then(|w| w.confirm_with_message(msg).ok()).unwrap_or(false)
}

fn prompt(msg: &str, default: &str) -> Option<String> {
    web_sys::window().and_then(|w| w.prompt_with_message_and_default(msg, default).ok().flatten())
}

fn format_date(ms: f64) -> String {
    if ms <= 0.0 {
        return String::new();
    }
    let d = js_sys::Date::new(&ms.into());
    format!("{:04}-{:02}-{:02}", d.get_full_year(), d.get_month() + 1, d.get_date())
}

#[component]
pub fn LibraryPane(st: St) -> impl IntoView {
    let lib = RwSignal::new(Library::load());
    // Start with the current recipe's name, if it's saved.
    let name = RwSignal::new({
        let (r, p, v) = (
            st.recipe.with_untracked(dsl::print),
            st.per_line.get_untracked(),
            st.vars.with_untracked(vars::Vars::pairs),
        );
        lib.with_untracked(|l| l.find_content(&r, p, &v).map(|s| s.name.clone())).unwrap_or_default()
    });
    let message = RwSignal::new(None::<(bool, String)>);

    // Re-read storage before each change, so two open tabs don't undo each other.
    let change = move |f: &mut dyn FnMut(&mut Library) -> Result<String, String>| {
        let mut l = Library::load();
        let res = f(&mut l);
        if res.is_ok() {
            l.store();
        }
        lib.set(l);
        message.set(Some(match res {
            Ok(m) => (true, m),
            Err(e) => (false, e),
        }));
    };

    let current = move || (st.recipe.with(dsl::print), st.per_line.get(), st.vars.with(vars::Vars::pairs));
    let current_match = Memo::new(move |_| {
        let (r, p, v) = current();
        lib.with(|l| l.find_content(&r, p, &v).map(|s| s.name.clone()))
    });

    let save = move || {
        let n = name.get_untracked();
        change(&mut |l: &mut Library| {
            let replaced = l.save(
                &n,
                &st.recipe.get_untracked(),
                st.per_line.get_untracked(),
                st.vars.with_untracked(vars::Vars::pairs),
                now(),
            )?;
            let n = n.trim();
            Ok(if replaced { format!("Updated \u{201c}{n}\u{201d}") } else { format!("Saved \u{201c}{n}\u{201d}") })
        });
    };

    let load = move |s: Saved| {
        let (r, p, v) = current();
        let empty = st.recipe.with_untracked(|r| r.steps.is_empty());
        let saved_somewhere = lib.with_untracked(|l| l.find_content(&r, p, &v).is_some());
        if !empty && !saved_somewhere && !confirm("Replace the current recipe? It isn't saved in your library.") {
            return;
        }
        let Ok(recipe) = dsl::parse(&s.recipe) else { return };
        st.selected.set(None);
        st.recipe.set(recipe);
        st.per_line.set(s.per_line);
        st.vars.set(vars::Vars::from_pairs(s.vars.clone()));
        name.set(s.name.clone());
        message.set(None);
        st.tab.set(Tab::Recipe);
    };

    let import = move |ev: leptos::ev::Event| {
        let el: web_sys::HtmlInputElement = event_target(&ev);
        let Some(files) = el.files() else { return };
        let files: Vec<web_sys::File> = (0..files.length()).filter_map(|i| files.get(i)).collect();
        el.set_value("");
        leptos::task::spawn_local(async move {
            let mut texts = Vec::new();
            for f in files {
                let bytes = util::read_file(f.clone()).await.unwrap_or_default();
                texts.push((f.name(), String::from_utf8_lossy(&bytes).into_owned()));
            }
            change(&mut |l: &mut Library| {
                let mut added = 0;
                for (file, text) in &texts {
                    added += l.import(file, text, now())?;
                }
                Ok(match added {
                    0 => "Nothing new to import".to_string(),
                    1 => "Imported 1 recipe".to_string(),
                    n => format!("Imported {n} recipes"),
                })
            });
        });
    };

    let row = move |s: Saved| {
        let n = s.name.clone();
        let (n1, n2, n3, n4) = (n.clone(), n.clone(), n.clone(), n.clone());
        let s_load = s.clone();
        let s_dl = s.clone();
        let load_title = match format_date(s.updated) {
            d if d.is_empty() => "Load this recipe".to_string(),
            d => format!("Load this recipe (saved {d})"),
        };
        let is_current = move || current_match.get().as_deref() == Some(n.as_str());
        view! {
            <li class="saved" class:current=is_current>
                <button class="star" class:on=s.favourite
                    title=if s.favourite { "Remove from favourites" } else { "Add to favourites" }
                    on:click=move |_| change(&mut |l: &mut Library| { l.toggle_favourite(&n1); Ok(String::new()) })>
                    {if s.favourite { "★" } else { "☆" }}
                </button>
                <div class="saved-main" title=load_title on:click=move |_| load(s_load.clone())>
                    <div class="saved-name">
                        {s.name.clone()}
                        {s.per_line.then(|| view! { <span class="tag">"per line"</span> })}
                        {(!s.vars.is_empty()).then(|| view! { <span class="tag">{match s.vars.len() { 1 => "1 var".to_string(), n => format!("{n} vars") }}</span> })}
                    </div>
                    <div class="saved-sum">{s.summary()}</div>
                </div>
                <div class="saved-actions">
                    <button class="subtle" title="Rename" on:click=move |_| {
                        if let Some(new) = prompt("Rename recipe", &n2) {
                            let old = n2.clone();
                            change(&mut |l: &mut Library| { l.rename(&old, &new)?; Ok(format!("Renamed to \u{201c}{}\u{201d}", new.trim())) });
                        }
                    }>"Rename"</button>
                    <button class="subtle" title="Duplicate" on:click=move |_| {
                        change(&mut |l: &mut Library| l.duplicate(&n3, now()).map(|c| format!("Copied as \u{201c}{c}\u{201d}")).ok_or_else(|| "No such recipe".into()));
                    }>"Copy"</button>
                    <button class="subtle" title="Download as a .bbk script"
                        on:click=move |_| util::download(&s_dl.file_name(), s_dl.script().as_bytes(), "text/plain")>".bbk"</button>
                    <button class="subtle danger" title="Delete" on:click=move |_| {
                        if confirm(&format!("Delete \u{201c}{n4}\u{201d}?")) {
                            change(&mut |l: &mut Library| { l.remove(&n4); Ok(format!("Deleted \u{201c}{n4}\u{201d}")) });
                        }
                    }>"Delete"</button>
                </div>
            </li>
        }
    };

    view! {
        <div class="library">
            <div class="row save-row">
                <input type="text" placeholder="Name this recipe" prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))
                    on:keydown=move |ev: leptos::ev::KeyboardEvent| if ev.key() == "Enter" { save() } />
                <button on:click=move |_| save() disabled=move || name.with(|n| n.trim().is_empty())>
                    {move || if lib.with(|l| l.get(name.with(|n| n.trim().to_string()).as_str()).is_some()) { "Update" } else { "Save" }}
                </button>
            </div>
            <p class="hint">
                {move || match current_match.get() {
                    Some(n) => format!("The current recipe is saved as \u{201c}{n}\u{201d}."),
                    None => "The current recipe isn't saved yet.".to_string(),
                }}
            </p>
            {move || message.get().filter(|(_, m)| !m.is_empty()).map(|(ok, m)| view! {
                <div class:ok-text=ok class:err-text=!ok>{m}</div>
            })}
            {move || {
                let items: Vec<Saved> = lib.with(|l| l.sorted().into_iter().cloned().collect());
                if items.is_empty() {
                    view! { <p class="hint">"No saved recipes. Name the current one above to save it; saved recipes stay in this browser."</p> }.into_any()
                } else {
                    view! { <ul class="saved-list">{items.into_iter().map(row).collect_view()}</ul> }.into_any()
                }
            }}
            <div class="row">
                <button class="subtle" title="Download every saved recipe as one file"
                    disabled=move || lib.with(|l| l.items.is_empty())
                    on:click=move |_| util::download("byte-baker-recipes.json", lib.with_untracked(Library::to_json).as_bytes(), "application/json")>
                    "Export all"
                </button>
                <label class="button subtle" title="Add recipes from an exported file or .bbk scripts">
                    "Import…"
                    <input type="file" accept=".json,.bbk,.bb,text/plain,application/json" multiple style="display:none" on:change=import />
                </label>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(src: &str) -> Recipe {
        dsl::parse(src).unwrap()
    }

    fn lib_with(names: &[&str]) -> Library {
        let mut l = Library::default();
        for n in names {
            l.save(n, &recipe("trim"), false, vec![], 1.0).unwrap();
        }
        l
    }

    #[test]
    fn save_and_update_by_name() {
        let mut l = Library::default();
        assert_eq!(l.save("  dec  ", &recipe("from_base64"), true, vec![("k".into(), "v".into())], 1.0), Ok(false));
        let s = l.get("dec").unwrap();
        assert_eq!(s.recipe, "from_base64\n");
        assert!(s.per_line);
        l.toggle_favourite("dec");
        assert_eq!(l.save("dec", &recipe("from_hex"), false, vec![], 2.0), Ok(true));
        let s = l.get("dec").unwrap();
        assert_eq!((s.recipe.as_str(), s.per_line, s.favourite, s.updated), ("from_hex\n", false, true, 2.0));
        assert_eq!(l.items.len(), 1);
        assert!(l.save("   ", &recipe("trim"), false, vec![], 3.0).is_err());
        assert!(l.save(&"x".repeat(101), &recipe("trim"), false, vec![], 3.0).is_err());
    }

    #[test]
    fn sorted_puts_favourites_first() {
        let mut l = lib_with(&["beta", "Alpha", "gamma", "delta"]);
        l.toggle_favourite("gamma");
        let names: Vec<&str> = l.sorted().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["gamma", "Alpha", "beta", "delta"]);
    }

    #[test]
    fn rename_duplicate_and_remove() {
        let mut l = lib_with(&["a", "b"]);
        assert!(l.rename("a", "b").is_err());
        assert!(l.rename("a", " ").is_err());
        assert_eq!(l.rename("a", "a"), Ok(()));
        assert_eq!(l.rename("a", " c "), Ok(()));
        assert!(l.get("c").is_some() && l.get("a").is_none());
        assert_eq!(l.duplicate("c", 5.0).as_deref(), Some("c copy"));
        assert_eq!(l.duplicate("c", 5.0).as_deref(), Some("c copy (2)"));
        assert_eq!(l.duplicate("nope", 5.0), None);
        l.remove("c copy");
        let names: Vec<&str> = l.sorted().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["b", "c", "c copy (2)"]);
    }

    #[test]
    fn json_round_trips_and_skips_bad_entries() {
        let mut l = lib_with(&["one"]);
        l.save("two", &recipe("if is_utf8 { upper } else { to_hex }"), true, vec![("n".into(), "1".into())], 7.0)
            .unwrap();
        l.toggle_favourite("two");
        assert_eq!(Library::from_json(&l.to_json()), Some(l.clone()));

        let bad = r#"{"recipes":[{"name":"ok","recipe":"trim"},{"name":"","recipe":"trim"},{"name":"broken","recipe":"if {"},{"recipe":"trim"},
            {"name":"vars","recipe":"trim","vars":[["good","1"],["bad name","2"]]}]}"#;
        let got = Library::from_json(bad).unwrap();
        let names: Vec<&str> = got.items.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["ok", "vars"]);
        assert_eq!(got.get("vars").unwrap().vars, [("good".to_string(), "1".to_string())]);
        assert_eq!(Library::from_json("not json"), None);
    }

    #[test]
    fn import_merges_bundles() {
        let mut theirs = lib_with(&["shared", "new"]);
        theirs.save("clash", &recipe("upper"), false, vec![], 1.0).unwrap();
        let mut mine = lib_with(&["shared", "clash"]);
        assert_eq!(mine.import("x.json", &theirs.to_json(), 9.0), Ok(2));
        let names: Vec<&str> = mine.sorted().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["clash", "clash (2)", "new", "shared"]);
        assert_eq!(mine.get("clash (2)").unwrap().recipe, "upper\n");
        // Importing again adds nothing new.
        assert_eq!(mine.import("x.json", &theirs.to_json(), 9.0), Ok(1));
        assert!(mine.import("x.json", "{\"nope\":1}", 9.0).is_err());
    }

    #[test]
    fn scripts_export_and_import() {
        let mut l = Library::default();
        l.save("Find errors!", &recipe("upper"), true, vec![("host".into(), "a b".into())], 1.0).unwrap();
        let s = l.get("Find errors!").unwrap().clone();
        assert_eq!(s.file_name(), "Find-errors.bbk");
        let script = s.script();
        assert!(script.starts_with("#!/usr/bin/env -S bytebaker run --lines\n# var host=a b\n"), "{script}");

        let mut other = Library::default();
        assert_eq!(other.import("errors.bbk", &script, 2.0), Ok(1));
        let got = other.get("errors").unwrap();
        assert!(got.same_content(&s.recipe, true, &s.vars));
        assert!(other.import("bad.bbk", "if {", 2.0).unwrap_err().starts_with("bad.bbk: "));
        assert_eq!(other.import(".bbk", "trim", 2.0), Ok(1));
        assert!(other.get("Imported recipe").is_some());
    }

    #[test]
    fn summary_and_matching() {
        let mut l = Library::default();
        let src = "# comment\ntrim\nif is_utf8 {\n  upper\n} else {\n  to_hex\n}\n";
        l.save("s", &recipe(src), false, vec![], 1.0).unwrap();
        let s = l.get("s").unwrap();
        assert!(s.summary().starts_with("trim | if is_utf8 { | upper"), "{}", s.summary());
        let printed = dsl::print(&recipe(src));
        assert_eq!(l.find_content(&printed, false, &[]).map(|s| s.name.as_str()), Some("s"));
        assert!(l.find_content(&printed, true, &[]).is_none());
        let long = Saved { recipe: "trim\n".repeat(40), ..s.clone() };
        assert_eq!(long.summary().chars().count(), 90);
    }
}
