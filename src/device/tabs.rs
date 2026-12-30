//! Telling the other open tabs that the data changed, so they fetch their lists again.

use wasm_bindgen::{closure::Closure, prelude::*};

#[wasm_bindgen(inline_js = r#"
const channel = new BroadcastChannel('bocka');
let callback = null;
channel.onmessage = (event) => {
  if (event.data === 'erased') window.location.replace('/login');
  else if (callback) callback();
};
export function announce() { channel.postMessage('changed'); }
export function announce_erased() { channel.postMessage('erased'); }
export function show_here() { if (callback) callback(); }
export function listen(done) { callback = done; }
"#)]
extern "C" {
    /// Tells the other tabs that something was saved. Nothing of it is in the message.
    pub fn announce();
    /// Tells the other tabs that the data was deleted after a logout: they go to the login.
    pub fn announce_erased();
    /// Lets the page of this tab fetch again, after a change that it did not make itself.
    pub fn show_here();
    fn listen(done: &JsValue);
}

/// Calls `done` when another tab or the background work has changed something; the latest callback replaces the
/// earlier ones.
pub fn on_change(done: impl Fn() + 'static) {
    listen(&Closure::<dyn Fn()>::new(done).into_js_value());
}
