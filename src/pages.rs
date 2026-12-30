//! Pages: first-run setup and login. The home page (tasks) is in [`home`], the
//! settings page (backup, restore, change password, notifications, theme, log out)
//! in [`settings`], the templates page (TK008, EV002) in [`templates`].
//!
//! Forms are [`ActionForm`]s: a normal POST without JavaScript, a fetch when
//! hydrated. Errors arrive as an `?error=<code>` query parameter and are shown
//! from a fixed message table, so no request data is ever echoed back.

use leptos::{form::ActionForm, html, prelude::*};
use leptos_router::hooks::use_query_map;

use crate::auth::{
    api::{Login, Setup},
    messages::error_message,
};

mod actions;
pub mod browser;
mod call_form;
mod completed;
mod connecting;
mod context_menu;
pub mod date_picker;
mod delaying;
mod deleting;
mod dialog;
mod event_dialog;
mod home;
mod left_pane;
mod local;
pub mod markdown;
mod notifications;
mod old_events;
mod pause_list;
mod pinning;
pub mod reminders;
mod settings;
mod subtasks;
mod sync_notice;
pub mod sync_state;
mod tag_chips;
mod tag_dialogs;
mod tag_suggest;
mod task_choice;
mod task_dialog;
mod task_rows;
mod template_dialogs;
mod template_lines;
mod template_menu;
mod templates;
mod timers;
mod view_dialog;

pub use home::HomePage;
pub use settings::SettingsPage;
pub use templates::TemplatesPage;

/// Centred card with the app name and a page title.
#[component]
fn AuthCard(title: &'static str, children: Children) -> impl IntoView {
    view! {
        <div class="auth-card">
            <h1>"Bocka"</h1>
            <h2>{title}</h2>
            {children()}
        </div>
    }
}

/// Red alert banner for the `?error=` code in the URL; renders nothing without one.
#[component]
fn ErrorBanner() -> impl IntoView {
    let query = use_query_map();
    move || {
        query.read().get("error").map(|code| {
            view! { <p class="error-banner" role="alert">{error_message(&code)}</p> }
        })
    }
}

/// Clears the password fields after every answer to their form (hydrated only).
/// `answers` is the form action's version, which each answer changes, also the same
/// error twice in a row. Not when the page opens: that would throw away a password
/// typed while the page was still loading.
fn clear_on_answer(answers: impl Fn() -> usize + 'static, fields: Vec<NodeRef<html::Input>>) {
    Effect::new(move |opened: Option<()>| {
        answers();
        if opened.is_none() {
            return;
        }
        for field in &fields {
            if let Some(input) = field.get_untracked() {
                input.set_value("");
            }
        }
    });
}

/// The hidden, fixed `username` field that lets password managers store the
/// single owner password; the server ignores it.
#[component]
fn UsernameField() -> impl IntoView {
    view! {
        <input type="text" name="username" value="owner" autocomplete="username"
            class="visually-hidden" aria-hidden="true" readonly tabindex="-1"/>
    }
}

/// `/setup`: choose the password of a fresh instance (AU006).
#[component]
pub fn SetupPage() -> impl IntoView {
    let action = ServerAction::<Setup>::new();
    let password = NodeRef::<html::Input>::new();
    let repeat = NodeRef::<html::Input>::new();
    clear_on_answer(move || action.version().get(), vec![password, repeat]);
    view! {
        <AuthCard title="Set up Bocka">
            <ErrorBanner/>
            <p>"Choose the password that protects this instance."</p>
            <ActionForm action=action>
                <UsernameField/>
                <label for="password">"Password"</label>
                <input id="password" name="password" type="password"
                    autocomplete="new-password" required minlength="12" maxlength="128"
                    aria-describedby="password-hint" node_ref=password autofocus/>
                <p id="password-hint" class="muted">"At least 12 characters."</p>
                <label for="repeat">"Repeat password"</label>
                <input id="repeat" name="repeat" type="password"
                    autocomplete="new-password" required minlength="12" maxlength="128"
                    node_ref=repeat/>
                <button type="submit" disabled=move || action.pending().get()>
                    {move || if action.pending().get() { "Saving…" } else { "Save password" }}
                </button>
            </ActionForm>
        </AuthCard>
    }
}

/// `/login`: password form (AU002).
#[component]
pub fn LoginPage() -> impl IntoView {
    let action = ServerAction::<Login>::new();
    let password = NodeRef::<html::Input>::new();
    clear_on_answer(move || action.version().get(), vec![password]);
    view! {
        <AuthCard title="Log in">
            <ErrorBanner/>
            <ActionForm action=action>
                <UsernameField/>
                <label for="password">"Password"</label>
                <input id="password" name="password" type="password" autocomplete="current-password"
                    required maxlength="128" node_ref=password autofocus/>
                <button type="submit" disabled=move || action.pending().get()>
                    {move || if action.pending().get() { "Logging in…" } else { "Log in" }}
                </button>
            </ActionForm>
        </AuthCard>
    }
}
