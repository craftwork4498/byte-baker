//! The visual recipe editor: nested step cards with drag-and-drop.

use bb_core::ast::{IfBranch, Slot};
use bb_core::registry::{ArgKind, ArgSpec, Dflt, OpDef};
use bb_core::{Cond, Node, NodePath, Value, registry};
use leptos::prelude::*;

use crate::util::{escape_arg, unescape_arg};
use crate::{Drag, St};

pub fn recipe_view(st: St) -> impl IntoView {
    view! {
        <div class="recipe">
            // Rebuilt on `tree_rev`, not on every recipe change: typing in an
            // argument field mustn't replace the field (see `St::edit_live`).
            {move || {
                st.tree_rev.track();
                st.shown.with_value(|r| node_list(st, &r.steps, NodePath::root(), "Drag operations here to start a recipe"))
            }}
        </div>
    }
}

fn node_list(st: St, nodes: &[Node], list: NodePath, placeholder: &'static str) -> AnyView {
    let mut children: Vec<AnyView> = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        children.push(drop_zone(st, list.clone(), i, false, ""));
        children.push(card(st, n, list.idx(i)));
    }
    children.push(drop_zone(st, list.clone(), nodes.len(), nodes.is_empty(), placeholder));
    view! { <div class="node-list">{children}</div> }.into_any()
}

fn drop_zone(st: St, list: NodePath, idx: usize, empty: bool, placeholder: &'static str) -> AnyView {
    let key = (list.clone(), idx);
    let key2 = key.clone();
    view! {
        <div class="dz" class:empty=empty
            class:over=move || st.hover_zone.with(|h| h.as_ref() == Some(&key))
            on:dragover=move |ev: leptos::ev::DragEvent| {
                ev.prevent_default();
                ev.stop_propagation();
                if st.hover_zone.with_untracked(|h| h.as_ref() != Some(&key2)) {
                    st.hover_zone.set(Some(key2.clone()));
                }
            }
            on:drop={
                let list = list.clone();
                move |ev: leptos::ev::DragEvent| {
                    ev.prevent_default();
                    ev.stop_propagation();
                    st.drop_at(list.clone(), idx);
                }
            }
            // Tap to place what was picked up (touch screens).
            on:click=move |ev| {
                if st.drag.with_untracked(Option::is_some) {
                    ev.stop_propagation();
                    st.drop_at(list.clone(), idx);
                }
            }>
            {empty.then_some(placeholder)}
        </div>
    }
    .into_any()
}

