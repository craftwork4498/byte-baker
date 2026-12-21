//! Saved recipes: a named library in localStorage, with favourites and
//! export/import as a JSON bundle or `.bbk` files. The library itself is
//! `bb_core::library`, shared with the CLI.

use bb_core::dsl;
use bb_core::library::{Library, Saved};
use bb_core::share::Input;
use leptos::prelude::*;

use crate::{St, Tab, util, vars};

/// Bigger inputs aren't kept as examples: the library shares localStorage's
/// few MB with everything else.
const MAX_EXAMPLE: usize = 64 << 10;
const LIBRARY_KEY: &str = "byte-baker.library";

fn load() -> Library {
    util::local_get(LIBRARY_KEY).and_then(|s| Library::from_json(&s)).unwrap_or_default()
}

fn store(lib: &Library) {
    util::local_set(LIBRARY_KEY, &lib.to_json());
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
    let lib = RwSignal::new(load());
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
    // Never on by default: the input may be private, and `.bbk` downloads
    // and exports include it.
    let with_input = RwSignal::new(false);
    let can_keep_input =
        Memo::new(move |_| st.input.with(|i| matches!(i, Input::Text(t) if !t.is_empty() && t.len() <= MAX_EXAMPLE)));

    // Re-read storage before each change, so two open tabs don't undo each other.
    let change = move |f: &mut dyn FnMut(&mut Library) -> Result<String, String>| {
        let mut l = load();
        let res = f(&mut l);
        if res.is_ok() {
            store(&l);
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
        let example = match st.input.get_untracked() {
            Input::Text(t) if with_input.get_untracked() && can_keep_input.get_untracked() => Some(t),
            _ => None,
        };
        change(&mut |l: &mut Library| {
            let replaced = l.save(
                &n,
                &st.recipe.get_untracked(),
                st.per_line.get_untracked(),
                st.vars.with_untracked(vars::Vars::pairs),
                example.clone(),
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
        // Bring the example input too, unless that would replace the user's own.
        if let Some(example) = &s.input {
            let replaceable = st.input.with_untracked(|i| match i {
                Input::Text(t) => {
                    t.is_empty()
                        || t == crate::SAMPLE_INPUT
                        || lib.with_untracked(|l| l.items.iter().any(|s| s.input.as_ref() == Some(t)))
                }
                Input::File { .. } => false,
            });
            if replaceable {
                st.input.set(Input::Text(example.clone()));
            }
        }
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
        let example = s.input.clone();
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
                    {example.map(|e| view! {
                        <button class="subtle" title="Replace the input with this recipe's example"
                            on:click=move |_| st.input.set(Input::Text(e.clone()))>"Use example"</button>
                    })}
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
            <label class="hint" title=move || if can_keep_input.get() { "Keep the input with the recipe, in .bbk downloads and exports too" } else { "Only text inputs up to 64 KiB can be kept" }>
                <input type="checkbox" prop:checked=move || with_input.get() prop:disabled=move || !can_keep_input.get()
                    on:change=move |ev| with_input.set(event_target_checked(&ev)) />
                " save the input as its example"
            </label>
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
