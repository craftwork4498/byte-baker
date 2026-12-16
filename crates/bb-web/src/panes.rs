//! Input, output and script panes.

use bb_core::{Value, dsl};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::util::{self, hexdump, human_size};
use crate::{Input, St, Tab};

const DISPLAY_LIMIT: usize = 512 * 1024;

#[component]
pub fn InputPane(st: St) -> impl IntoView {
    let over = RwSignal::new(false);
    let load = move |file: web_sys::File| {
        spawn_local(async move {
            let name = file.name();
            if let Ok(bytes) = util::read_file(file).await {
                st.input.set(Input::File { name, bytes });
            }
        });
    };
    view! {
        <div class="pane input-pane" class:over=move || over.get()
            on:dragover=move |ev: leptos::ev::DragEvent| {
                // Only react to files, not recipe steps.
                if st.drag.with_untracked(Option::is_none) { ev.prevent_default(); over.set(true); }
            }
            on:dragleave=move |_| over.set(false)
            on:drop=move |ev: leptos::ev::DragEvent| {
                over.set(false);
                if let Some(f) = ev.data_transfer().and_then(|dt| dt.files()).and_then(|fl| fl.get(0)) {
                    ev.prevent_default();
                    load(f);
                }
            }>
            <div class="pane-head">
                <h2>"Input"</h2>
                <span class="meta">{move || st.input.with(|i| match i {
                    Input::Text(s) => format!("text · {}", human_size(s.len())),
                    Input::File { name, bytes } => format!("{name} · {}", human_size(bytes.len())),
                })}</span>
                <span class="spacer"></span>
                <label class="toggle" title="Run the recipe once per line, like bb run --lines ($line is set)">
                    <input type="checkbox" prop:checked=move || st.per_line.get()
                        on:change=move |ev| st.per_line.set(event_target_checked(&ev)) />
                    " per line"
                </label>
                <label class="button subtle">
                    "Open file"
                    <input type="file" style="display:none" on:change=move |ev| {
                        let input: web_sys::HtmlInputElement = event_target(&ev);
                        if let Some(f) = input.files().and_then(|fl| fl.get(0)) { load(f); }
                    } />
                </label>
                <button class="subtle" on:click=move |_| st.input.set(Input::Text(String::new()))>"Clear"</button>
            </div>
            {move || match st.input.get() {
                Input::Text(s) => view! {
                    <textarea class="io" spellcheck="false" placeholder="Type or paste input, or drop a file here"
                        prop:value=s
                        on:input=move |ev| st.input.set(Input::Text(event_target_value(&ev)))></textarea>
                }.into_any(),
                Input::File { bytes, .. } => view! {
                    <pre class="io">{hexdump(&bytes, 4096)}</pre>
                }.into_any(),
            }}
        </div>
    }
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    /// As `bb run` prints it (lists one item per line), maps pretty-printed.
    Auto,
    Json,
    Hex,
}

/// The current successful output value, if any.
fn current_value(st: St) -> Option<Value> {
    st.output.with_untracked(|o| o.as_ref().and_then(|o| o.result.clone().ok().flatten()))
}

#[component]
pub fn OutputPane(st: St) -> impl IntoView {
    let mode = RwSignal::new(View::Auto);
    let download = move |_| {
        if let Some(v) = current_value(st) {
            let ext = match v {
                Value::Bytes(_) => "bin",
                Value::Text(_) => "txt",
                _ => "json",
            };
            util::download(&format!("output.{ext}"), &render_auto(&v), "application/octet-stream");
        }
    };
    let copy = move |_| {
        if let Some(v) = current_value(st) {
            util::copy_to_clipboard(&String::from_utf8_lossy(&render_auto(&v)));
        }
    };
    view! {
        <div class="pane output-pane">
            <div class="pane-head">
                <h2>"Output"</h2>
                <span class="meta">{move || {
                    let running = st.running.get();
                    st.output.with(|o| match o {
                        None => String::new(),
                        Some(o) => {
                            let what = match (&o.result, o.lines) {
                                (_, Some((kept, total, _))) => format!("{kept} of {total} lines kept"),
                                (Ok(Some(v)), None) => v.type_label(),
                                (Ok(None), None) => "dropped".into(),
                                (Err(_), None) => "error".into(),
                            };
                            format!("{what} · {:.1} ms{}", o.ms, if running { " · running…" } else { "" })
                        }
                    })
                }}</span>
                <span class="spacer"></span>
                <select on:change=move |ev| mode.set(match event_target_value(&ev).as_str() {
                    "hex" => View::Hex,
                    "json" => View::Json,
                    _ => View::Auto,
                })>
                    <option value="auto" title="As bb run prints it">"text"</option>
                    <option value="json">"json"</option>
                    <option value="hex">"hexdump"</option>
                </select>
                <button class="subtle" on:click=copy>"Copy"</button>
                <button class="subtle" on:click=download>"Save"</button>
            </div>
            {move || {
                let m = mode.get();
                st.output.with(|o| match o {
                    None => view! { <pre class="io muted">"…"</pre> }.into_any(),
                    Some(o) => match &o.result {
                        Err(e) => {
                            let at = o.lines.and_then(|l| l.2).map(|l| format!(" on line {l}")).unwrap_or_default();
                            view! {
                                <pre class="io err-text">{format!("Step `{}` at {} failed{at}:\n\n{}", e.op, e.path, e.error)}</pre>
                            }.into_any()
                        }
                        Ok(None) => view! {
                            <pre class="io muted">"(record dropped by where/skip: bb run prints nothing for it)"</pre>
                        }.into_any(),
                        Ok(Some(v)) => view! { <pre class="io">{render(v, m)}</pre> }.into_any(),
                    },
                })
            }}
        </div>
    }
}

