//! Small browser-only helpers (JavaScript through `wasm-bindgen`) for what the
//! framework has no safe call for: the `tz` cookie, modal dialogs, focus, the
//! text caret, the notification permission, service worker and push
//! subscription of reminders (TK006) and the notification switch (APP005,
//! APP006), the theme cookie (APP007) and the context menu's focus and
//! long-press handling (VL003, TK007), focus moves and closing a pop-up on a press
//! outside it, and dragging a task onto another (TK010: the drag data, the
//! drop effect and the drop target under a finger). In the server build (and when only checking the code) the same
//! functions exist as no-ops, so components compile for both targets; they are
//! only ever called from event handlers and effects that run in the browser.

#[cfg(feature = "hydrate")]
mod imp {
    use leptos::web_sys::Element;
    use wasm_bindgen::{JsValue, prelude::wasm_bindgen};

    #[wasm_bindgen(inline_js = r#"
export function sync_time_zone() {
  try {
    const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
    if (!zone) return false;
    const current = document.cookie.split('; ').find((c) => c.startsWith('tz='));
    if (current && current.slice(3) === zone) return false;
    document.cookie = 'tz=' + zone + '; Path=/; Max-Age=31536000; SameSite=Lax; Secure';
    return true;
  } catch (e) {
    return false;
  }
}
export function open_modal(el) {
  if (!el || el.open) return;
  el.__opener = document.activeElement;
  el.showModal();
}
export function close_modal(el) {
  if (!el || !el.open) return;
  el.close();
  const opener = el.__opener;
  el.__opener = null;
  if (!opener || !opener.focus) return;
  if (document.contains(opener)) opener.focus();
  if (opener.id) keep_focus(opener.id);
}
// The lists are drawn again after a dialog, with new elements: the one with the same id gets
// the focus, unless the owner does something else first.
function keep_focus(id) {
  const until = performance.now() + 2000;
  let is_over = false;
  const stop = () => { is_over = true; };
  const events = ['pointerdown', 'keydown'];
  events.forEach((name) => window.addEventListener(name, stop, { capture: true, once: true }));
  const look = () => {
    const now = document.activeElement;
    if (now && now !== document.body && now.id !== id) is_over = true;
    if (is_over || performance.now() > until) {
      events.forEach((name) => window.removeEventListener(name, stop, { capture: true }));
      return;
    }
    if (!now || now === document.body) document.getElementById(id)?.focus();
    setTimeout(look, 30);
  };
  look();
}
export function blur_active() {
  const el = document.activeElement;
  if (el && el !== document.body && el.blur) el.blur();
}
function bytes_of(key) {
  const text = key.replace(/-/g, '+').replace(/_/g, '/');
  const raw = atob(text + '='.repeat((4 - (text.length % 4)) % 4));
  return Uint8Array.from(raw, (c) => c.charCodeAt(0));
}
function text_of(buffer) {
  return btoa(String.fromCharCode(...new Uint8Array(buffer)))
    .replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}
const PUSH_OFF = 'push_off';
export function push_off() {
  try { return localStorage.getItem(PUSH_OFF) === '1'; } catch (e) { return false; }
}
export function set_push_off(off) {
  try {
    if (off) localStorage.setItem(PUSH_OFF, '1'); else localStorage.removeItem(PUSH_OFF);
  } catch (e) {}
}
function push_supported() {
  return 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;
}
async function existing_subscription() {
  if (!push_supported()) return null;
  const registration = await navigator.serviceWorker.getRegistration('/');
  return registration ? registration.pushManager.getSubscription() : null;
}
async function status() {
  if (!push_supported()) return 'unsupported';
  if (Notification.permission === 'denied') return 'denied';
  if (push_off()) return 'off';
  const sub = await existing_subscription();
  if (!sub) return 'off';
  return 'on\n' + sub.endpoint;
}
export function push_status(done) {
  status().then(done, () => done('error'));
}
export function unsubscribe_push(done) {
  existing_subscription()
    .then((sub) => (sub ? sub.unsubscribe() : true))
    .then(() => done('ok'), () => done('error'));
}
async function subscribe(key, force) {
  if (!push_supported()) {
    return 'unsupported';
  }
  if (!force && push_off()) return 'off';
  let permission = Notification.permission;
  if (permission === 'default') permission = await Notification.requestPermission();
  if (permission !== 'granted') return 'denied';
  const registration = await navigator.serviceWorker.register('/sw.js', { scope: '/' });
  await navigator.serviceWorker.ready;
  const options = { userVisibleOnly: true, applicationServerKey: bytes_of(key) };
  let sub = await registration.pushManager.getSubscription();
  if (!sub) {
    sub = await registration.pushManager.subscribe(options);
  }
  let p256dh = sub.getKey('p256dh');
  if (!p256dh || text_of(p256dh).length === 0) return 'error';
  return sub.endpoint + '\n' + text_of(p256dh) + '\n' + text_of(sub.getKey('auth'));
}
export function subscribe_push(key, force, done) {
  subscribe(key, force).then(done, () => done('error'));
}
export function register_worker() {
  if (!('serviceWorker' in navigator)) return;
  navigator.serviceWorker.register('/sw.js', { scope: '/' }).catch(() => {});
}
export function store_app(worker) {
  if (!('serviceWorker' in navigator)) return;
  const send = () => navigator.serviceWorker.ready.then((registration) => {
    const files = performance.getEntriesByType('resource').map((entry) => entry.name);
    registration.active.postMessage(files);
  });
  // A new worker, after an update, has to be told too.
  navigator.serviceWorker.addEventListener('controllerchange', send);
  navigator.serviceWorker.register(worker, { scope: '/' }).catch(() => {});
  send();
}
export function go(path) { window.location.href = path; }
export function replace_path(path) { history.replaceState(null, '', path); }
export function cookies() { return document.cookie; }
export function remembered_seconds(name) {
  try { return Number(localStorage.getItem(name)) || 0; } catch (e) { return 0; }
}
export function remember_time(name) {
  try { localStorage.setItem(name, String(now_seconds())); } catch (e) {}
}
export function set_theme(value) {
  if (value !== 'system' && value !== 'light' && value !== 'dark') return;
  document.cookie = 'theme=' + value + '; Path=/; Max-Age=31536000; SameSite=Lax; Secure';
  document.documentElement.setAttribute('data-theme', value);
  const bars = document.querySelectorAll('meta[name="theme-color"]');
  bars.forEach((bar, i) => {
    const dark = value === 'dark' || (value === 'system' && i === 1);
    bar.setAttribute('content', dark ? '#17191c' : '#ffffff');
  });
}
export function document_theme() {
  return document.documentElement.getAttribute('data-theme') || 'system';
}
export function remember_focus() { window.__menu_opener = document.activeElement; }
export function restore_focus() {
  const el = window.__menu_opener;
  window.__menu_opener = null;
  if (el && el.focus && document.contains(el)) el.focus();
}
export function focus_menu(x, y) {
  requestAnimationFrame(() => {
    const menu = document.querySelector('.context-menu');
    if (!menu) return;
    // Positioned through the style object, not a style attribute: the CSP forbids inline styles.
    menu.style.left = x + 'px';
    menu.style.top = y + 'px';
    const box = menu.getBoundingClientRect();
    if (box.right > window.innerWidth) menu.style.left = Math.max(0, window.innerWidth - box.width - 4) + 'px';
    if (box.bottom > window.innerHeight) menu.style.top = Math.max(0, window.innerHeight - box.height - 4) + 'px';
    const item = menu.querySelector('[role="menuitem"]');
    if (item) item.focus();
  });
}
export function menu_step(menu, delta) {
  const items = Array.from(menu.querySelectorAll('[role="menuitem"]'));
  if (!items.length) return;
  let i = items.indexOf(document.activeElement);
  i = i < 0 ? 0 : (i + delta + items.length) % items.length;
  items[i].focus();
}
export function anchor_x(el) { return Math.round(el.getBoundingClientRect().left + 8); }
export function anchor_y(el) { return Math.round(el.getBoundingClientRect().bottom); }
export function install_long_press() {
  if (window.__long_press) return;
  window.__long_press = true;
  let timer = null;
  const clear = () => { if (timer) { clearTimeout(timer); timer = null; } };
  document.addEventListener('touchstart', (ev) => {
    clear();
    if (ev.touches.length !== 1) return;
    const touch = ev.touches[0];
    const target = ev.target && ev.target.closest ? ev.target.closest('[data-menu]') : null;
    if (!target) return;
    // A long press on a drag handle starts a drag (TK010), not the menu.
    if (ev.target.closest('.drag-handle')) return;
    timer = setTimeout(() => {
      timer = null;
      target.dispatchEvent(new MouseEvent('contextmenu', {
        bubbles: true, cancelable: true, clientX: touch.clientX, clientY: touch.clientY,
      }));
    }, 600);
  }, { passive: true });
  ['touchend', 'touchmove', 'touchcancel'].forEach((name) =>
    document.addEventListener(name, clear, { passive: true }));
}
const DISMISSED = 'reminders_dismissed';
function dismissed_list() {
  try { return JSON.parse(localStorage.getItem(DISMISSED) || '[]'); } catch (e) { return []; }
}
export function now_seconds() { return Math.floor(Date.now() / 1000); }
export function reminder_dismissed(key) { return dismissed_list().includes(key); }
export function dismiss_reminder(key) {
  try {
    const list = dismissed_list().filter((k) => k !== key);
    list.push(key);
    localStorage.setItem(DISMISSED, JSON.stringify(list.slice(-200)));
  } catch (e) {}
}
export function on_push_message(done) {
  window.__reminder_callback = done;
  if (window.__reminder_listener || !('serviceWorker' in navigator)) return;
  window.__reminder_listener = true;
  navigator.serviceWorker.addEventListener('message', () => {
    if (window.__reminder_callback) window.__reminder_callback();
  });
}
export function set_caret(el, pos) { if (el && el.setSelectionRange) el.setSelectionRange(pos, pos); }
export function caret(el) { return (el && el.selectionStart) || 0; }
export function text_selected() {
  const sel = window.getSelection ? window.getSelection() : null;
  return !!sel && !sel.isCollapsed && sel.toString().length > 0;
}
export function drag_start(ev, row) {
  const dt = ev.dataTransfer;
  if (!dt) return;
  // Firefox starts a drag only with data; the data itself is never read.
  dt.setData('text/plain', '');
  dt.effectAllowed = 'move';
  if (row && dt.setDragImage) dt.setDragImage(row, 16, 16);
}
export function allow_drop(ev) {
  ev.preventDefault();
  if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'move';
}
export function drop_target_at(x, y) {
  const el = document.elementFromPoint(x, y);
  if (!el || !el.closest) return '';
  if (el.closest('.drop-zone')) return 'zone';
  const row = el.closest('li');
  if (!row) {
    // Outside the rows: a phase section of an event view (EV007).
    const section = el.closest('.phase-section.drop-target');
    return section && section.dataset.phase ? 'phase:' + section.dataset.phase : '';
  }
  // The row, and the row it is nested in.
  const rows = [row, row.parentElement.closest('li')].filter(Boolean);
  const prefix = 'task-title-';
  return rows.map((row) => {
    // The row's own title button (not a nested subtask's) has the id task-title-<handle>.
    const title = row.querySelector(':scope > form > button.task-title');
    if (!title || !title.id.startsWith(prefix)) return '';
    return 'row:' + title.id.slice(prefix.length) + ' ' + row_part(row, y);
  }).filter(Boolean).join('\n');
}
export function row_part(row, y) {
  const top = row.getBoundingClientRect().top;
  const nested = row.querySelector(':scope > .subtask-list');
  const end = (nested || row).getBoundingClientRect()[nested ? 'top' : 'bottom'];
  return end > top ? (y - top) / (end - top) : 0;
}
export function has_left(ev) {
  return !(ev.relatedTarget && ev.currentTarget.contains(ev.relatedTarget));
}
export function focus_id(id) {
  requestAnimationFrame(() => {
    const el = document.getElementById(id);
    if (el && el.focus) el.focus();
  });
}
"#)]
    extern "C" {
        /// Writes the `tz` cookie when it is missing or different; true if it changed.
        pub fn sync_time_zone() -> bool;
        /// Opens the `<dialog>` as a modal (focus trap, backdrop, inert page) and
        /// remembers the focused element, which gets focus back on close.
        pub fn open_modal(el: &Element);
        /// Closes the `<dialog>` if it is open and returns focus to its opener.
        pub fn close_modal(el: &Element);
        /// Removes focus from the focused element, so its `blur` handler runs.
        pub fn blur_active();
        /// Asks for notification permission, registers `/sw.js` and subscribes to push
        /// with the public VAPID key `key`; calls `done` with `unsupported`, `denied`,
        /// `error`, `off` (this device was switched off and `force` is false), or
        /// `endpoint\np256dh\nauth`.
        #[wasm_bindgen(js_name = subscribe_push)]
        pub fn subscribe_push_js(key: &str, force: bool, done: &JsValue);
        /// Reads the browser's push state and calls `done` with `unsupported`,
        /// `denied`, `off`, `error`, or `on\nendpoint`.
        #[wasm_bindgen(js_name = push_status)]
        pub fn push_status_js(done: &JsValue);
        /// Unsubscribes this browser from push; calls `done` with `ok` or `error`.
        #[wasm_bindgen(js_name = unsubscribe_push)]
        pub fn unsubscribe_push_js(done: &JsValue);
        /// True when notifications were switched off on this device (`localStorage`).
        pub fn push_off() -> bool;
        /// Remembers that notifications were switched off (true) or on (false).
        pub fn set_push_off(off: bool);
        /// Registers the service worker `/sw.js` (APP008: the offline page). Does not
        /// ask for anything; a browser without service workers is left alone.
        pub fn register_worker();
        /// Registers `/sw-local.js` and gives it the files this page runs with, so the
        /// app opens without a connection (APP010).
        pub fn store_app(worker: &str);
        /// Changes the address of the page without loading it.
        pub fn replace_path(path: &str);
        /// Loads the page `path`.
        pub fn go(path: &str);
        /// The cookies of the page that scripts can read.
        pub fn cookies() -> String;
        /// The Unix seconds that `remember_time` stored under `name`; 0 if none.
        pub fn remembered_seconds(name: &str) -> f64;
        /// Stores the time now under `name` in this browser.
        pub fn remember_time(name: &str);
        /// Stores the theme cookie and sets `data-theme` on `<html>`; only the three
        /// fixed words are accepted.
        pub fn set_theme(value: &str);
        /// The `data-theme` of `<html>` (`system` when missing).
        pub fn document_theme() -> String;
        /// Remembers the focused element, which `restore_focus` gives focus back to.
        pub fn remember_focus();
        /// Returns focus to the element saved by `remember_focus`.
        pub fn restore_focus();
        /// Moves focus to the first item of the open context menu (after it was
        /// drawn), places it at window pixels `x`, `y` and keeps it inside the window.
        pub fn focus_menu(x: i32, y: i32);
        /// Moves focus to the next (1) or previous (-1) item of the menu.
        pub fn menu_step(menu: &Element, delta: i32);
        /// Left edge of an element in window pixels, for a menu opened by keyboard.
        pub fn anchor_x(el: &Element) -> i32;
        /// Bottom edge of an element in window pixels.
        pub fn anchor_y(el: &Element) -> i32;
        /// Turns a long press on an element with `data-menu` into a `contextmenu`
        /// event (touch devices that do not send one); installed once.
        pub fn install_long_press();
        /// True when the reminder `key` was dismissed in this browser.
        pub fn reminder_dismissed(key: &str) -> bool;
        /// The device's clock in Unix seconds.
        #[wasm_bindgen(js_name = now_seconds)]
        pub fn now_seconds_js() -> f64;
        /// Remembers in this browser that the reminder `key` was dismissed.
        pub fn dismiss_reminder(key: &str);
        /// Calls `done` whenever the service worker posts a push message to the page.
        #[wasm_bindgen(js_name = on_push_message)]
        pub fn on_push_message_js(done: &JsValue);
        /// Puts the text caret of an input or text area at `pos` (UTF-16 units).
        pub fn set_caret(el: &Element, pos: u32);
        /// The caret position of an input or text area (UTF-16 units).
        pub fn caret(el: &Element) -> u32;
        /// True when the owner has selected text on the page (a drag to copy, not a
        /// plain click).
        pub fn text_selected() -> bool;
        /// Moves focus to the element with id `id` after the next frame is drawn,
        /// so an element that a signal is just showing can take it.
        pub fn focus_id(id: &str);
        /// Starts an HTML drag of a task (TK010): empty drag data (needed by
        /// Firefox), the move effect, and the whole row `row` as the drag image.
        pub fn drag_start(ev: &leptos::web_sys::Event, row: &Element);
        /// Accepts a drop on the element under the pointer (`dragover`): prevents
        /// the default and sets the move effect.
        pub fn allow_drop(ev: &leptos::web_sys::Event);
        /// The drop target under window pixels `x`, `y` for a touch drag (TK010):
        /// `zone` over the "make it a task of its own" zone; over a row a line
        /// `row:<handle> <part>` for it, and one for the row it is nested in (the
        /// handle from the id `task-title-<handle>` of the row's own title button,
        /// the part from [`row_part`]); outside any
        /// row `phase:<word>` over a phase section with the class `drop-target`
        /// (EV007, from its `data-phase`), else empty.
        pub fn drop_target_at(x: i32, y: i32) -> String;
        /// How far down window pixel `y` is in a row without its nested list (TK017):
        /// 0 at the top, 1 at the bottom, more over the nested list.
        pub fn row_part(row: &Element, y: i32) -> f64;
        /// Whether a `dragleave` left the element it is handled on, and not only one
        /// inside it.
        pub fn has_left(ev: &leptos::web_sys::Event) -> bool;
    }
}

