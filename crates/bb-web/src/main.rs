//! Byte Baker web UI.

mod library;
mod panes;
mod preview;
mod recipe;
mod share;
mod util;
mod vars;

use std::time::Duration;

use bb_core::registry::{OpDef, Runner};
use bb_core::share::Input;
use bb_core::{Category, ExecError, Node, NodePath, Recipe, Value, dsl, registry, search_matches};

use leptos::prelude::*;
use leptos::task::spawn_local;

const STORAGE_KEY: &str = "byte-baker.recipe";
/// The last input used in any tab (localStorage), offered with a button but
/// never restored by itself: a link's recipe mustn't get to run on it.
const INPUT_KEY: &str = "byte-baker.input";
/// This tab's own recipe, input and network setting (sessionStorage).
const TAB_RECIPE_KEY: &str = "byte-baker.tab.recipe";
const TAB_INPUT_KEY: &str = "byte-baker.tab.input";
const TAB_NET_KEY: &str = "byte-baker.tab.net";
const PREVIEWS_KEY: &str = "byte-baker.previews";
/// Larger inputs aren't saved: localStorage holds about 5 MB per site.
const MAX_SAVED_INPUT: usize = 1 << 20;
const SAMPLE_INPUT: &str = "eyJoZWxsbyI6ICJ3b3JsZCIsICJuIjogWzEsIDIsIDNdfQ==";

const SAMPLE: &str = r#"# Sample: decode base64, then pretty-print JSON or hexdump binary
trim
from_base64
if is_utf8 {
  try {
    json_parse
    json_stringify(pretty=true)
  }
} else {
  to_hex(delimiter=" ")
}
"#;

/// What is being dragged.
#[derive(Clone, Debug, PartialEq)]
pub enum Drag {
    New(Node),
    Move(NodePath),
}

/// An input's saved form for localStorage; `None` when it's too big to keep.
fn input_to_saved(input: &Input) -> Option<String> {
    (input.size() <= MAX_SAVED_INPUT).then(|| input.to_json().to_string())
}

fn input_from_saved(s: &str) -> Option<Input> {
    Input::from_json(&serde_json::from_str(s).ok()?)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// `Ok(None)`: the record was dropped by `where`/`skip`.
    pub result: Result<Option<Value>, ExecError>,
    /// In per-line mode: (records kept, records total, failing line).
    pub lines: Option<(usize, usize, Option<usize>)>,
    pub ms: f64,
    /// Previews of the top-level steps' results (line 1 in per-line mode).
    pub steps: Vec<Option<preview::StepPreview>>,
    /// The full value after the selected step, if it ran.
    pub picked: Option<(usize, Option<Value>)>,
}

/// On a phone-sized screen one panel shows at a time, picked from the
/// bottom bar (the CSS hides the others; wider screens show all of them).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MobileView {
    Ops,
    Recipe,
    Input,
    Output,
}

impl MobileView {
    fn as_str(self) -> &'static str {
        match self {
            MobileView::Ops => "ops",
            MobileView::Recipe => "recipe",
            MobileView::Input => "input",
            MobileView::Output => "output",
        }
    }
}

/// The width below which the layout is the one-panel phone layout. Keep in
/// step with the `@media` rule in style.css.
const NARROW: &str = "(max-width: 760px)";

pub fn is_narrow() -> bool {
    window().match_media(NARROW).ok().flatten().is_some_and(|m| m.matches())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Recipe,
    Script,
    Saved,
}

