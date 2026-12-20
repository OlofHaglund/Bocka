//! Reminders (TK006, `design/reminders.md`): browser push notifications and the
//! in-app popup for tasks that are due.
//!
//! [`api`] holds the server functions the page calls and compiles for both the
//! server and the browser. The rest is server-only: the SSRF-safe endpoint and key
//! rules in [`endpoint`], the VAPID key pair in [`keys`], subscriptions and the
//! due list in [`store`], the [`sender`] seam (the real Web Push client and a
//! recording fake for tests) and the [`scheduler`] that sends the reminders; [`outbox`] sends the notifications of actions
//! (TK014).

pub mod api;

#[cfg(feature = "ssr")]
pub mod endpoint;
#[cfg(feature = "ssr")]
pub mod keys;
#[cfg(feature = "ssr")]
pub mod outbox;
#[cfg(feature = "ssr")]
pub mod scheduler;
#[cfg(feature = "ssr")]
pub mod sender;
#[cfg(feature = "ssr")]
pub mod store;

#[cfg(all(test, feature = "ssr"))]
mod tests;
