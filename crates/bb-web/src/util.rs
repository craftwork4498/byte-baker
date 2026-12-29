//! Browser helpers and formatting.

use wasm_bindgen::{JsCast, JsValue};

/// Show newlines/tabs in single-line inputs as `\n`/`\t`.
pub fn escape_arg(s: &str) -> String {
    s.replace('\n', "\\n").replace('\t', "\\t").replace('\r', "\\r")
}

/// Inverse of [`escape_arg`]. Other backslash sequences are left alone so
/// regexes like `\d` keep working.
pub fn unescape_arg(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\t", "\t").replace("\\r", "\r")
}

pub fn hexdump(b: &[u8], limit: usize) -> String {
    let mut out = String::new();
    for (row, chunk) in b[..b.len().min(limit)].chunks(16).enumerate() {
        out.push_str(&format!("{:08x}  ", row * 16));
        for i in 0..16 {
            match chunk.get(i) {
                Some(x) => out.push_str(&format!("{x:02x} ")),
                None => out.push_str("   "),
            }
            if i == 7 {
                out.push(' ');
            }
        }
        out.push_str(" |");
        out.extend(chunk.iter().map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '.' }));
        out.push_str("|\n");
    }
    if b.len() > limit {
        out.push_str(&format!("… {} more bytes\n", b.len() - limit));
    }
    out
}

pub fn human_size(n: usize) -> String {
    match n {
        n if n < 1024 => format!("{n} B"),
        n if n < 1024 * 1024 => format!("{:.1} KiB", n as f64 / 1024.0),
        n => format!("{:.1} MiB", n as f64 / 1024.0 / 1024.0),
    }
}

/// Milliseconds from a monotonic clock, with sub-millisecond precision.
pub fn now_ms() -> f64 {
    web_sys::window().and_then(|w| w.performance()).map_or_else(js_sys::Date::now, |p| p.now())
}

/// Set an attribute on `<body>`, for automated tests and benchmarks
/// (`bench/browser`): `data-bb-run-start` when a run starts, and
/// `data-bb-run-end`, `data-bb-run-ms` and `data-bb-runs` when its result is
/// shown, all from `performance.now()`.
pub fn mark_body(name: &str, value: &str) {
    if let Some(body) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.body()) {
        let _ = body.set_attribute(name, value);
    }
}

pub fn local_get(key: &str) -> Option<String> {
    web_sys::window()?.local_storage().ok()??.get_item(key).ok()?
}

pub fn local_set(key: &str, val: &str) {
    if let Some(Ok(Some(s))) = web_sys::window().map(|w| w.local_storage()) {
        let _ = s.set_item(key, val);
    }
}

pub fn local_remove(key: &str) {
    if let Some(Ok(Some(s))) = web_sys::window().map(|w| w.local_storage()) {
        let _ = s.remove_item(key);
    }
}

/// sessionStorage: one per tab, kept across reloads of that tab, empty in a
/// new tab (unless the browser duplicates one).
pub fn session_get(key: &str) -> Option<String> {
    web_sys::window()?.session_storage().ok()??.get_item(key).ok()?
}

pub fn session_set(key: &str, val: &str) {
    if let Some(Ok(Some(s))) = web_sys::window().map(|w| w.session_storage()) {
        let _ = s.set_item(key, val);
    }
}

pub fn session_remove(key: &str) {
    if let Some(Ok(Some(s))) = web_sys::window().map(|w| w.session_storage()) {
        let _ = s.remove_item(key);
    }
}

/// Parsed URL fragment: `#lines=1&var=<name=value>&...&recipe=<dsl>`, as the
/// address bar keeps it, or a share link's `#z=<data>` (see [`bb_core::share`]).
#[derive(Default)]
pub struct HashState {
    /// A share link (`#z=`), rather than the address bar's own form.
    pub shared: bool,
    pub recipe: Option<String>,
    pub per_line: bool,
    pub vars: Vec<(String, String)>,
    /// Only share links carry the input.
    pub input: Option<bb_core::share::Input>,
}

pub fn url_hash() -> HashState {
    let mut st = HashState::default();
    let Some(h) = web_sys::window().and_then(|w| w.location().hash().ok()) else { return st };
    for part in h.trim_start_matches('#').split('&') {
        match part.split_once('=') {
            Some(("z", v)) => {
                if let Some(s) = bb_core::share::decode(v) {
                    return HashState {
                        shared: true,
                        recipe: Some(s.recipe),
                        per_line: s.per_line,
                        vars: s.vars,
                        input: s.input,
                    };
                }
            }
            Some(("recipe", v)) => st.recipe = js_sys::decode_uri_component(v).ok().map(String::from),
            Some(("lines", v)) => st.per_line = v == "1",
            Some(("var", v)) => {
                if let Some((name, value)) =
                    js_sys::decode_uri_component(v).ok().map(String::from).as_deref().and_then(|s| s.split_once('='))
                {
                    st.vars.push((name.to_string(), value.to_string()));
                }
            }
            _ => {}
        }
    }
    st
}

pub fn set_url_hash(dsl: &str, per_line: bool, vars: &[(String, String)]) {
    let enc = |s: &str| String::from(js_sys::encode_uri_component(s));
    let mut hash = String::from("#");
    if per_line {
        hash.push_str("lines=1&");
    }
    for (name, value) in vars {
        hash.push_str(&format!("var={}&", enc(&format!("{name}={value}"))));
    }
    hash.push_str(&format!("recipe={}", enc(dsl)));
    if let Some(h) = web_sys::window().and_then(|w| w.history().ok()) {
        let _ = h.replace_state_with_url(&JsValue::NULL, "", Some(&hash));
    }
}

pub fn copy_to_clipboard(s: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.navigator().clipboard().write_text(s);
    }
}

/// Trigger a browser download of `data`.
pub fn download(name: &str, data: &[u8], mime: &str) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
    let arr = js_sys::Uint8Array::from(data);
    let parts = js_sys::Array::of1(&arr);
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type(mime);
    let Ok(blob) = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts) else { return };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else { return };
    if let Ok(a) = doc.create_element("a") {
        let a: web_sys::HtmlAnchorElement = a.unchecked_into();
        a.set_href(&url);
        a.set_download(name);
        a.click();
    }
    let _ = web_sys::Url::revoke_object_url(&url);
}

pub async fn read_file(file: web_sys::File) -> Result<Vec<u8>, String> {
    let buf = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await.map_err(|e| format!("{e:?}"))?;
    Ok(js_sys::Uint8Array::new(&buf).to_vec())
}
