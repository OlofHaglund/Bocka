//! Random bytes that can't be guessed, from the operating system or the browser.

/// Fills `bytes`. The error says what failed.
#[cfg(feature = "ssr")]
pub(crate) fn fill(bytes: &mut [u8]) -> Result<(), String> {
    getrandom::fill(bytes).map_err(|e| e.to_string())
}

/// Fills `bytes`. The error says what failed.
#[cfg(all(feature = "hydrate", not(feature = "ssr")))]
pub(crate) fn fill(bytes: &mut [u8]) -> Result<(), String> {
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(catch, js_namespace = crypto, js_name = getRandomValues)]
        fn get_random_values(bytes: &mut [u8]) -> Result<JsValue, JsValue>;
    }
    get_random_values(bytes)
        .map(|_| ())
        .map_err(|_| "crypto.getRandomValues".to_owned())
}

/// Without a server or a browser there is no source.
#[cfg(not(any(feature = "ssr", feature = "hydrate")))]
pub(crate) fn fill(_: &mut [u8]) -> Result<(), String> {
    Err("no source".to_owned())
}
