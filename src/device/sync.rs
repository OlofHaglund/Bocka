//! Keeps the copy on this device and the server alike (`design/sync.md`): sends what waits
//! and takes over what comes back. The logic is in [`crate::sync::copy`]; here is when it
//! runs, the way to the server, and leaving (logout).

use std::cell::Cell;

use leptos::{logging::warn, task::spawn_local};
use wasm_bindgen::{JsCast, prelude::*};

use super::{calendar::Browser, storage, tabs};
use crate::{
    clock::{self, SECOND},
    pages::sync_state::{Connection, show},
    sync::{
        Answer, NoSession,
        copy::{self, Taken},
    },
    tasks::{book::Book, error::TaskError},
};

/// Between two looks at the server while nothing happens here.
const INTERVAL: i64 = 30 * SECOND;
/// Most requests in one go: each sends up to 100 changes.
const MAX_ROUNDS: usize = 50;
/// The name in this browser of a logout that was not finished.
const LEAVING: &str = "leaving";

#[wasm_bindgen(inline_js = r#"
// The status and the text of the answer; an error without a connection.
export async function post(body) {
  const response = await fetch('/sync', {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body, cache: 'no-store',
    redirect: 'error', signal: AbortSignal.timeout(60000),
  });
  return [response.status, await response.text()];
}
export function sleep(ms) { return new Promise((done) => setTimeout(done, ms)); }
export function is_visible() { return document.visibilityState === 'visible'; }
export function on_wake(wake) {
  window.addEventListener('focus', wake);
  window.addEventListener('online', wake);
  document.addEventListener('visibilitychange', () => { if (is_visible()) wake(); });
}
export function go(path) { window.location.replace(path); }
export function set_mark(name, on) {
  try { if (on) localStorage.setItem(name, '1'); else localStorage.removeItem(name); } catch (e) {}
}
export function has_mark(name) {
  try { return localStorage.getItem(name) === '1'; } catch (e) { return false; }
}
"#)]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn post(body: &str) -> Result<JsValue, JsValue>;
    async fn sleep(ms: i32);
    fn is_visible() -> bool;
    fn on_wake(wake: &JsValue);
    fn go(path: &str);
    fn set_mark(name: &str, on: bool);
    fn has_mark(name: &str) -> bool;
}

thread_local! {
    /// Requests are being made: a second row of them would only repeat the first.
    static IS_RUNNING: Cell<bool> = const { Cell::new(false) };
    /// Something happened meanwhile, so another request is needed.
    static IS_WANTED: Cell<bool> = const { Cell::new(false) };
    /// The zone was not sent yet since the page opened.
    static IS_OPENING: Cell<bool> = const { Cell::new(true) };
    /// When the last request was made.
    static LAST: Cell<i64> = const { Cell::new(0) };
    /// The copy can be shown; `None` until that is known.
    static IS_READY: Cell<Option<bool>> = const { Cell::new(None) };
    /// The device's data is being deleted: an answer that is still on its way must not bring
    /// it back.
    static IS_LEAVING: Cell<bool> = const { Cell::new(false) };
}

/// Starts it: now, and whenever the page is looked at or has a connection again.
pub fn start() {
    on_wake(&Closure::<dyn Fn()>::new(soon).into_js_value());
    spawn_local(async {
        if update_status().await {
            IS_READY.set(Some(true));
        }
        soon();
    });
}

/// Waits until there is a copy to work with. False when the first sync failed: a list
/// without the tasks would look as if they were gone.
pub async fn ready() -> bool {
    loop {
        if let Some(is_ready) = IS_READY.get() {
            return is_ready;
        }
        sleep(50).await;
    }
}

/// Syncs right away, or once more when it is already doing so.
pub fn soon() {
    IS_WANTED.set(true);
    if !IS_RUNNING.get() {
        spawn_local(all());
    }
}

/// Syncs when it is time: for the regular pass.
pub async fn if_due() -> Result<(), TaskError> {
    if !is_visible() || IS_RUNNING.get() || IS_LEAVING.get() {
        return Ok(());
    }
    let now = clock::now();
    let is_due = (now - LAST.get()).abs() >= INTERVAL;
    if is_due
        || super::run(
            false,
            move |book: &mut Book| Ok(book.has_overdue_timer(now)),
        )
        .await?
    {
        soon();
    }
    Ok(())
}

/// Makes requests until nothing is left to send.
async fn all() {
    if IS_RUNNING.replace(true) {
        return;
    }
    for _ in 0..MAX_ROUNDS {
        IS_WANTED.set(false);
        let has_more = match one().await {
            Ok(has_more) => has_more,
            Err(e) => {
                warn!("sync failed: {e}");
                show(|state| state.connection = Connection::Unreachable);
                if IS_READY.get().is_none() {
                    IS_READY.set(Some(false));
                }
                false
            }
        };
        if !has_more && !IS_WANTED.get() {
            break;
        }
    }
    IS_RUNNING.set(false);
}

