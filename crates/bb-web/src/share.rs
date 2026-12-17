//! Share links: the recipe, its settings and optionally the input, packed
//! into the URL fragment as `#z=<data>`. `data` is JSON
//! (`{"r": dsl, "l": per_line, "v": [[name, value]...], "i": input}`), raw
//! deflate and base64url. The fragment never reaches the server, so nothing
//! is uploaded: the link itself carries everything.

use std::io::{Read, Write};

use bb_core::dsl;
use leptos::prelude::*;

use crate::{Input, St, vars::Vars};

/// What a share link restores.
#[derive(Debug, Default, PartialEq)]
pub struct Shared {
    pub recipe: String,
    pub per_line: bool,
    pub vars: Vec<(String, String)>,
    pub input: Option<Input>,
}

/// Bigger inputs can't go in a link (browsers cap URLs at a few MB).
const MAX_SHARED_INPUT: usize = 1 << 20;
/// Links longer than this may be cut off by chat apps and mail clients.
const LONG_LINK: usize = 8000;
/// Most a link may inflate to, so a crafted one can't exhaust memory.
const MAX_INFLATED: u64 = 64 << 20;

pub fn encode(s: &Shared) -> String {
    let mut j = serde_json::json!({ "r": s.recipe });
    if s.per_line {
        j["l"] = true.into();
    }
    if !s.vars.is_empty() {
        j["v"] = s.vars.iter().map(|(k, v)| serde_json::json!([k, v])).collect();
    }
    if let Some(i) = &s.input {
        j["i"] = i.to_json();
    }
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(j.to_string().as_bytes()).expect("writing to a Vec can't fail");
    b64url_encode(&z.finish().expect("writing to a Vec can't fail"))
}

pub fn decode(data: &str) -> Option<Shared> {
    let mut json = Vec::new();
    flate2::read::DeflateDecoder::new(&b64url_decode(data)?[..]).take(MAX_INFLATED).read_to_end(&mut json).ok()?;
    let j: serde_json::Value = serde_json::from_slice(&json).ok()?;
    let vars = match j.get("v") {
        None => vec![],
        Some(v) => v
            .as_array()?
            .iter()
            .map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string())))
            .collect::<Option<_>>()?,
    };
    Some(Shared {
        recipe: j.get("r")?.as_str()?.to_string(),
        per_line: j.get("l").and_then(|l| l.as_bool()).unwrap_or(false),
        vars,
        input: match j.get("i") {
            None => None,
            Some(i) => Some(Input::from_json(i)?),
        },
    })
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64url without padding: safe in a URL fragment as is.
fn b64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        acc = acc << 6 | B64.iter().position(|&b| b == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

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
        format!("{}#z={}", page_url(), encode(&shared))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_round_trips() {
        for n in 0..70 {
            let data: Vec<u8> = (0..n).map(|i| (i * 37 + n) as u8).collect();
            let enc = b64url_encode(&data);
            assert!(enc.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
            assert_eq!(enc.len(), (n as usize * 4).div_ceil(3));
            assert_eq!(b64url_decode(&enc).unwrap(), data);
        }
        assert_eq!(b64url_encode(b"hi?>"), "aGk_Pg");
        assert_eq!(b64url_decode("a+b"), None);
    }

    #[test]
    fn links_round_trip_and_compress() {
        let recipe = "lines\nmap { where contains(\"ERROR\") | fields | get(\"0\") }\nfrequencies\n".repeat(5);
        let s = Shared {
            recipe: recipe.clone(),
            per_line: true,
            vars: vec![("pat".into(), "a=b&c".into())],
            input: Some(Input::File { name: "x.bin".into(), bytes: (0..=255).collect() }),
        };
        assert_eq!(decode(&encode(&s)), Some(s));
        let text = Shared { input: Some(Input::Text("— ünïcode 🦀\n\0".into())), ..Shared::default() };
        assert_eq!(decode(&encode(&text)), Some(text));
        let plain = Shared { recipe: recipe.clone(), ..Shared::default() };
        assert_eq!(decode(&encode(&plain)), Some(plain));
        // A repetitive recipe ends up shorter than its own text.
        let z = encode(&Shared { recipe: recipe.clone(), ..Shared::default() });
        assert!(z.len() < recipe.len() / 2, "{} vs {}", z.len(), recipe.len());
    }

    #[test]
    fn bad_links_are_rejected() {
        assert_eq!(decode(""), None);
        assert_eq!(decode("not base64!"), None);
        assert_eq!(decode(&b64url_encode(b"not deflate")), None);
    }
}
