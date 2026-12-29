//! Bocka: a self-hosted to-do list web application.
//!
//! The UI in [`app`] is compiled twice: into the server binary (`ssr`
//! feature), which renders HTML, and into WebAssembly (`hydrate` feature),
//! which makes that HTML interactive in the browser. Server-only modules are
//! gated behind `ssr` so they never end up in the browser bundle.

// Leptos views become deeply nested types; the home page exceeds the default.
#![recursion_limit = "256"]

pub mod app;
pub mod auth;
pub mod pages;
pub mod reminders;
pub mod tasks;
pub mod theme;

#[cfg(feature = "ssr")]
pub mod background;
#[cfg(feature = "ssr")]
pub mod backup;
#[cfg(feature = "ssr")]
pub mod clock;
#[cfg(feature = "ssr")]
pub mod config;
#[cfg(feature = "ssr")]
pub mod db;
#[cfg(feature = "ssr")]
pub mod docs;
#[cfg(feature = "ssr")]
pub mod health;
#[cfg(feature = "ssr")]
pub mod router;
#[cfg(feature = "ssr")]
pub mod security_headers;
#[cfg(feature = "ssr")]
pub mod storage;

/// Browser entry point: attaches the Leptos runtime to the server-rendered page.
#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    use crate::app::App;
    console_error_panic_hook::set_once();
    leptos::mount::hydrate_body(App);
    pages::browser::register_worker();
}
