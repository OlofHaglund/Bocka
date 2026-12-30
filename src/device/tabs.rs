//! Telling the other open tabs that the data changed, so they fetch their lists again.

use wasm_bindgen::{closure::Closure, prelude::*};

#[wasm_bindgen(inline_js = r#"
const channel = new BroadcastChannel('bocka');
let callback = null;
channel.onmessage = () => { if (callback) callback(); };
export function announce() { channel.postMessage('changed'); }
export function listen(done) { callback = done; }
"#)]
extern "C" {
    /// Tells the other tabs that something was saved. Nothing of it is in the message.
    pub fn announce();
    fn listen(done: &JsValue);
}

/// Calls `done` when another tab has saved something; the latest callback replaces the
/// earlier ones.
pub fn on_change(done: impl Fn() + 'static) {
    listen(&Closure::<dyn Fn()>::new(done).into_js_value());
}