/// Shared UI state. All fields are arena signals, so this is `Copy`.
#[derive(Clone, Copy)]
pub struct St {
    pub recipe: RwSignal<Recipe>,
    pub input: RwSignal<Input>,
    pub output: RwSignal<Option<Output>>,
    pub running: RwSignal<bool>,
    pub drag: RwSignal<Option<Drag>>,
    pub hover_zone: RwSignal<Option<(NodePath, usize)>>,
    pub tab: RwSignal<Tab>,
    pub allow_net: RwSignal<bool>,
    pub auto_run: RwSignal<bool>,
    /// Run the recipe once per input line, like `bytebaker run --lines`.
    pub per_line: RwSignal<bool>,
    /// Run-wide variables, like `bytebaker run -v name=value`.
    pub vars: RwSignal<vars::Vars>,
    /// The top-level step whose value the Output pane shows (None: the final output).
    pub selected: RwSignal<Option<usize>>,
    /// Show the per-step previews under the recipe's steps.
    pub show_previews: RwSignal<bool>,
    /// Which panel shows on a narrow screen.
    pub mobile_view: RwSignal<MobileView>,
    /// The last input from another tab or visit, offered by a button until
    /// the input changes.
    pub restore: RwSignal<Option<Input>>,
    /// Bumped to rebuild the recipe editor's cards. An effect bumps it when
    /// the recipe changes, unless it still matches `shown`.
    pub tree_rev: RwSignal<u64>,
    /// The recipe as the cards show it. Argument editors update it along
    /// with the recipe ([`St::edit_live`]), so typing doesn't rebuild the
    /// card, and the field keeps its focus.
    pub shown: StoredValue<Recipe>,
    run_gen: StoredValue<u64>,
    /// Debounces updating the address bar (Safari limits replaceState calls).
    url_gen: StoredValue<u64>,
    /// Runs whose result was shown, for `data-bb-runs`.
    runs: StoredValue<u64>,
}

impl St {
    pub fn err_path(&self) -> Option<NodePath> {
        self.output.with(|o| o.as_ref().and_then(|o| o.result.as_ref().err().map(|e| e.path.clone())))
    }

    pub fn edit(&self, f: impl FnOnce(&mut Recipe)) {
        self.recipe.update(f);
    }

    /// An edit the cards already show, such as a keystroke in an argument
    /// field: the recipe changes (and runs) without rebuilding the editor.
    pub fn edit_live(&self, f: impl Fn(&mut Recipe)) {
        self.shown.update_value(&f);
        self.recipe.update(f);
    }

    /// Complete a drop into `list` at `idx`.
    /// Pick up a step to place by tapping a gap in the recipe (touch
    /// screens, where drag and drop isn't available).
    pub fn pick_up(&self, d: Drag) {
        self.drag.set(Some(d));
        self.tab.set(Tab::Recipe);
        self.mobile_view.set(MobileView::Recipe);
    }

    pub fn drop_at(&self, list: NodePath, idx: usize) {
        match self.drag.get_untracked() {
            Some(Drag::New(n)) => self.edit(|r| {
                r.insert(&list, idx, n);
            }),
            Some(Drag::Move(from)) => self.edit(|r| {
                r.move_node(&from, &list, idx);
            }),
            None => {}
        }
        self.drag.set(None);
        self.hover_zone.set(None);
    }

