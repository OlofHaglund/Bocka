//! The page side of deleting (TK007, VL003, `design/deleting.md`): the state both
//! pages share, the "Task deleted. Undo" banner and the confirmation dialog for a
//! view or an event.
//!
//! A task is deleted at once (no confirmation) and the banner offers Undo for 10
//! seconds; the undo token lives only in this page's memory (never in the URL or a
//! log). A view or event is deleted after a confirmation dialog whose text holds
//! the name as a text node. Failures are shown by their code through the fixed
//! message table.

use std::time::Duration;

use leptos::{prelude::*, task::spawn_local};
use leptos_router::{NavigateOptions, hooks::use_navigate};

use super::{context_menu::MenuTarget, dialog::Modal};
use crate::tasks::{
    api::error_code,
    delete_api::{delete_event, delete_task, delete_view, undo_delete_task},
    messages::task_error_message,
};

/// How long the undo banner stays.
const BANNER_SECS: u64 = 10;

/// What the banner shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Banner {
    /// "Task deleted. Undo", with the undo token.
    Undo(String),
    /// A failure, by error code.
    Failed(String),
}

/// The deleting state of a page. `refresh` is the page's counter that makes its
/// list (or pane) fetch again.
#[derive(Clone, Copy)]
pub struct Deleting {
    /// The banner, if any.
    banner: RwSignal<Option<Banner>>,
    /// The view or event waiting for confirmation.
    confirm: RwSignal<Option<MenuTarget>>,
    /// Whether the confirmation dialog is open.
    confirm_open: RwSignal<bool>,
    /// Bumped whenever the data behind the page changed.
    refresh: RwSignal<u32>,
}

impl Deleting {
    /// Nothing pending. `refresh` is the page's refetch counter.
    pub fn new(refresh: RwSignal<u32>) -> Self {
        Self {
            banner: RwSignal::new(None),
            confirm: RwSignal::new(None),
            confirm_open: RwSignal::new(false),
            refresh,
        }
    }

    /// The menu's "Delete": a task is deleted at once, a view or event asks first.
    pub fn request(self, target: MenuTarget) {
        match target {
            MenuTarget::Task { id, .. } => self.delete_task(id),
            // A tag has its own dialog (TA004, `tag_dialogs`).
            MenuTarget::Tag { .. } => {}
            other => {
                self.confirm.set(Some(other));
                self.confirm_open.set(true);
            }
        }
    }

    /// Deletes the task and shows the undo banner (or the failure).
    pub fn delete_task(self, handle: String) {
        spawn_local(async move {
            match delete_task(handle).await {
                Ok(token) => self.show(Banner::Undo(token)),
                Err(e) => self.show(Banner::Failed(error_code(&e))),
            }
            self.refresh.update(|n| *n += 1);
        });
    }

    /// Shows a banner and hides it after [`BANNER_SECS`] unless it was replaced.
    fn show(self, banner: Banner) {
        self.banner.set(Some(banner.clone()));
        set_timeout(
            move || {
                if self.banner.get_untracked().as_ref() == Some(&banner) {
                    self.banner.set(None);
                }
            },
            Duration::from_secs(BANNER_SECS),
        );
    }

    /// Calls the undo with the banner's token.
    fn undo(self, token: String) {
        self.banner.set(None);
        spawn_local(async move {
            match undo_delete_task(token).await {
                Ok(()) => {}
                Err(e) => self.show(Banner::Failed(error_code(&e))),
            }
            self.refresh.update(|n| *n += 1);
        });
    }
}

/// The banner at the bottom of the window: "Task deleted." with an Undo button, or
/// the error text. A status message, announced politely.
#[component]
pub fn UndoBanner(deleting: Deleting) -> impl IntoView {
    move || {
        deleting.banner.get().map(|banner| match banner {
            Banner::Undo(token) => view! {
                <p class="undo-banner" role="status">
                    "Task deleted."
                    <button type="button" class="secondary"
                        on:click=move |_| deleting.undo(token.clone())>"Undo"</button>
                </p>
            }
            .into_any(),
            Banner::Failed(code) => view! {
                <p class="undo-banner failed" role="alert">{task_error_message(&code)}</p>
            }
            .into_any(),
        })
    }
}

/// The confirmation dialog "Delete view <name>?" with Delete and Cancel. `current`
/// is the canonical value of the view being shown: deleting it goes to Today, any
/// other deletion just refreshes the pane.
#[component]
pub fn ConfirmDeleteView(
    deleting: Deleting,
    #[prop(into)] current: Signal<String>,
) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        if deleting.confirm_open.get() {
            error.set(None);
        }
    });
    let confirm = move |target: MenuTarget| {
        let navigate = use_navigate();
        spawn_local(async move {
            let (value, result) = match target {
                MenuTarget::View { id, .. } => (format!("custom:{id}"), delete_view(id).await),
                MenuTarget::Event { id, .. } => (format!("event:{id}"), delete_event(id).await),
                MenuTarget::Task { .. } | MenuTarget::Tag { .. } => return,
            };
            match result {
                Ok(()) => {
                    deleting.confirm_open.set(false);
                    if current.get_untracked() == value {
                        navigate("/?view=today", NavigateOptions::default());
                    }
                }
                Err(e) => error.set(Some(error_code(&e))),
            }
            deleting.refresh.update(|n| *n += 1);
        });
    };
    view! {
        <Modal open=deleting.confirm_open label="Delete view" inner_open=Signal::derive(|| false)>
            {move || deleting.confirm.get().map(|target| {
                let name = match &target {
                    MenuTarget::View { name, .. } | MenuTarget::Event { name, .. } => name.clone(),
                    MenuTarget::Task { .. } | MenuTarget::Tag { .. } => String::new(),
                };
                view! {
                    <h2 class="confirm-text">{format!("Delete view {name}?")}</h2>
                    {move || error.get().map(|code| view! {
                        <p class="error-banner" role="alert">{task_error_message(&code)}</p>
                    })}
                    <div class="confirm-actions">
                        <button type="button" class="danger"
                            on:click=move |_| confirm(target.clone())>"Delete"</button>
                        <button type="button" class="secondary"
                            on:click=move |_| deleting.confirm_open.set(false)>"Cancel"</button>
                    </div>
                }
            })}
        </Modal>
    }
}
