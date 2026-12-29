//! Tasks, tags, views and events (user stories TK001 create task, TK002 list tasks, TK003
//! check tasks, TK004 edit tasks, TK005 description, TA001 add tags, TA002 click
//! tags, VL001 views, VL002 create view, EV001 create event, TK007 delete tasks, VL003 delete view,
//! TK011 delay task, TK008 task templates, EV002 event templates, TK009 subtasks, TK012 actions in [`actions`], [`action_api`] and
//! [`action_store`], titles changed by them in [`title_store`] (TK014), TK013 timers in [`timers`], [`timer_api`] and [`timer_store`]).
//!
//! [`api`], [`tag_api`], [`view_api`], [`event_api`], [`delete_api`], [`delay_api`] and [`template_api`] hold the server functions the pages
//! calls and compile for both the server and the browser; [`messages`] maps error
//! codes to texts, [`views`] is the `View` enum and [`tags`] and [`validation`]
//! are the pure input rules (also used by the browser), as are [`recurrence`] (rules
//! of recurring tasks and their next-date arithmetic), [`phases`] (event phases) and [`subtasks`] (subtask rules); [`subtask_api`] holds
//! `create_subtask`. The rest is server-only:
//! custom-view rules, the database use cases (create and check in [`service`],
//! listing in [`list`], editing in [`edit`], event phases in [`phase_store`], subtasks in [`subtask_store`], deleting and undo in [`delete`], delaying in [`delay`], recurrence rows in [`recur_store`], tags in [`tag_store`], custom views
//! in [`view_store`], events in [`event_store`] with their rules in [`events`], templates in
//! [`template_store`] with their rules in [`templates`]) and HTTP glue.

pub mod action_api;
pub mod actions;
pub mod api;
pub mod delay_api;
pub mod delete_api;
pub mod event_api;
pub mod messages;
#[cfg(feature = "ssr")]
pub mod old_events;
pub mod phases;
pub mod pin_api;
#[cfg(feature = "ssr")]
pub mod pin_store;
pub mod recurrence;
pub mod subtask_api;
pub mod subtasks;
pub mod tag_api;
#[cfg(feature = "ssr")]
pub mod tag_edit;
pub mod tags;
pub mod template_api;
pub mod timer_api;
pub mod timers;
pub mod validation;
pub mod view_api;
pub mod views;

#[cfg(feature = "ssr")]
pub mod action_store;
#[cfg(feature = "ssr")]
pub mod book;
#[cfg(feature = "ssr")]
pub mod completed;
pub mod completed_api;
#[cfg(feature = "ssr")]
pub mod custom_views;
#[cfg(feature = "ssr")]
pub mod delay;
#[cfg(feature = "ssr")]
pub mod delete;
#[cfg(feature = "ssr")]
pub mod edit;
#[cfg(feature = "ssr")]
pub mod error;
#[cfg(feature = "ssr")]
pub mod event_pause;
#[cfg(feature = "ssr")]
pub mod event_store;
#[cfg(feature = "ssr")]
pub mod events;
#[cfg(feature = "ssr")]
pub mod http;
#[cfg(feature = "ssr")]
pub mod list;
#[cfg(feature = "ssr")]
pub mod phase_store;
#[cfg(feature = "ssr")]
pub mod recur_store;
#[cfg(feature = "ssr")]
pub mod service;
#[cfg(feature = "ssr")]
pub mod subtask_store;
#[cfg(feature = "ssr")]
pub mod tag_store;
#[cfg(feature = "ssr")]
pub mod template_store;
#[cfg(feature = "ssr")]
pub mod templates;
#[cfg(feature = "ssr")]
pub mod timer_store;
#[cfg(feature = "ssr")]
pub mod timezone;
#[cfg(feature = "ssr")]
pub mod title_store;
#[cfg(feature = "ssr")]
pub mod view_store;

#[cfg(all(test, feature = "ssr"))]
mod tests;