    /// Run the recipe now (cancelling any in-flight result).
    pub fn run_now(&self) {
        let st = *self;
        let generation = st.run_gen.get_value() + 1;
        st.run_gen.set_value(generation);
        let recipe = st.recipe.get_untracked();
        let per_line = st.per_line.get_untracked();
        let name = st.input.with_untracked(Input::name);
        let records = if per_line { st.input.with_untracked(Input::records) } else { vec![] };
        let input = if per_line { Value::Null } else { st.input.with_untracked(Input::to_value) };
        let allow_net = st.allow_net.get_untracked();
        let globals = st.vars.with_untracked(vars::Vars::globals);
        let selected = st.selected.get_untracked();
        st.running.set(true);
        spawn_local(async move {
            let ctx = bb_core::Ctx::new(allow_net);
            let t0 = util::now_ms();
            util::mark_body("data-bb-run-start", &t0.to_string());
            let file: std::rc::Rc<str> = name.into();
            // Kept across lines (and into the steps after `collect`) by the stateful ops.
            let state = bb_core::State::default();
            // Built-ins, then the pane's variables, exactly as `bytebaker run` layers them.
            let vars = |line: Option<usize>| {
                let meta = bb_core::RecordMeta { file: file.clone(), line, index: line.unwrap_or(1) };
                bb_core::Env::for_record(meta, globals.clone(), &state)
            };
            let mut tracer = preview::Tracer::new(selected);
            let (result, lines) = if per_line && let Some((head, tail)) = recipe.split_collect() {
                // Like the CLI: lines run the steps before `collect`, the rest runs once on their results.
                // Previews show line 1 up to `collect`, then the gathered list.
                let total = records.len();
                let mut kept = Vec::new();
                let mut failure = None;
                for (i, rec) in records.into_iter().enumerate() {
                    let env = vars(Some(i + 1));
                    let res = if i == 0 {
                        bb_core::run_traced(&head, rec, &ctx, &env, &mut |s, v| tracer.step(s, v)).await
                    } else {
                        bb_core::run_with(&head, rec, &ctx, &env).await
                    };
                    match res {
                        Ok(v) => kept.extend(v),
                        Err(e) => {
                            failure = Some((e, i + 1));
                            break;
                        }
                    }
                    if env.stopped() {
                        break;
                    }
                }
                let n = kept.len();
                match failure {
                    Some((e, line)) => (Err(e), Some((n, total, Some(line)))),
                    None => {
                        let at = head.steps.len();
                        let gathered = Value::List(kept);
                        tracer.record(at, Some(&gathered), util::now_ms() - t0);
                        tracer.start(at + 1);
                        let result =
                            bb_core::run_traced(&tail, gathered, &ctx, &vars(None), &mut |s, v| tracer.step(s, v))
                                .await;
                        // Errors point at the step in the whole recipe, not in its tail.
                        let result = result.map_err(|mut e| {
                            if let Some(bb_core::PathSeg::Idx(i)) = e.path.0.first_mut() {
                                *i += at + 1;
                            }
                            e
                        });
                        // Printed as `bytebaker run --lines` prints its one result.
                        let result = result.map(|v| {
                            v.map(|v| {
                                let mut out = v.render_record(b"\n");
                                out.push(b'\n');
                                Value::Bytes(out)
                            })
                        });
                        (result, Some((n, total, None)))
                    }
                }
            } else if per_line {
                // Render exactly like the CLI: one output per line, lists one item per line.
                // Previews show line 1.
                let total = records.len();
                let mut rendered = Vec::new();
                let mut kept = 0;
                let mut failure = None;
                for (i, rec) in records.into_iter().enumerate() {
                    let env = vars(Some(i + 1));
                    let res = if i == 0 {
                        bb_core::run_traced(&recipe, rec, &ctx, &env, &mut |s, v| tracer.step(s, v)).await
                    } else {
                        bb_core::run_with(&recipe, rec, &ctx, &env).await
                    };
                    match res {
                        Ok(Some(v)) => {
                            kept += 1;
                            rendered.extend(v.render_record(b"\n"));
                            rendered.push(b'\n');
                        }
                        Ok(None) => {}
                        Err(e) => {
                            failure = Some((e, i + 1));
                            break;
                        }
                    }
                    // `stop`: like the CLI, no more lines are run.
                    if env.stopped() {
                        break;
                    }
                }
                match failure {
                    Some((e, line)) => (Err(e), Some((kept, total, Some(line)))),
                    None => (Ok(Some(Value::Bytes(rendered))), Some((kept, total, None))),
                }
            } else {
                let res = bb_core::run_traced(&recipe, input, &ctx, &vars(None), &mut |s, v| tracer.step(s, v)).await;
                (res, None)
            };
            let out = Output { result, lines, ms: 0.0, steps: tracer.steps, picked: tracer.picked };
            if st.run_gen.get_value() == generation {
                let end = util::now_ms();
                st.output.set(Some(Output { ms: end - t0, ..out }));
                st.running.set(false);
                let runs = st.runs.get_value() + 1;
                st.runs.set_value(runs);
                util::mark_body("data-bb-run-end", &end.to_string());
                util::mark_body("data-bb-run-ms", &(end - t0).to_string());
                util::mark_body("data-bb-runs", &runs.to_string());
            }
        });
    }
}