/// One request and its answer; true when more is to be sent.
async fn one() -> Result<bool, TaskError> {
    if IS_LEAVING.get() {
        return Ok(false);
    }
    LAST.set(clock::now());
    let (zone, is_opening) = (super::calendar::zone(), IS_OPENING.get());
    let request = storage::run(true, move |tx| {
        copy::request(tx, clock::now(), &zone, is_opening)
    });
    let request = request.await?;
    let (asked, sent) = (request.cursor.clone(), request.ops.len());
    let body = serde_json::to_string(&request)
        .map_err(|_| TaskError::Internal("a request can't be written".into()))?;
    let connection = match send(&body).await {
        Some((200, text)) => match serde_json::from_str::<Answer>(&text) {
            Ok(answer) => {
                if IS_LEAVING.get() {
                    return Ok(false);
                }
                // A logout that failed: the session is alive.
                set_mark(LEAVING, false);
                IS_OPENING.set(false);
                let taken = storage::run(true, move |tx| {
                    copy::receive(tx, asked.as_ref(), answer, clock::now(), &Browser)
                });
                match taken.await? {
                    Taken::OtherData => Connection::OtherData,
                    Taken::Outdated => return Ok(true),
                    Taken::Copied(is_changed) => {
                        let was_ready = IS_READY.replace(Some(true));
                        show(|state| state.connection = Connection::Synced);
                        let is_left = update_status_and_count().await > 0;
                        if is_changed || was_ready == Some(false) {
                            tabs::show_here();
                        }
                        return Ok(is_left && sent > 0);
                    }
                }
            }
            // Something between here and the server answered.
            Err(_) => Connection::Unreachable,
        },
        Some((401, text)) => match serde_json::from_str::<NoSession>(&text) {
            Ok(NoSession { ended }) if ended || has_mark(LEAVING) => {
                leave().await;
                return Ok(false);
            }
            Ok(_) => Connection::LoginNeeded,
            Err(_) => Connection::Unreachable,
        },
        Some((409, _)) => Connection::OtherVersion,
        _ => Connection::Unreachable,
    };
    show(|state| state.connection = connection);
    let has_copy = update_status().await;
    IS_READY.set(Some(has_copy));
    Ok(false)
}

/// Sends a request; `None` without an answer.
async fn send(body: &str) -> Option<(u16, String)> {
    let answer: js_sys::Array = post(body).await.ok()?.dyn_into().ok()?;
    Some((answer.get(0).as_f64()? as u16, answer.get(1).as_string()?))
}

/// Shows how many changes wait and what was refused; true when there is a copy to work with.
async fn update_status() -> bool {
    let status = storage::run(false, |tx| Ok(copy::status(tx)?)).await;
    let status = status.unwrap_or_default();
    let has_copy = status.has_copy;
    show(|state| state.copy = status);
    has_copy
}

/// [`update_status`], and the number of waiting changes.
async fn update_status_and_count() -> usize {
    update_status().await;
    crate::pages::sync_state::get().copy.waiting
}

/// After a change on this device: shows it as waiting and sends it.
pub async fn changed() {
    update_status().await;
    soon();
}

/// Forgets the refused changes: the owner has seen them.
pub async fn forget_refused() {
    let forgotten = storage::run(true, |tx| Ok(copy::forget_refused(tx)?)).await;
    if let Err(e) = forgotten {
        warn!("cannot forget the refused changes: {e}");
    }
    update_status().await;
}

/// Replaces the data of this device with that of the server (the owner was asked).
pub async fn take_server_data() {
    if let Err(e) = storage::erase().await {
        warn!("cannot delete the data: {e}");
        return;
    }
    // So the next answer is shown, also when the server has nothing.
    IS_READY.set(Some(false));
    soon();
}

/// Deletes everything on this device and goes to the login page.
async fn leave() {
    IS_LEAVING.set(true);
    set_mark(LEAVING, true);
    match storage::erase().await {
        Ok(()) => set_mark(LEAVING, false),
        Err(e) => warn!("cannot delete the data: {e}"),
    }
    tabs::announce_erased();
    go("/login");
}

/// Why a logout did not happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// This many changes could not be sent and would be lost.
    Waiting(usize),
    /// The server can't be reached, so the session can't be ended.
    Unreachable,
}

/// Logs this device out: sends what waits, ends the session and deletes the data. With
/// `is_sure`, changes that can't be sent are lost. `endpoint` is this browser's push address.
pub async fn log_out(is_sure: bool, endpoint: String) -> Result<(), Refusal> {
    while IS_RUNNING.get() {
        sleep(50).await;
    }
    all().await;
    let waiting = update_status_and_count().await;
    if waiting > 0 && !is_sure {
        return Err(Refusal::Waiting(waiting));
    }
    // From here on the login page or the next sync finishes it, should the page be closed or
    // the answer be lost.
    set_mark(LEAVING, true);
    IS_LEAVING.set(true);
    let result = crate::auth::api::logout(Some(endpoint)).await;
    // The function answers with a redirect in any case; without a session it worked.
    if result.is_ok() && matches!(send("{}").await, Some((401, _))) {
        leave().await;
        return Ok(());
    }
    IS_LEAVING.set(false);
    Err(Refusal::Unreachable)
}

/// On the login page: finishes a logout that was interrupted, and deletes the data when the
/// session was ended from elsewhere.
pub async fn clean_up_at_login() {
    // With a session this page would not have been shown.
    let must_erase = has_mark(LEAVING) || {
        let status = storage::run(false, |tx| Ok(copy::status(tx)?)).await;
        let has_copy = status.is_ok_and(|status| status.device.is_some());
        has_copy
            && matches!(send("{}").await, Some((401, text))
                if serde_json::from_str(&text).is_ok_and(|no: NoSession| no.ended))
    };
    if must_erase {
        match storage::erase().await {
            Ok(()) => set_mark(LEAVING, false),
            Err(e) => warn!("cannot delete the data: {e}"),
        }
    }
}
