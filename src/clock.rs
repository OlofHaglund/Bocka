//! The time as the storage keeps it (`design/storage.md`): microseconds since 1970, UTC.

/// One second.
pub const SECOND: i64 = 1_000_000;
/// One minute.
pub const MINUTE: i64 = 60 * SECOND;
/// One day of 24 hours.
pub const DAY: i64 = 24 * 60 * MINUTE;

/// The time now. A clock set before 1970 counts as 1970.
#[cfg(target_arch = "wasm32")]
pub fn now() -> i64 {
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = Date, js_name = now)]
        fn date_now() -> f64;
    }
    (date_now().max(0.0) as i64) * (SECOND / 1000)
}

/// The time now. A clock set before 1970 counts as 1970.
#[cfg(not(target_arch = "wasm32"))]
pub fn now() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_micros() as i64)
}