/// Subscribes this browser to push (permission, service worker, subscription) and
/// calls `done` once with the outcome: `unsupported`, `denied`, `error`, `off`, or
/// the three lines `endpoint`, `p256dh` and `auth`. `force` is true only for the
/// settings switch: without it a device that was switched off stays off (`off`).
#[cfg(feature = "hydrate")]
pub fn subscribe_push(key: &str, force: bool, done: impl FnOnce(String) + 'static) {
    let callback = wasm_bindgen::closure::Closure::once_into_js(done);
    imp::subscribe_push_js(key, force, &callback);
}

/// Reads this browser's push state and calls `done` once: `unsupported`,
/// `denied`, `off`, `error`, or `on` and the endpoint on a second line.
#[cfg(feature = "hydrate")]
pub fn push_status(done: impl FnOnce(String) + 'static) {
    let callback = wasm_bindgen::closure::Closure::once_into_js(done);
    imp::push_status_js(&callback);
}

/// Unsubscribes this browser from push and calls `done` once with `ok` or `error`.
#[cfg(feature = "hydrate")]
pub fn unsubscribe_push(done: impl FnOnce(String) + 'static) {
    let callback = wasm_bindgen::closure::Closure::once_into_js(done);
    imp::unsubscribe_push_js(&callback);
}

