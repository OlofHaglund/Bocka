//! TODO-list web application.
//!
//! The UI in [`app`] is compiled twice: into the server binary (`ssr`
//! feature), which renders HTML, and into WebAssembly (`hydrate` feature),
//! which makes that HTML interactive in the browser. Server-only modules are
//! gated behind `ssr` so they never end up in the browser bundle.

pub mod app;

#[cfg(feature = "ssr")]
pub mod config;
#[cfg(feature = "ssr")]
pub mod db;
#[cfg(feature = "ssr")]
pub mod health;

/// Browser entry point: attaches the Leptos runtime to the server-rendered page.
#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    use crate::app::App;
    console_error_panic_hook::set_once();
    leptos::mount::hydrate_body(App);
}