/// What the page opens with.
struct Startup {
    recipe: Recipe,
    input: Input,
    restore: Option<Input>,
    allow_net: bool,
}

/// Operations in the recipe that use the network: the async ones in the
/// Network category (the others there only work on addresses).
pub fn network_ops(r: &Recipe) -> Vec<String> {
    let uses = |d: &OpDef| d.category == Category::Network && matches!(d.run, Runner::Async(_));
    r.op_names().into_iter().filter(|n| registry().get(n).is_some_and(uses)).collect()
}

/// A reload of this tab gets its input and network setting back. Anything
/// else (a link, a new tab, a different recipe in the address bar) might be
/// someone else's recipe, so it gets the link's input or the sample, and
/// network steps wait until the user allows them. Otherwise a crafted link
/// with `http_get` could send off whatever the visitor last pasted.
fn startup() -> Startup {
    let hash = util::url_hash();
    let recipe = [hash.recipe.clone(), util::local_get(STORAGE_KEY), Some(SAMPLE.to_string())]
        .into_iter()
        .flatten()
        .find_map(|src| dsl::parse(&src).ok())
        .unwrap_or_default();
    let printed = dsl::print(&recipe);
    let own =
        !hash.shared && util::session_get(TAB_RECIPE_KEY).is_some_and(|mine| hash.recipe.is_none() || mine == printed);
    let tab_input = own.then(|| util::session_get(TAB_INPUT_KEY).and_then(|s| input_from_saved(&s))).flatten();
    let restored = tab_input.is_some();
    let input = tab_input.or(hash.input).unwrap_or_else(|| Input::Text(SAMPLE_INPUT.into()));
    let restore = (!restored)
        .then(|| util::local_get(INPUT_KEY).and_then(|s| input_from_saved(&s)))
        .flatten()
        .filter(|last| *last != input);
    let allow_net =
        if own { util::session_get(TAB_NET_KEY).as_deref() != Some("0") } else { network_ops(&recipe).is_empty() };
    Startup { recipe, input, restore, allow_net }
}

/// A link's variables go with its recipe; otherwise use the saved ones.
fn initial_vars() -> vars::Vars {
    let h = util::url_hash();
    if h.recipe.is_some() { vars::Vars::from_pairs(h.vars) } else { vars::Vars::load() }
}