/// Calls `done` whenever the service worker posts a push message to the page (a
/// reminder just fired); the latest callback replaces earlier ones.
#[cfg(feature = "hydrate")]
pub fn on_push_message(done: impl Fn() + 'static) {
    let callback = wasm_bindgen::closure::Closure::<dyn Fn()>::new(done).into_js_value();
    imp::on_push_message_js(&callback);
}

/// The device's clock in Unix seconds; 0 on the server.
pub fn now_seconds() -> i64 {
    now_seconds_js() as i64
}

/// When `remember_time` was last called with `name`, in Unix seconds; 0 if never.
pub fn remembered_time(name: &str) -> i64 {
    remembered_seconds(name) as i64
}

/// Sets `open` to false when a pointer press lands outside every element that
/// `inside` returns (elements not drawn yet are `None`). Only listens while `open`
/// is true; the listener is removed with the component ("press outside").
#[cfg(feature = "hydrate")]
pub fn close_on_press_outside(
    open: leptos::prelude::RwSignal<bool>,
    inside: impl Fn() -> Vec<Option<leptos::web_sys::Element>> + 'static,
) {
    use leptos::{prelude::*, wasm_bindgen::JsCast, web_sys::Node};
    let handle = window_event_listener(leptos::ev::pointerdown, move |ev| {
        if !open.try_get_untracked().unwrap_or(false) {
            return;
        }
        let Some(target) = ev.target().and_then(|t| t.dyn_into::<Node>().ok()) else {
            return;
        };
        let pressed_inside = inside()
            .iter()
            .flatten()
            .any(|el| el.contains(Some(&target)));
        if !pressed_inside {
            open.set(false);
        }
    });
    on_cleanup(move || handle.remove());
}