fn render(v: &Value, mode: View) -> String {
    let truncate = |mut s: String| {
        if s.len() > DISPLAY_LIMIT {
            let mut cut = DISPLAY_LIMIT;
            while !s.is_char_boundary(cut) {
                cut -= 1;
            }
            s.truncate(cut);
            s.push_str("\n… (truncated; use Save for the full output)");
        }
        s
    };
    match mode {
        View::Hex => hexdump(&render_auto(v), DISPLAY_LIMIT / 4),
        View::Json => truncate(v.render_json(true)),
        View::Auto => {
            let b = render_auto(v);
            match String::from_utf8(b) {
                Ok(s) => truncate(s),
                Err(e) => hexdump(e.as_bytes(), DISPLAY_LIMIT / 4),
            }
        }
    }
}

/// What `bb run` would print, except maps and scalars are pretty-printed JSON.
fn render_auto(v: &Value) -> Vec<u8> {
    match v {
        Value::List(_) | Value::Text(_) | Value::Bytes(_) => v.render_record(b"\n"),
        other => other.render_json(true).into_bytes(),
    }
}

#[component]
pub fn ScriptPane(st: St) -> impl IntoView {
    let text = RwSignal::new(st.recipe.with_untracked(dsl::print));
    let error = RwSignal::new(None::<String>);
    let dirty = RwSignal::new(false);
    let apply = move || match dsl::parse(&text.get_untracked()) {
        Ok(r) => {
            st.recipe.set(r);
            text.set(st.recipe.with_untracked(dsl::print));
            error.set(None);
            dirty.set(false);
        }
        Err(d) => error.set(Some(d.to_string())),
    };
    let script_file = move || format!("#!/usr/bin/env -S bb run\n{}", text.get_untracked());
    view! {
        <div class="script">
            <p class="hint">
                "This is the recipe as a " <code>".bb"</code> " script. Edit it and press Apply, or save it and run it locally:"
            </p>
            <pre class="cmd">{move || {
                let v = st.vars.with(crate::vars::Vars::cli_flags);
                if st.per_line.get() {
                    format!("bb run recipe.bb{v} --lines input.txt more.txt\ncat input.txt | bb run recipe.bb{v} --lines\nbb run recipe.bb{v} -i --lines *.txt      # edit files in place")
                } else {
                    format!("bb run recipe.bb{v} input.bin\nbb run recipe.bb{v} *.bin --jsonl\ncat data | bb run recipe.bb{v}")
                }
            }}</pre>
            <textarea class="code" spellcheck="false" prop:value=move || text.get()
                on:input=move |ev| { text.set(event_target_value(&ev)); dirty.set(true); }
                on:keydown=move |ev: leptos::ev::KeyboardEvent| {
                    if ev.key() == "Enter" && (ev.ctrl_key() || ev.meta_key()) { ev.prevent_default(); apply(); }
                }></textarea>
            {move || error.get().map(|e| view! { <div class="err-text">{e}</div> })}
            <div class="row">
                <button on:click=move |_| apply() disabled=move || !dirty.get()>"Apply (Ctrl+Enter)"</button>
                <button class="subtle" on:click=move |_| util::copy_to_clipboard(&text.get_untracked())>"Copy"</button>
                <button class="subtle" on:click=move |_| util::download("recipe.bb", script_file().as_bytes(), "text/plain")>
                    "Download recipe.bb"
                </button>
                <button class="subtle" on:click=move |_| { st.tab.set(Tab::Recipe); }>"Back to editor"</button>
            </div>
        </div>
    }
}
