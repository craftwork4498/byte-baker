//! Input, output and script panes.

use bb_core::{Node, NodePath, Value, dsl};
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
                {move || st.restore.with(|r| r.as_ref().map(|last| {
                    let label = format!("Restore last input ({})", human_size(last.size()));
                    view! {
                        <button class="subtle" title="Bring back the input you last used, in this or another tab"
                            on:click=move |_| if let Some(last) = st.restore.get_untracked() { st.input.set(last) }>
                            {label}
                        </button>
                    }
                }))}
                <label class="toggle" title="Run the recipe once per line, like bytebaker run --lines ($line is set)">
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
    /// As `bytebaker run` prints it (lists one item per line), maps pretty-printed.
    Auto,
    Json,
    Hex,
}

/// Network steps in a recipe that came from a link (or another tab) wait
/// until the user allows them.
fn network_notice(st: St) -> impl IntoView {
    move || {
        if st.allow_net.get() {
            return None;
        }
        let ops = st.recipe.with(crate::network_ops);
        (!ops.is_empty()).then(|| {
            view! {
                <div class="notice">
                    <span>
                        "This recipe makes network requests (" <code>{ops.join(", ")}</code>
                        "). They're off until you allow them, because a recipe from a link could send your input elsewhere."
                    </span>
                    <button on:click=move |_| st.allow_net.set(true)>"Allow network"</button>
                </div>
            }
        })
    }
}

/// The value the Output pane shows: the selected step's, or the final one.
fn current_value(st: St) -> Option<Value> {
    st.output.with_untracked(|o| {
        let o = o.as_ref()?;
        match picked(st, o) {
            Some(v) => v.clone(),
            None => o.result.clone().ok().flatten(),
        }
    })
}

/// The selected step's value, if a step is selected and it ran.
fn picked(st: St, o: &crate::Output) -> Option<&Option<Value>> {
    let sel = st.selected.get_untracked()?;
    o.picked.as_ref().filter(|(i, _)| *i == sel).map(|(_, v)| v)
}

/// The value the Output pane shows, by reference.
fn shown(st: St, o: &crate::Output) -> Option<&Value> {
    match picked(st, o) {
        Some(v) => v.as_ref(),
        None => o.result.as_ref().ok().and_then(Option::as_ref),
    }
}

/// Add suggested steps after the selected one (and select the last, so the
/// suggestions follow on from it), or at the end of the recipe.
fn add_steps(st: St, nodes: Vec<Node>) {
    let n = nodes.len();
    match st.selected.get_untracked() {
        Some(i) => {
            st.edit(|r| {
                for (k, node) in nodes.into_iter().enumerate() {
                    r.insert(&NodePath::root(), i + 1 + k, node);
                }
            });
            st.selected.set(Some(i + n));
        }
        None => st.edit(|r| r.steps.extend(nodes)),
    }
}