fn card(st: St, node: &Node, path: NodePath) -> AnyView {
    let label = node.label().to_string();
    let def = match node {
        Node::Op(c) => registry().get(&c.op),
        _ => None,
    };
    let disabled = matches!(node, Node::Op(c) if c.disabled);
    let unknown = matches!(node, Node::Op(_)) && def.is_none();
    let is_note = matches!(node, Node::Comment { .. });
    // A comment is one line: `#` and its text in the card's head.
    let note = match node {
        Node::Comment { text, .. } => {
            let p = path.clone();
            Some(view! {
                <span class="name">"#"</span>
                <input type="text" class="note" prop:value=text.clone() placeholder="A note about the recipe"
                    on:input=move |ev| {
                        let v = event_target_value(&ev);
                        st.edit_live(|r| if let Some(Node::Comment { text, .. }) = r.node_mut(&p) { text.clone_from(&v); });
                    } />
            })
        }
        _ => None,
    };
    let is_control = !matches!(node, Node::Op(_)) && !is_note;
    let sig = def.map(|d| format!("{} → {}", d.input, d.output));
    let title = def.map(|d| d.description).unwrap_or("");

    let p_err = path.clone();
    let p_drag = path.clone();
    let p_del = path.clone();
    let p_dis = path.clone();
    let p_move = path.clone();

    let body = match node {
        Node::Op(c) => match def {
            Some(def) => op_args(st, def, &c.args, path.clone(), ""),
            None => view! { <div class="err-text">"unknown operation"</div> }.into_any(),
        },
        Node::If { branches, otherwise } => if_body(st, branches, otherwise, path.clone()),
        Node::Fork { branches } => fork_body(st, branches, path.clone()),
        Node::Map { body } => view! {
            <div class="slot">
                <div class="slot-label">"for each item"</div>
                {node_list(st, body, path.slot(Slot::Main), "steps applied to each item")}
            </div>
        }
        .into_any(),
        Node::Replace { call, body } => {
            let args = registry().get(&call.op).map(|def| op_args(st, def, &call.args, path.clone(), "with"));
            view! {
                {args}
                <div class="slot">
                    <div class="slot-label">"for each match"</div>
                    {node_list(st, body, path.slot(Slot::Main), "steps applied to each match")}
                </div>
            }
            .into_any()
        }
        Node::Filter { cond } => view! {
            <div class="slot">
                {cond_label(st, "keep items where", cond, path.clone(), 0)}
                <div class="cond">{node_list(st, &cond.steps, path.slot(Slot::Cond(0)), "condition steps (e.g. contains)")}</div>
            </div>
        }
        .into_any(),
        Node::Where { cond } => view! {
            <div class="slot">
                {cond_label(st, "keep the record if", cond, path.clone(), 0)}
                <div class="cond">{node_list(st, &cond.steps, path.slot(Slot::Cond(0)), "condition steps (e.g. contains)")}</div>
            </div>
        }
        .into_any(),
        Node::Skip => view! { <div class="args muted">"drops the record: no output"</div> }.into_any(),
        // Edited in the card's head (`note` below).
        Node::Comment { .. } => ().into_any(),
        Node::Try { body, catch } => view! {
            <div class="slot">
                {node_list(st, body, path.slot(Slot::Main), "steps to try")}
                <div class="slot-label">"on error (original value, $error set)"</div>
                {node_list(st, catch, path.slot(Slot::Alt), "fallback steps (empty = pass through)")}
            </div>
        }
        .into_any(),
    };

    view! {
        <div class="card" class:control=is_control class:note=is_note class:disabled=disabled class:unknown=unknown
            class:error=move || st.err_path().as_ref() == Some(&p_err)>
            // A comment's head holds its text field, so only the grip drags
            // (dragging in the field selects text).
            <div class="card-head" draggable=if is_note { "false" } else { "true" } title=title
                on:dragstart=move |ev: leptos::ev::DragEvent| {
                    ev.stop_propagation();
                    if let Some(dt) = ev.data_transfer() { let _ = dt.set_data("text/plain", "move"); }
                    st.drag.set(Some(Drag::Move(p_drag.clone())));
                }>
                <span class="grip" draggable=is_note.then_some("true")>"⠿"</span>
                {match note {
                    Some(note) => note.into_any(),
                    None => view! {
                        <span class="name">{label}</span>
                        {sig.map(|s| view! { <span class="sig">{s}</span> })}
                        <span class="spacer"></span>
                    }.into_any(),
                }}
                <button class="icon narrow-only" title="Move step"
                    on:click=move |_| st.pick_up(Drag::Move(p_move.clone()))>"↕"</button>
                {(!is_control && !is_note).then(|| view! {
                    <button class="icon" title=if disabled { "Enable step" } else { "Disable step" }
                        on:click=move |_| st.edit(|r| {
                            if let Some(Node::Op(c)) = r.node_mut(&p_dis) { c.disabled = !c.disabled; }
                        })>{if disabled { "○" } else { "●" }}</button>
                })}
                <button class="icon" title="Delete step"
                    on:click=move |_| st.edit(|r| { r.remove(&p_del); })>"✕"</button>
            </div>
            {body}
            {top_level_index(&path).filter(|_| !is_note).map(|i| step_preview(st, i))}
        </div>
    }
    .into_any()
}

/// The step's index if it's a top-level step (only those are previewed).
fn top_level_index(path: &NodePath) -> Option<usize> {
    match path.0.as_slice() {
        [bb_core::PathSeg::Idx(i)] => Some(*i),
        _ => None,
    }
}

