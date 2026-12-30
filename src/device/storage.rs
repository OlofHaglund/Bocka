//! The data in IndexedDB (`design/storage.md` "On a device"): one store with the text of
//! every record under `[table, key]`.
//!
//! Reading, the rules and saving happen in one transaction, without waiting in between. So
//! two tabs never work on the same data at once, and a change is saved whole or not at all:
//! IndexedDB would save the first half of one that was left without ending it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use js_sys::Array;
use wasm_bindgen::{JsCast, JsValue, prelude::*};
use wasm_bindgen_futures::JsFuture;

use crate::{
    storage::{
        StorageError,
        memory::{Change, Memory},
    },
    sync::copy::DEVICE_TABLES,
    tasks::{book::TABLES, error::TaskError},
};

/// The version of the stored records. A higher one was written by a newer app.
const FORMAT: &str = "1";

#[wasm_bindgen(inline_js = r#"
const NAME = 'bocka';
const STORE = 'records';
let opening = null;
function open() {
  opening ??= new Promise((resolve, reject) => {
    const request = indexedDB.open(NAME, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    request.onerror = () => reject(request.error);
    request.onsuccess = () => {
      const db = request.result;
      // Another tab with a newer version, or the browser, needs it closed.
      db.onversionchange = () => { db.close(); opening = null; };
      db.onclose = () => { opening = null; };
      resolve(db);
    };
  }).catch((e) => { opening = null; throw e; });
  return opening;
}
// Calls work(keys, texts) with everything stored; it returns [[key, text or null], ...] to
// save, or null to leave all as it is.
export async function transaction(writes, work) {
  const db = await open();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, writes ? 'readwrite' : 'readonly', { durability: 'strict' });
    const store = tx.objectStore(STORE);
    let failure = null;
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(failure ?? tx.error);
    const keys = store.getAllKeys();
    const texts = store.getAll();
    texts.onsuccess = () => {
      try {
        for (const [key, text] of work(keys.result, texts.result) ?? []) {
          if (text === null) store.delete(key); else store.put(text, key);
        }
      } catch (e) {
        failure = e;
        tx.abort();
      }
    };
  });
}
// Deletes everything that is stored.
export async function clear() {
  const db = await open();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, 'readwrite', { durability: 'strict' });
    tx.objectStore(STORE).clear();
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(tx.error);
  });
}
"#)]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn clear() -> Result<(), JsValue>;
    #[wasm_bindgen(catch)]
    fn transaction(writes: bool, work: &JsValue) -> Result<js_sys::Promise, JsValue>;
}

/// A failure of the browser. Only its name, such as `QuotaExceededError`.
fn failed(error: &JsValue) -> TaskError {
    let name = js_sys::Reflect::get(error, &"name".into()).ok();
    let name = name.and_then(|name| name.as_string());
    StorageError::Failed(name.unwrap_or_else(|| "IndexedDB".into())).into()
}

/// The names of the tables a [`Memory`] is filled with.
fn table(name: &str) -> Option<&'static str> {
    let mut tables = TABLES.into_iter().chain(DEVICE_TABLES);
    tables.find(|t| *t == name)
}

/// Fills a [`Memory`]; tables that this version doesn't know are left alone.
fn load(keys: &Array, texts: &Array) -> Result<Memory, StorageError> {
    let mut memory = Memory::default();
    for (key, text) in keys.iter().zip(texts.iter()) {
        let key: Array = key.unchecked_into();
        let (name, key) = (key.get(0).as_string(), key.get(1).as_string());
        let (Some(name), Some(key), Some(text)) = (name, key, text.as_string()) else {
            return Err(StorageError::Corrupt("records"));
        };
        if name == "format" && text != FORMAT {
            return Err(StorageError::NewerFormat);
        }
        if let Some(table) = table(&name) {
            memory.load(table, key, text);
        }
    }
    Ok(memory)
}

/// Runs `work` on everything that is stored, and saves what it changed if `writes` is true
/// and it succeeds.
pub async fn run<O: 'static>(
    writes: bool,
    work: impl FnOnce(&mut Memory) -> Result<O, TaskError> + 'static,
) -> Result<O, TaskError> {
    let answer = Rc::new(RefCell::new(None));
    let into = answer.clone();
    // The other tabs show the tasks, not the state of the sync.
    let has_changes = Rc::new(Cell::new(false));
    let saves = has_changes.clone();
    let work = Closure::once(move |keys: Array, texts: Array| -> JsValue {
        let is_new = keys.length() == 0;
        let mut changes = Array::new();
        let result = load(&keys, &texts)
            .map_err(TaskError::from)
            .and_then(|mut memory| {
                let answer = work(&mut memory)?;
                let changed = memory.into_changes();
                let is_shown = |((table, _), _): &Change| TABLES.contains(table);
                saves.set(writes && changed.iter().any(is_shown));
                changes = changed.into_iter().map(entry).collect();
                Ok(answer)
            });
        if result.is_ok() && is_new && changes.length() > 0 {
            changes.push(&entry((("format", String::new()), Some(FORMAT.into()))));
        }
        *into.borrow_mut() = Some(result);
        if writes {
            changes.into()
        } else {
            JsValue::NULL
        }
    });
    let saved = match transaction(writes, work.as_ref()) {
        Ok(promise) => JsFuture::from(promise).await,
        Err(e) => Err(e),
    };
    saved.map_err(|e| failed(&e))?;
    if has_changes.get() {
        super::tabs::announce();
    }
    let answer = answer.borrow_mut().take();
    answer.unwrap_or_else(|| Err(StorageError::Failed("no answer".into()).into()))
}

/// Deletes everything on this device.
pub async fn erase() -> Result<(), TaskError> {
    clear().await.map_err(|e| failed(&e))
}

/// A change as JavaScript takes it: `[[table, key], text or null]`.
fn entry(((table, key), text): Change) -> JsValue {
    let place = Array::of2(&table.into(), &key.into());
    let text = text.map_or(JsValue::NULL, JsValue::from);
    Array::of2(&place, &text).into()
}
