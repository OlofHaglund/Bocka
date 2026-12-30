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
pub mod backup;
pub mod clock;
#[cfg(feature = "hydrate")]
pub mod device;
pub mod pages;
pub(crate) mod random;
pub mod reminders;
pub mod storage;
pub mod sync;
pub mod tasks;
pub mod theme;

#[cfg(feature = "ssr")]
pub mod background;
#[cfg(feature = "ssr")]
pub mod config;
#[cfg(feature = "ssr")]
pub mod docs;
#[cfg(feature = "ssr")]
pub mod health;
#[cfg(feature = "ssr")]
pub mod router;
#[cfg(feature = "ssr")]
pub mod security_headers;

/// Browser entry point: attaches the Leptos runtime to the server-rendered page.
#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    use crate::app::App;
    console_error_panic_hook::set_once();
    if device::is_here() {
        device::start();
    } else {
        // The page after the login is another document: it works on the copy.
        let _ = leptos::server_fn::redirect::set_redirect_hook(pages::browser::go);
        leptos::mount::hydrate_body(App);
        pages::browser::register_worker();
        leptos::task::spawn_local(device::sync::clean_up_at_login());
    }
}