/// The value after top-level step `i`: a one-line summary that, when
/// clicked, shows the whole value in the Output pane (click again to go
/// back to the final output).
fn step_preview(st: St, i: usize) -> impl IntoView {
    let preview = move || st.output.with(|o| o.as_ref().and_then(|o| o.steps.get(i).cloned().flatten()));
    let selected = move || st.selected.get() == Some(i);
    move || {
        st.show_previews.get().then(preview).flatten().map(|p| {
            let dropped = p.what == "dropped";
            view! {
                <div class="preview" class:selected=selected class:dropped=dropped
                    title=move || if selected() { "Showing this value in Output: click to show the final output" }
                        else { "Show the value after this step in Output" }
                    on:click=move |_| {
                        st.selected.update(|s| *s = if *s == Some(i) { None } else { Some(i) });
                        // On a phone the Output panel isn't beside the recipe: go to it.
                        if crate::is_narrow() && st.selected.get_untracked() == Some(i) {
                            st.mobile_view.set(crate::MobileView::Output);
                        }
                    }>
                    <span class="pv-what">{p.what}</span>
                    <span class="pv-ms">{format_ms(p.ms)}</span>
                    <span class="pv-snip">{p.snippet}</span>
                </div>
            }
        })
    }
}

fn format_ms(ms: f64) -> String {
    if ms < 0.1 {
        "<0.1 ms".into()
    } else if ms < 100.0 {
        format!("{ms:.1} ms")
    } else {
        format!("{ms:.0} ms")
    }
}

fn cond_label(st: St, text: &'static str, cond: &Cond, path: NodePath, branch: usize) -> AnyView {
    let negate = cond.negate;
    view! {
        <div class="slot-label">
            {text}
            <label class="not" title="Negate the condition">
                <input type="checkbox" prop:checked=negate
                    on:change=move |ev| {
                        let v = event_target_checked(&ev);
                        st.edit(|r| match r.node_mut(&path) {
                            Some(Node::If { branches, .. }) => {
                                if let Some(b) = branches.get_mut(branch) { b.cond.negate = v; }
                            }
                            Some(Node::Filter { cond } | Node::Where { cond }) => cond.negate = v,
                            _ => {}
                        });
                    } />
                "not"
            </label>
        </div>
    }
    .into_any()
}

fn if_body(st: St, branches: &[IfBranch], otherwise: &[Node], path: NodePath) -> AnyView {
    let mut parts: Vec<AnyView> = Vec::new();
    for (i, b) in branches.iter().enumerate() {
        let p_rm = path.clone();
        parts.push(view! {
            <div class="slot">
                <div class="slot-row">
                    {cond_label(st, if i == 0 { "if" } else { "elif" }, &b.cond, path.clone(), i)}
                    {(i > 0).then(|| view! {
                        <button class="icon" title="Remove this elif"
                            on:click=move |_| st.edit(|r| {
                                if let Some(Node::If { branches, .. }) = r.node_mut(&p_rm) { branches.remove(i); }
                            })>"✕"</button>
                    })}
                </div>
                <div class="cond">{node_list(st, &b.cond.steps, path.slot(Slot::Cond(i)), "condition steps (e.g. is_utf8)")}</div>
                <div class="slot-label">"then"</div>
                {node_list(st, &b.body, path.slot(Slot::Branch(i)), "steps when true")}
            </div>
        }
        .into_any());
    }
    let p_add = path.clone();
    parts.push(
        view! {
            <button class="add" on:click=move |_| st.edit(|r| {
                if let Some(Node::If { branches, .. }) = r.node_mut(&p_add) {
                    branches.push(IfBranch { cond: Cond::default(), body: vec![] });
                }
            })>"+ elif"</button>
            <div class="slot">
                <div class="slot-label">"else"</div>
                {node_list(st, otherwise, path.slot(Slot::Alt), "steps otherwise (empty = pass through)")}
            </div>
        }
        .into_any(),
    );
    parts.into_any()
}

fn fork_body(st: St, branches: &[Vec<Node>], path: NodePath) -> AnyView {
    let mut parts: Vec<AnyView> = Vec::new();
    for (i, b) in branches.iter().enumerate() {
        let p_rm = path.clone();
        parts.push(
            view! {
                <div class="slot branch">
                    <div class="slot-row">
                        <div class="slot-label">{format!("branch {i}")}</div>
                        <button class="icon" title="Remove branch"
                            on:click=move |_| st.edit(|r| {
                                if let Some(Node::Fork { branches }) = r.node_mut(&p_rm) { branches.remove(i); }
                            })>"✕"</button>
                    </div>
                    {node_list(st, b, path.slot(Slot::Branch(i)), "steps (empty = copy of input)")}
                </div>
            }
            .into_any(),
        );
    }
    let p_add = path.clone();
    parts.push(
        view! {
            <button class="add" on:click=move |_| st.edit(|r| {
                if let Some(Node::Fork { branches }) = r.node_mut(&p_add) { branches.push(vec![]); }
            })>"+ branch"</button>
        }
        .into_any(),
    );
    parts.into_any()
}