/// While `open` is true, Escape sets it to false and does nothing else, wherever the
/// focus is: a dialog or popover around it stays open (the next Escape closes that
/// one). Then the focus goes to the first `.date-value` button in `field`. It listens
/// in the capture phase, before the elements around it see the key; the listener is
/// removed with the component.
#[cfg(feature = "hydrate")]
pub fn close_on_escape(
    open: leptos::prelude::RwSignal<bool>,
    field: impl Fn() -> Option<leptos::web_sys::Element> + 'static,
) {
    use leptos::{
        prelude::*,
        wasm_bindgen::{JsCast, closure::Closure},
        web_sys::{HtmlElement, KeyboardEvent},
    };
    let listener = Closure::<dyn Fn(KeyboardEvent)>::new(move |ev: KeyboardEvent| {
        if ev.key() != "Escape" || !open.try_get_untracked().unwrap_or(false) {
            return;
        }
        ev.prevent_default();
        ev.stop_propagation();
        open.set(false);
        let button = field().and_then(|el| el.query_selector(".date-value").ok().flatten());
        if let Some(button) = button.and_then(|el| el.dyn_into::<HtmlElement>().ok()) {
            let _ = button.focus();
        }
    });
    let _ = window().add_event_listener_with_callback_and_bool(
        "keydown",
        listener.as_ref().unchecked_ref(),
        true,
    );
    let listener = StoredValue::new_local(Some(listener));
    on_cleanup(move || {
        if let Some(listener) = listener.try_update_value(Option::take).flatten() {
            let _ = window().remove_event_listener_with_callback_and_bool(
                "keydown",
                listener.as_ref().unchecked_ref(),
                true,
            );
        }
    });
}

