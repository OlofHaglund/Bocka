//! Backup and restore on the device: the same file and the same checks as on the server
//! ([`crate::backup`]).

use js_sys::Uint8Array;
use wasm_bindgen::{JsCast, prelude::*};

use super::{now, run, storage};
use crate::{
    backup::{
        book::{Counts, export, restore as restore_checked},
        check::check,
        format,
    },
    clock,
};

/// Largest file that is restored, as on the server.
const RESTORE_LIMIT_BYTES: f64 = 8.0 * 1024.0 * 1024.0;

#[wasm_bindgen(inline_js = r#"
export function save_file(name, bytes) {
  const url = URL.createObjectURL(new Blob([bytes], { type: 'application/json' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = name;
  link.click();
  // The browser needs the address until it has started saving.
  setTimeout(() => URL.revokeObjectURL(url), 60000);
}
// The bytes of the chosen file; null without one, false when it is too large.
export async function chosen_file(id, limit) {
  const file = document.getElementById(id)?.files?.[0];
  if (!file) return null;
  if (file.size > limit) return false;
  return new Uint8Array(await file.arrayBuffer());
}
// Both false in a browser without this.
export async function persisted() { return (await navigator.storage?.persisted?.()) ?? false; }
export async function persist() { return (await navigator.storage?.persist?.()) ?? false; }
"#)]
extern "C" {
    fn save_file(name: &str, bytes: &[u8]);
    #[wasm_bindgen(catch)]
    async fn chosen_file(id: &str, limit: f64) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn persisted() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn persist() -> Result<JsValue, JsValue>;
}

/// Makes the backup and hands it to the browser as a download. The error is a code.
pub async fn download() -> Result<(), &'static str> {
    let file = run(false, |book| export(book, now()));
    let file = file.await.map_err(|e| {
        leptos::logging::warn!("backup export failed: {e}");
        e.code()
    })?;
    save_file(&format!("bocka-backup-{}.json", file.file_date), &file.json);
    Ok(())
}

/// Replaces everything with the file chosen in the field `id`, after checking all of it.
/// The error is a code, and then nothing was changed.
pub async fn restore(id: &str) -> Result<Counts, &'static str> {
    let file = chosen_file(id, RESTORE_LIMIT_BYTES).await;
    let file = file.map_err(|_| "backup_json")?;
    if file == JsValue::FALSE {
        return Err("backup_large");
    }
    let bytes: Uint8Array = file.dyn_into().map_err(|_| "backup_json")?;
    let checked = format::parse(&bytes.to_vec())
        .and_then(|backup| check(&backup, clock::now() / clock::SECOND))
        .map_err(|e| {
            leptos::logging::warn!("restore refused: {}", e.describe());
            e.code
        })?;
    let restored = storage::run(true, move |memory| restore_checked(memory, &checked, now()));
    let (_, after) = restored.await.map_err(|e| {
        leptos::logging::warn!("restore failed, nothing changed: {e}");
        e.code()
    })?;
    Ok(after)
}

/// Whether the browser has promised not to clear the data on its own.
pub async fn is_kept() -> bool {
    persisted().await.is_ok_and(|kept| kept.is_truthy())
}

/// Asks the browser for that promise; some ask the user.
pub async fn keep() -> bool {
    persist().await.is_ok_and(|kept| kept.is_truthy())
}
