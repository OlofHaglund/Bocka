//! The owner's login: first-run setup (AU006), login (AU002), sessions (AU003),
//! change password (AU007) and the command-line reset (AU008). The instance has
//! one owner and one password; there are no accounts.
//!
//! [`api`] holds the server functions the UI calls and compiles for both the
//! server and the browser. Everything else is server-only: input validation,
//! password hashing, throttling, session storage and the HTTP helpers.

pub mod api;
pub mod messages;

#[cfg(feature = "ssr")]
pub mod cli;
#[cfg(feature = "ssr")]
pub mod error;
#[cfg(feature = "ssr")]
pub mod http;
#[cfg(feature = "ssr")]
pub mod instance;
#[cfg(feature = "ssr")]
pub mod middleware;
#[cfg(feature = "ssr")]
pub mod password;
#[cfg(feature = "ssr")]
pub mod request;
#[cfg(feature = "ssr")]
pub mod service;
#[cfg(feature = "ssr")]
pub mod session;
#[cfg(feature = "ssr")]
pub mod throttle;
#[cfg(feature = "ssr")]
pub mod validation;

// `pub(crate)` so the task tests share the HTTP harness in `tests::harness`.
#[cfg(all(test, feature = "ssr"))]
pub(crate) mod tests;