/// Set (or, with None or the default, remove) an argument. The editor
/// already shows the new value, so this doesn't rebuild it.
fn set_arg(st: St, path: &NodePath, def: &'static OpDef, name: &'static str, v: Option<Value>) {
    st.edit_live(|r| {
        if let Some(c) = r.node_mut(path).and_then(Node::call_mut) {
            match &v {
                Some(v) if !def.is_default(name, v) => {
                    c.args.insert(name.to_string(), v.clone());
                }
                _ => {
                    c.args.remove(name);
                }
            }
        }
    });
}

/// Editors for an op's arguments, except the one called `hide`.
fn op_args(
    st: St,
    def: &'static OpDef,
    args: &std::collections::BTreeMap<String, Value>,
    path: NodePath,
    hide: &str,
) -> AnyView {
    if def.args.is_empty() {
        return ().into_any();
    }
    let rows: Vec<AnyView> = def
        .args
        .iter()
        .filter(|spec| spec.name != hide)
        .map(|spec| {
            let cur = args.get(spec.name).cloned().or_else(|| spec.default.to_value()).unwrap_or(Value::Null);
            // Reactive: typing doesn't rebuild the card (see `St::edit_live`).
            let needed = spec.default == Dflt::Required;
            let p = path.clone();
            let name = spec.name;
            let required = move || {
                needed
                    && !st.recipe.with(|r| r.node(&p).and_then(Node::call).is_some_and(|c| c.args.contains_key(name)))
            };
            view! {
                <label class="arg" class:required=required title=spec.help>
                    <span class="arg-name">{spec.name}</span>
                    {arg_editor(st, def, spec, cur, path.clone())}
                </label>
            }
            .into_any()
        })
        .collect();
    view! { <div class="args">{rows}</div> }.into_any()
}

fn arg_editor(st: St, def: &'static OpDef, spec: &'static ArgSpec, cur: Value, path: NodePath) -> AnyView {
    let name = spec.name;
    match spec.kind {
        ArgKind::Bool => view! {
            <input type="checkbox" prop:checked=cur.truthy()
                on:change=move |ev| set_arg(st, &path, def, name, Some(Value::Bool(event_target_checked(&ev)))) />
        }
        .into_any(),
        ArgKind::Choice(choices) => {
            let cur = cur.into_text().unwrap_or_default();
            view! {
                <select on:change=move |ev| set_arg(st, &path, def, name, Some(Value::Text(event_target_value(&ev))))>
                    {choices.iter().map(|c| view! {
                        <option value=*c selected=*c == cur>{*c}</option>
                    }).collect_view()}
                </select>
            }
            .into_any()
        }
        ArgKind::Int | ArgKind::Float => {
            let shown = match &cur {
                Value::Null => String::new(),
                v => v.clone().into_text().unwrap_or_default(),
            };
            let int = matches!(spec.kind, ArgKind::Int);
            view! {
                <input type="number" step=if int { "1" } else { "any" } prop:value=shown
                    on:input=move |ev| {
                        let s = event_target_value(&ev);
                        let v = if int { s.trim().parse::<i64>().ok().map(Value::Int) }
                                else { s.trim().parse::<f64>().ok().map(Value::Float) };
                        set_arg(st, &path, def, name, v);
                    } />
            }
            .into_any()
        }
        ArgKind::Text => {
            let shown = match &cur {
                Value::Null => String::new(),
                v => v.clone().into_text().unwrap_or_default(),
            };
            let nullable = spec.default == Dflt::Null;
            let commit = move |s: String, multiline: bool| {
                let s = if multiline { s } else { unescape_arg(&s) };
                let v = if nullable && s.is_empty() { None } else { Some(Value::Text(s)) };
                set_arg(st, &path, def, name, v);
            };
            if matches!(name, "headers" | "body_text") {
                view! {
                    <textarea rows="2" prop:value=shown
                        on:input=move |ev| commit(event_target_value(&ev), true)></textarea>
                }
                .into_any()
            } else {
                view! {
                    <input type="text" prop:value=escape_arg(&shown) placeholder=spec.help
                        on:input=move |ev| commit(event_target_value(&ev), false) />
                }
                .into_any()
            }
        }
    }
}
