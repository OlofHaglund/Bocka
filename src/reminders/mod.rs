//! Reminders (TK006, `design/reminders.md`): browser push notifications and the
//! in-app popup for tasks that are due.
//!
//! [`api`] holds the server functions the page calls and compiles for both the
//! server and the browser. The rest is server-only: the SSRF-safe endpoint and key
//! rules in [`endpoint`], the VAPID key pair in [`keys`], the devices in [`store`], the
//! [`sender`] seam (the real Web Push client and a recording fake for tests) and
//! [`delivery`], which sends one notification to every device.

pub mod api;

#[cfg(feature = "ssr")]
pub mod delivery;
#[cfg(feature = "ssr")]
pub mod endpoint;
#[cfg(feature = "ssr")]
pub mod keys;
#[cfg(feature = "ssr")]
pub mod sender;
#[cfg(feature = "ssr")]
pub mod store;

#[cfg(all(test, feature = "ssr"))]
mod tests;