#[component]
fn App() -> impl IntoView {
    let start = startup();
    let st = St {
        recipe: RwSignal::new(start.recipe),
        input: RwSignal::new(start.input),
        output: RwSignal::new(None),
        running: RwSignal::new(false),
        drag: RwSignal::new(None),
        hover_zone: RwSignal::new(None),
        tab: RwSignal::new(Tab::Recipe),
        allow_net: RwSignal::new(start.allow_net),
        auto_run: RwSignal::new(true),
        per_line: RwSignal::new(util::url_hash().per_line),
        vars: RwSignal::new(initial_vars()),
        selected: RwSignal::new(None),
        show_previews: RwSignal::new(util::local_get(PREVIEWS_KEY).as_deref() != Some("0")),
        restore: RwSignal::new(start.restore),
        mobile_view: RwSignal::new(MobileView::Recipe),
        tree_rev: RwSignal::new(0),
        shown: StoredValue::new(Recipe::default()),
        run_gen: StoredValue::new(0),
        url_gen: StoredValue::new(0),
        runs: StoredValue::new(0),
    };
    st.shown.set_value(st.recipe.get_untracked());

    // Rebuild the recipe editor when the recipe changes in a way it doesn't
    // show yet: anything but typing in an argument field (see `edit_live`).
    Effect::new(move |_| {
        let changed = st.recipe.with(|r| st.shown.with_value(|s| s != r));
        if changed {
            st.shown.set_value(st.recipe.get_untracked());
            st.tree_rev.update(|n| *n += 1);
        }
    });

    // For automated tests and benchmarks (bench/browser): the bytes the
    // Output pane's Save button writes for the final output, or empty.
    let output_bytes = wasm_bindgen::closure::Closure::<dyn Fn() -> js_sys::Uint8Array>::new(move || {
        let bytes = st.output.with_untracked(|o| {
            o.as_ref().and_then(|o| o.result.as_ref().ok()).and_then(Option::as_ref).map(panes::render_auto)
        });
        js_sys::Uint8Array::from(bytes.unwrap_or_default().as_slice())
    });
    let _ = js_sys::Reflect::set(&window(), &"bytebakerOutput".into(), output_bytes.as_ref());
    output_bytes.forget();

    // Persist the recipe and variables.
    Effect::new(move |_| {
        let src = st.recipe.with(dsl::print);
        util::local_set(STORAGE_KEY, &src);
        util::session_set(TAB_RECIPE_KEY, &src);
        st.vars.with(vars::Vars::save);
        let (per_line, vars) = (st.per_line.get(), st.vars.with(vars::Vars::pairs));
        // Typing in an argument changes the recipe on every key, and Safari
        // ignores replaceState after 100 calls in 30 seconds.
        let generation = st.url_gen.get_value() + 1;
        st.url_gen.set_value(generation);
        set_timeout(
            move || {
                if st.url_gen.get_value() == generation {
                    util::set_url_hash(&src, per_line, &vars);
                }
            },
            Duration::from_millis(300),
        );
    });

    // Persist the input for this tab, when it's small enough. A bigger one
    // clears the saved copy, so a reload doesn't bring back an older input.
    Effect::new(move |_| match st.input.with(input_to_saved) {
        Some(saved) => util::session_set(TAB_INPUT_KEY, &saved),
        None => util::session_remove(TAB_INPUT_KEY),
    });
    // Once the input changes it's the latest one, for other tabs to offer.
    Effect::watch(
        move || st.input.track(),
        move |_, _, _| {
            st.restore.set(None);
            match st.input.with_untracked(input_to_saved) {
                Some(saved) => util::local_set(INPUT_KEY, &saved),
                None => util::local_remove(INPUT_KEY),
            }
        },
        false,
    );
    Effect::new(move |_| util::session_set(TAB_NET_KEY, if st.allow_net.get() { "1" } else { "0" }));

    // The app keeps the address bar up to date with history.replaceState,
    // which fires no `hashchange`, so one means a link was pasted or
    // followed within the page. Reload so it opens like any other link
    // (see `startup`).
    let _ = window_event_listener(leptos::ev::hashchange, |_| {
        let _ = window().location().reload();
    });

    // Remember whether previews are shown; hiding them also goes back to the final output.
    Effect::new(move |_| {
        let show = st.show_previews.get();
        util::local_set(PREVIEWS_KEY, if show { "1" } else { "0" });
        if !show {
            st.selected.set(None);
        }
    });

    // Showing another step's value needs a run (even with auto-run off).
    Effect::watch(move || st.selected.get(), move |_, _, _| st.run_now(), false);
    // Forget the selection when its step is removed.
    Effect::new(move |_| {
        let len = st.recipe.with(|r| r.steps.len());
        if st.selected.get_untracked().is_some_and(|i| i >= len) {
            st.selected.set(None);
        }
    });

    // Debounced auto-run on any change to the recipe, input or settings.
    Effect::new(move |_| {
        st.recipe.track();
        st.input.track();
        st.allow_net.track();
        st.per_line.track();
        st.vars.track();
        if !st.auto_run.get() {
            return;
        }
        let generation = st.run_gen.get_value() + 1;
        st.run_gen.set_value(generation);
        set_timeout(
            move || {
                if st.run_gen.get_value() == generation {
                    st.run_now();
                }
            },
            Duration::from_millis(120),
        );
    });

    view! {
        <div class="app" class:dragging=move || st.drag.with(Option::is_some)
            on:dragend=move |_| { st.drag.set(None); st.hover_zone.set(None); }>
            <header>
                <h1><img class="logo" src="assets/logo.svg" alt="Byte Baker" width="140" height="30" /></h1>
                <span class="tagline">"build a recipe here, run it anywhere with " <code>"bytebaker"</code></span>
                <div class="spacer"></div>
                // The book is deployed next to the app (see .github/workflows/pages.yml).
                <a class="nav-link" href="../book/" target="_blank" rel="noopener"
                    title="Docs: recipe language, CLI and operation reference">"Docs ↗"</a>
                // Written by `mise run licenses` and copied in by trunk (index.html).
                <a class="nav-link" href="licenses.html" target="_blank" rel="noopener"
                    title="The open-source crates Byte Baker is built from, and their licences">"Licences"</a>
                <label title="Allow dns_lookup / http_* operations">
                    <input type="checkbox" prop:checked=move || st.allow_net.get()
                        on:change=move |ev| st.allow_net.set(event_target_checked(&ev)) />
                    " network"
                </label>
                <label>
                    <input type="checkbox" prop:checked=move || st.auto_run.get()
                        on:change=move |ev| st.auto_run.set(event_target_checked(&ev)) />
                    " auto-run"
                </label>
                <share::ShareButton st />
                <button on:click=move |_| st.run_now()>"Run ▶"</button>
            </header>
            <div class="placing-bar">
                {move || st.drag.with(|d| match d {
                    Some(Drag::New(n)) => format!("Tap a gap to put {} there", n.label()),
                    Some(Drag::Move(_)) => "Tap a gap to move the step there".to_string(),
                    None => String::new(),
                })}
                <button class="subtle" on:click=move |_| { st.drag.set(None); st.hover_zone.set(None); }>"Cancel"</button>
            </div>
            <main data-view=move || st.mobile_view.get().as_str()>
                <Palette st />
                <section class="recipe-col">
                    <div class="tabs">
                        <button class:active=move || st.tab.get() == Tab::Recipe
                            on:click=move |_| st.tab.set(Tab::Recipe)>"Recipe"</button>
                        <button class:active=move || st.tab.get() == Tab::Script
                            on:click=move |_| st.tab.set(Tab::Script)>"Script"</button>
                        <button class:active=move || st.tab.get() == Tab::Saved
                            on:click=move |_| st.tab.set(Tab::Saved)>"Saved"</button>
                        <div class="spacer"></div>
                        <label class="tab-opt" title="Show each step's result under it; click one to see it in Output">
                            <input type="checkbox" prop:checked=move || st.show_previews.get()
                                on:change=move |ev| st.show_previews.set(event_target_checked(&ev)) />
                            " previews"
                        </label>
                        <button class="subtle" title="Remove all steps"
                            on:click=move |_| st.recipe.set(Recipe::default())>"Clear"</button>
                    </div>
                    {move || match st.tab.get() {
                        Tab::Recipe => recipe::recipe_view(st).into_any(),
                        Tab::Script => view! { <panes::ScriptPane st /> }.into_any(),
                        Tab::Saved => view! { <library::LibraryPane st /> }.into_any(),
                    }}
                </section>
                <section class="io-col">
                    <vars::VarsPane st />
                    <panes::InputPane st />
                    <panes::OutputPane st />
                </section>
            </main>
            <nav class="mobile-nav">
                {[(MobileView::Ops, "Operations"), (MobileView::Recipe, "Recipe"), (MobileView::Input, "Input"), (MobileView::Output, "Output")]
                    .into_iter()
                    .map(|(v, label)| view! {
                        <button class:active=move || st.mobile_view.get() == v
                            class:has-error=move || v == MobileView::Output && st.err_path().is_some()
                            on:click=move |_| st.mobile_view.set(v)>{label}</button>
                    })
                    .collect_view()}
            </nav>
        </div>
    }
}

