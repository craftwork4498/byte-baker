//! The Share button. The link format is [`bb_core::share`].

use bb_core::dsl;
use bb_core::share::{Input, LONG_LINK, MAX_SHARED_INPUT, Shared};
use leptos::prelude::*;

use crate::{St, vars::Vars};

/// The page's address without its fragment.
fn page_url() -> String {
    let Some(loc) = web_sys::window().map(|w| w.location()) else { return String::new() };
    let part = |r: Result<String, _>| r.unwrap_or_default();
    format!("{}{}{}", part(loc.origin()), part(loc.pathname()), part(loc.search()))
}

/// The header's Share button and its popover with the link.
#[component]
pub fn ShareButton(st: St) -> impl IntoView {
    let open = RwSignal::new(false);
    let with_input = RwSignal::new(false);
    let copied = RwSignal::new(false);
    let input_len = Memo::new(move |_| st.input.with(Input::size));
    let input_fits = move || input_len.get() <= MAX_SHARED_INPUT;
    let link = Memo::new(move |_| {
        if !open.get() {
            return String::new();
        }
        let shared = Shared {
            recipe: st.recipe.with(dsl::print),
            per_line: st.per_line.get(),
            vars: st.vars.with(Vars::pairs),
            input: (with_input.get() && input_fits()).then(|| st.input.get()),
        };
        bb_core::share::link(&page_url(), &shared)
    });
    Effect::new(move |_| {
        link.track();
        copied.set(false);
    });
    let copy = move |_| {
        crate::util::copy_to_clipboard(&link.get_untracked());
        copied.set(true);
    };
    let size = move || {
        let n = link.with(String::len);
        let warn = if n > LONG_LINK { " · long: some apps may cut it off" } else { "" };
        format!("{} characters{warn}", n)
    };
    view! {
        <div class="share">
            <button class="subtle" title="Copy a link to this recipe"
                on:click=move |_| open.update(|o| *o = !*o)>"Share"</button>
            <Show when=move || open.get()>
                <div class="share-pop">
                    <div class="share-row">
                        <label title=move || if input_fits() { "" } else { "Inputs over 1 MiB can't go in a link" }>
                            <input type="checkbox" prop:checked=move || with_input.get()
                                prop:disabled=move || !input_fits()
                                on:change=move |ev| with_input.set(event_target_checked(&ev)) />
                            {move || format!(" include input ({})", crate::util::human_size(input_len.get()))}
                        </label>
                        <span class="spacer"></span>
                        <button class="icon" title="Close" on:click=move |_| open.set(false)>"✕"</button>
                    </div>
                    <input type="text" readonly prop:value=move || link.get()
                        on:focus=move |ev| { event_target::<web_sys::HtmlInputElement>(&ev).select() } />
                    <div class="share-row">
                        <span class="meta">{size}</span>
                        <span class="spacer"></span>
                        <button on:click=copy>{move || if copied.get() { "Copied ✓" } else { "Copy link" }}</button>
                    </div>
                    <p class="hint">"Everything is in the link itself; nothing is uploaded."</p>
                </div>
            </Show>
        </div>
    }
}
