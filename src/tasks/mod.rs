//! Tasks, tags, views, events and templates.
//!
//! The modules named `*_api` and [`api`] hold the server functions the pages call, and
//! compile for the server and the browser, like the input rules ([`validation`], [`tags`],
//! [`recurrence`], [`phases`], [`actions`], [`timers`], [`subtasks`]), the [`views`] and the
//! texts of error codes ([`messages`]). The rest is server-only: [`mod@book`] has the data
//! and what can be done with it, [`custom_views`], [`events`], [`templates`] and [`delay`]
//! more rules, and [`http`] the way from a request to the book.

pub mod action_api;
pub mod actions;
pub mod api;
pub mod delay_api;
pub mod delete_api;
pub mod event_api;
pub mod messages;
pub mod phases;
pub mod pin_api;
pub mod recurrence;
pub mod subtask_api;
pub mod subtasks;
pub mod tag_api;
pub mod tags;
pub mod template_api;
pub mod timer_api;
pub mod timers;
pub mod validation;
pub mod view_api;
pub mod views;

#[cfg(feature = "ssr")]
pub mod book;
pub mod completed_api;
#[cfg(feature = "ssr")]
pub mod custom_views;
#[cfg(feature = "ssr")]
pub mod delay;
#[cfg(feature = "ssr")]
pub mod error;
#[cfg(feature = "ssr")]
pub mod events;
#[cfg(feature = "ssr")]
pub mod http;
#[cfg(feature = "ssr")]
pub mod templates;
#[cfg(feature = "ssr")]
pub mod timezone;

#[cfg(all(test, feature = "ssr"))]
mod tests;