#[cfg(feature = "hydrate")]
pub use imp::*;

/// Server build: no browser, nothing to do.
#[cfg(not(feature = "hydrate"))]
mod noop {
    use leptos::web_sys::Element;

    /// No-op outside the browser.
    pub fn open_modal(_: &Element) {}
    /// No-op outside the browser.
    pub fn close_modal(_: &Element) {}
    /// No-op outside the browser.
    pub fn blur_active() {}
    /// No-op outside the browser.
    pub fn go(_: &str) {}
    /// No-op outside the browser.
    pub fn set_caret(_: &Element, _: u32) {}
    /// Always 0 outside the browser.
    pub fn caret(_: &Element) -> u32 {
        0
    }
    /// No-op outside the browser.
    pub fn subscribe_push(_: &str, _: bool, _: impl FnOnce(String) + 'static) {}
    /// No-op outside the browser.
    pub fn push_status(_: impl FnOnce(String) + 'static) {}
    /// No-op outside the browser.
    pub fn unsubscribe_push(_: impl FnOnce(String) + 'static) {}
    /// Never switched off outside the browser.
    pub fn push_off() -> bool {
        false
    }
    /// No-op outside the browser.
    pub fn set_push_off(_: bool) {}
    /// Always 0 outside the browser.
    pub fn remembered_seconds(_: &str) -> f64 {
        0.0
    }
    /// No-op outside the browser.
    pub fn remember_time(_: &str) {}
    /// No-op outside the browser.
    pub fn set_theme(_: &str) {}
    /// Always `system` outside the browser (the server reads the cookie itself).
    pub fn document_theme() -> String {
        "system".to_owned()
    }
    /// No-op outside the browser.
    pub fn remember_focus() {}
    /// No-op outside the browser.
    pub fn restore_focus() {}
    /// No-op outside the browser.
    pub fn focus_menu(_: i32, _: i32) {}
    /// No-op outside the browser.
    pub fn menu_step(_: &Element, _: i32) {}
    /// Always 0 outside the browser.
    pub fn anchor_x(_: &Element) -> i32 {
        0
    }
    /// Always 0 outside the browser.
    pub fn anchor_y(_: &Element) -> i32 {
        0
    }
    /// No-op outside the browser.
    pub fn install_long_press() {}
    /// Never dismissed outside the browser.
    pub fn reminder_dismissed(_: &str) -> bool {
        false
    }
    /// Always 0 outside the browser.
    pub fn now_seconds_js() -> f64 {
        0.0
    }
    /// No-op outside the browser.
    pub fn dismiss_reminder(_: &str) {}
    /// No-op outside the browser.
    pub fn on_push_message(_: impl Fn() + 'static) {}
    /// No-op outside the browser.
    pub fn focus_id(_: &str) {}
    /// No-op outside the browser.
    pub fn drag_start(_: &leptos::web_sys::Event, _: &Element) {}
    /// No-op outside the browser.
    pub fn allow_drop(_: &leptos::web_sys::Event) {}
    /// Never a target outside the browser.
    pub fn drop_target_at(_: i32, _: i32) -> String {
        String::new()
    }
    /// Always 0 outside the browser.
    pub fn row_part(_: &Element, _: i32) -> f64 {
        0.0
    }
    /// Always true outside the browser.
    pub fn has_left(_: &leptos::web_sys::Event) -> bool {
        true
    }
    /// Always false outside the browser.
    pub fn text_selected() -> bool {
        false
    }
    /// No-op outside the browser: there are no pointer presses on the server.
    pub fn close_on_press_outside(
        _: leptos::prelude::RwSignal<bool>,
        _: impl Fn() -> Vec<Option<Element>> + 'static,
    ) {
    }
    /// No-op outside the browser: there are no keys on the server.
    pub fn close_on_escape(
        _: leptos::prelude::RwSignal<bool>,
        _: impl Fn() -> Option<Element> + 'static,
    ) {
    }
}

#[cfg(not(feature = "hydrate"))]
pub use noop::*;

/// A flag that is false in the server HTML and turns true once the page is
/// hydrated (effects only run in the browser). Pages render it as `data-js` on
/// their layout, so the stylesheet hides the mobile pane and create form only
/// when JavaScript can show them again (`design/Home-Screen.md` "Mobile").
pub fn hydrated() -> leptos::prelude::ReadSignal<bool> {
    use leptos::prelude::*;
    let (read, write) = signal(false);
    Effect::new(move |_| write.set(true));
    read
}