/// (label, description, constructor) for a control-flow palette entry.
type ControlItem = (&'static str, &'static str, fn() -> Node);

#[component]
fn Palette(st: St) -> impl IntoView {
    let filter = RwSignal::new(String::new());
    let control: Vec<ControlItem> = vec![
        ("if", "Branch on a condition (if / elif / else)", Node::empty_if),
        ("fork", "Run branches on copies of the value; result is a list", Node::empty_fork),
        ("map", "Run steps on each item of a list", Node::empty_map),
        (
            "replace { }",
            "Run steps on each match of a pattern and put the results back (subsection)",
            Node::empty_replace,
        ),
        ("filter", "Keep list items where the condition is true", Node::empty_filter),
        ("try", "Run steps; on error run the catch steps on the original value ($error is set)", Node::empty_try),
        ("where", "Drop the record unless the condition holds (like grep)", Node::empty_where),
        ("skip", "Drop the record (no output)", || Node::Skip),
        ("# comment", "A note in the recipe, kept in the script as a # comment; does nothing", || Node::comment("")),
    ];

    let item = move |label: &'static str,
                     desc: &'static str,
                     make: std::sync::Arc<dyn Fn() -> Node + Send + Sync>,
                     control: bool| {
        let make2 = make.clone();
        let make3 = make.clone();
        view! {
            <li class="op-item" class:control=control draggable="true" title=desc
                on:dragstart=move |ev: leptos::ev::DragEvent| {
                    if let Some(dt) = ev.data_transfer() { let _ = dt.set_data("text/plain", label); }
                    st.drag.set(Some(Drag::New(make())));
                }
                on:click=move |_| if is_narrow() { st.pick_up(Drag::New(make3())) }
                on:dblclick=move |_| if !is_narrow() { st.edit(|r| r.steps.push(make2())) }>
                {label}
            </li>
        }
    };

    view! {
        <aside class="palette">
            <input type="search" placeholder="Search operations…"
                prop:value=move || filter.get()
                on:input=move |ev| filter.set(event_target_value(&ev)) />
            <div class="hint">
                <span class="wide-only">"Drag into the recipe, or double-click to append."</span>
                <span class="narrow-only">"Tap an operation, then tap where it goes in the recipe."</span>
            </div>
            {move || {
                let f = filter.get();
                let ctl: Vec<_> = control.iter()
                    .filter(|(n, d, _)| search_matches(&f, n, d, "Control flow"))
                    .map(|&(n, d, mk)| item(n, d, std::sync::Arc::new(mk), true))
                    .collect();
                let mut groups = vec![];
                if !ctl.is_empty() {
                    groups.push(view! { <div class="group"><h3>"Control flow"</h3><ul>{ctl}</ul></div> }.into_any());
                }
                for cat in Category::ALL {
                    let ops: Vec<_> = registry().by_category(*cat)
                        .filter(|o| search_matches(&f, o.name, o.description, &cat.to_string()))
                        .map(|o| {
                            let name = o.name;
                            item(name, o.description, std::sync::Arc::new(move || Node::op(name)), false)
                        })
                        .collect();
                    if !ops.is_empty() {
                        groups.push(view! { <div class="group"><h3>{cat.to_string()}</h3><ul>{ops}</ul></div> }.into_any());
                    }
                }
                groups
            }}
        </aside>
    }
}

fn main() {
    console_error_panic_hook::set_once();
    mount_to_body(App);
}

#[cfg(test)]
mod tests {
    use super::{Input, MAX_SAVED_INPUT, input_from_saved, input_to_saved};

    #[test]
    fn saved_input_round_trips() {
        let text = Input::Text("héllo\n\"quoted\"".into());
        assert_eq!(input_from_saved(&input_to_saved(&text).unwrap()), Some(text));
        let file = Input::File { name: "x.bin".into(), bytes: (0..=255).collect() };
        assert_eq!(input_from_saved(&input_to_saved(&file).unwrap()), Some(file));
        assert_eq!(input_to_saved(&Input::Text("a".repeat(MAX_SAVED_INPUT + 1))), None);
        assert_eq!(input_from_saved("{\"file\": \"x\", \"latin1\": \"\u{100}\"}"), None);
    }
}