/// "Looks like: from_base64 → gunzip 92%": likely decodings of the shown
/// value, single steps or chains of them (see `bb_core::magic`).
fn suggestions(st: St) -> impl IntoView {
    let chains = Memo::new(move |_| {
        st.selected.track();
        st.output
            .with(|o| o.as_ref().and_then(|o| shown(st, o)).map(|v| bb_core::magic(v, 3)).unwrap_or_default())
            .into_iter()
            .take(5)
            .collect::<Vec<_>>()
    });
    move || {
        let cs = chains.get();
        (!cs.is_empty()).then(|| {
            view! {
                <div class="suggest">
                    <span class="suggest-label"
                        title="Decodings that fit this value, most likely first: single steps or chains. Click one to add its steps.">
                        "Looks like:"
                    </span>
                    {cs
                        .into_iter()
                        .map(|c| {
                            let nodes: Vec<Node> = c.steps.iter().map(|g| g.node()).collect();
                            let pct = format!("{:.0}%", c.score * 100.0);
                            let label = c.steps.iter().map(|g| g.step()).collect::<Vec<_>>().join(" → ");
                            let reasons = c.steps.iter().map(|g| format!("• {}: {}", g.step(), g.reason)).collect::<Vec<_>>().join("\n");
                            let title = format!("Add {} ({pct} likely)\n{reasons}", c.script());
                            view! {
                                <button class="suggest-chip" title=title on:click=move |_| add_steps(st, nodes.clone())>
                                    {label}
                                    <span class="pct">{pct.clone()}</span>
                                </button>
                            }
                        })
                        .collect_view()}
                </div>
            }
        })
    }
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
                {move || st.selected.get().map(|i| {
                    let name = st.recipe.with(|r| r.steps.get(i).map(|n| n.label().to_string())).unwrap_or_default();
                    view! {
                        <span class="chip step-chip" title="Showing the value after this step">
                            {format!("step {} · {name}", i + 1)}
                            <button class="icon" title="Show the final output"
                                on:click=move |_| st.selected.set(None)>"✕"</button>
                        </span>
                    }
                })}
                <span class="meta">{move || {
                    let running = st.running.get();
                    st.selected.track();
                    st.output.with(|o| match o {
                        None => String::new(),
                        Some(o) if picked(st, o).is_some() => {
                            let at = st.selected.get_untracked().and_then(|i| o.steps.get(i).cloned().flatten());
                            let line = if o.lines.is_some() { "line 1 · " } else { "" };
                            match at {
                                Some(p) => format!("{line}{} · {:.1} ms{}", p.what, p.ms, if running { " · running…" } else { "" }),
                                None => String::new(),
                            }
                        }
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
                    <option value="auto" title="As bytebaker run prints it">"text"</option>
                    <option value="json">"json"</option>
                    <option value="hex">"hexdump"</option>
                </select>
                <button class="subtle" on:click=copy>"Copy"</button>
                <button class="subtle" on:click=download>"Save"</button>
            </div>
            {network_notice(st)}
            {suggestions(st)}
            {move || {
                let m = mode.get();
                st.selected.track();
                st.output.with(|o| match o {
                    None => view! { <pre class="io muted">"…"</pre> }.into_any(),
                    Some(o) if let Some(v) = picked(st, o) => match v {
                        Some(v) => view! { <pre class="io">{render(v, m)}</pre> }.into_any(),
                        None => view! { <pre class="io muted">"(the record was dropped at this step)"</pre> }.into_any(),
                    },
                    Some(o) if st.selected.get_untracked().is_some() && o.result.is_err() => {
                        // The selected step wasn't reached: show why.
                        let e = o.result.as_ref().unwrap_err();
                        view! {
                            <pre class="io err-text">{format!("Not reached: step `{}` at {} failed first:\n\n{}", e.op, e.path, e.error)}</pre>
                        }.into_any()
                    }
                    Some(o) => match &o.result {
                        Err(e) => {
                            let at = o.lines.and_then(|l| l.2).map(|l| format!(" on line {l}")).unwrap_or_default();
                            view! {
                                <pre class="io err-text">{format!("Step `{}` at {} failed{at}:\n\n{}", e.op, e.path, e.error)}</pre>
                            }.into_any()
                        }
                        Ok(None) => view! {
                            <pre class="io muted">"(record dropped by where/skip: bytebaker run prints nothing for it)"</pre>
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

/// What `bytebaker run` would print, except maps and scalars are pretty-printed JSON.
pub(crate) fn render_auto(v: &Value) -> Vec<u8> {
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
    let script_file = move || format!("#!/usr/bin/env -S bytebaker run\n{}", text.get_untracked());
    view! {
        <div class="script">
            <p class="hint">
                "This is the recipe as a " <code>".bbk"</code> " script. Edit it and press Apply, or save it and run it locally:"
            </p>
            <pre class="cmd">{move || {
                let v = st.vars.with(crate::vars::Vars::cli_flags);
                if st.per_line.get() {
                    format!("bytebaker run recipe.bbk{v} --lines input.txt more.txt\ncat input.txt | bytebaker run recipe.bbk{v} --lines\nbytebaker run recipe.bbk{v} -i --lines *.txt      # edit files in place")
                } else {
                    format!("bytebaker run recipe.bbk{v} input.bin\nbytebaker run recipe.bbk{v} *.bin --jsonl\ncat data | bytebaker run recipe.bbk{v}")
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
                <button class="subtle" on:click=move |_| util::download("recipe.bbk", script_file().as_bytes(), "text/plain")>
                    "Download recipe.bbk"
                </button>
                <button class="subtle" on:click=move |_| { st.tab.set(Tab::Recipe); }>"Back to editor"</button>
            </div>
        </div>
    }
}
