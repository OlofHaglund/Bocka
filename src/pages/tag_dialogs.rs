//! The "Rename" and "Delete" dialogs of a tag (TA004, `design/tags.md` "Renaming
//! and deleting"), opened from the context menu. Both first fetch where the tag is
//! used. All names are text nodes or an input's value.

use leptos::{prelude::*, task::spawn_local};
use leptos_router::{NavigateOptions, hooks::use_navigate};

use super::dialog::Modal;
use crate::tasks::{
    api::error_code,
    messages::task_error_message,
    tag_api::{TagUsage, TagUser, TagUserKind, delete_tag, get_tag_usage, rename_tag},
};

/// What the dialog is open for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// Giving the tag another name.
    Rename,
    /// Deleting the tag.
    Delete,
}

/// The state of a page's tag dialog. `Copy`, like the other page state.
#[derive(Clone, Copy)]
pub struct TagDialogState {
    /// Whether the dialog is open.
    open: RwSignal<bool>,
    /// What for, and the tag's handle.
    request: RwSignal<Option<(Action, String)>>,
    /// The page's counter that makes its list (or pane) fetch again.
    refresh: RwSignal<u32>,
}

impl TagDialogState {
    /// A closed dialog. `refresh` is the page's refetch counter.
    pub fn new(refresh: RwSignal<u32>) -> Self {
        Self {
            open: RwSignal::new(false),
            request: RwSignal::new(None),
            refresh,
        }
    }

    /// Opens the rename dialog for the tag `handle`.
    pub fn rename(self, handle: String) {
        self.request.set(Some((Action::Rename, handle)));
        self.open.set(true);
    }

    /// Opens the delete dialog for the tag `handle`.
    pub fn delete(self, handle: String) {
        self.request.set(Some((Action::Delete, handle)));
        self.open.set(true);
    }
}

/// The line of one view, event or event template in the delete dialog.
fn user_line(user: &TagUser) -> String {
    let kind = match user.kind {
        TagUserKind::View => "View",
        TagUserKind::Event => "Event",
        TagUserKind::EventTemplate => "Event template",
    };
    format!("{kind} {}", user.name)
}

/// A list under `heading`, nothing when it is empty.
fn name_list(heading: &'static str, lines: Vec<String>) -> Option<impl IntoView> {
    (!lines.is_empty()).then(|| {
        view! {
            <p class="confirm-text">{heading}</p>
            <ul class="confirm-text">
                {lines.into_iter().map(|line| view! { <li>{line}</li> }).collect_view()}
            </ul>
        }
    })
}

/// The tag dialog. `current` is the canonical value of the view being shown:
/// deleting its tag goes to Today, any other change just refreshes the page.
#[component]
pub fn TagDialog(state: TagDialogState, #[prop(into)] current: Signal<String>) -> impl IntoView {
    let TagDialogState {
        open,
        request,
        refresh,
    } = state;
    let usage = RwSignal::new(None::<TagUsage>);
    let name = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let pending = RwSignal::new(false);
    // Fetches the tag's use; ignored when the dialog has moved on meanwhile.
    let load = move |wanted: (Action, String)| {
        usage.set(None);
        spawn_local(async move {
            let result = get_tag_usage(wanted.1.clone()).await;
            if !open.get_untracked() || request.get_untracked().as_ref() != Some(&wanted) {
                return;
            }
            match result {
                Ok(found) => {
                    let own = found.name.rsplit('/').next().unwrap_or_default();
                    name.set(own.to_owned());
                    usage.set(Some(found));
                }
                Err(e) => error.set(Some(error_code(&e))),
            }
        });
    };
    Effect::new(move |_| {
        if !open.get() {
            return;
        }
        error.set(None);
        pending.set(false);
        if let Some(wanted) = request.get_untracked() {
            load(wanted);
        }
    });
    // Runs the dialog's action; the answer of an older dialog only refreshes.
    let navigate = use_navigate();
    let run = Callback::new(move |()| {
        let (Some(wanted), Some(found)) = (request.get_untracked(), usage.get_untracked()) else {
            return;
        };
        if pending.get_untracked() {
            return;
        }
        pending.set(true);
        error.set(None);
        let navigate = navigate.clone();
        spawn_local(async move {
            let result = match wanted.0 {
                Action::Rename => {
                    let typed = name.get_untracked();
                    let typed = typed.trim();
                    let typed = typed.strip_prefix('#').unwrap_or(typed).to_owned();
                    rename_tag(wanted.1.clone(), typed)
                        .await
                        .map(|()| Vec::new())
                }
                Action::Delete => {
                    let confirmed = found
                        .sub_tags
                        .iter()
                        .map(|sub| sub.id.as_str())
                        .chain(found.deleted.iter().map(|user| user.id.as_str()))
                        .collect::<Vec<_>>()
                        .join(" ");
                    delete_tag(wanted.1.clone(), confirmed).await
                }
            };
            let same = open.get_untracked() && request.get_untracked().as_ref() == Some(&wanted);
            if same {
                pending.set(false);
            }
            match result {
                Ok(gone) => {
                    if same {
                        open.set(false);
                    }
                    let shown = current.get_untracked();
                    let shown_gone = gone.iter().any(|id| shown == format!("tag:{id}"))
                        || (!gone.is_empty()
                            && found.deleted.iter().any(|user| {
                                shown == format!("custom:{}", user.id)
                                    || shown == format!("event:{}", user.id)
                            }));
                    if shown_gone {
                        navigate("/?view=today", NavigateOptions::default());
                    }
                }
                Err(e) if same => {
                    let code = error_code(&e);
                    if code == "tag_confirm" {
                        load(wanted);
                    }
                    error.set(Some(code));
                }
                Err(_) => {}
            }
            refresh.update(|n| *n += 1);
        });
    });
    let rename_form = move |found: TagUsage| {
        let parent = found.name.rsplit_once('/').map(
            |(parent, _)| view! { <p class="confirm-text">{format!("Sub tag of #{parent}")}</p> },
        );
        view! {
            <form on:submit=move |ev| {
                ev.prevent_default();
                run.run(());
            }>
                <h2 class="confirm-text">{format!("Rename tag #{}", found.name)}</h2>
                {parent}
                <label for="tag-new-name">"New name"</label>
                <input id="tag-new-name" name="tag_new_name" type="text" maxlength="60"
                    autocomplete="off" prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))/>
                <div class="confirm-actions">
                    <button type="submit" disabled=move || pending.get()>"Save"</button>
                    <button type="button" class="secondary"
                        on:click=move |_| open.set(false)>"Cancel"</button>
                </div>
            </form>
        }
    };
    let delete_form = move |found: TagUsage| {
        let tasks = match found.tasks {
            0 => "No task has it.".to_owned(),
            1 => "It is taken off 1 task. The task is kept.".to_owned(),
            n => format!("It is taken off {n} tasks. The tasks are kept."),
        };
        let subs = found.sub_tags.iter().map(|sub| format!("#{}", sub.name));
        view! {
            <h2 class="confirm-text">{format!("Delete tag #{}?", found.name)}</h2>
            <p>{tasks}</p>
            {name_list("These sub tags are deleted too:", subs.collect())}
            {name_list(
                "These have no other rule or tag, so they are deleted too:",
                found.deleted.iter().map(user_line).collect(),
            )}
            {name_list(
                "These also use the tag. They are kept, without it:",
                found.changed.iter().map(user_line).collect(),
            )}
            <p>"This cannot be undone."</p>
            <div class="confirm-actions">
                <button type="button" class="danger" disabled=move || pending.get()
                    on:click=move |_| run.run(())>"Delete"</button>
                <button type="button" class="secondary"
                    on:click=move |_| open.set(false)>"Cancel"</button>
            </div>
        }
    };
    view! {
        <Modal open=open label="Tag" inner_open=Signal::derive(|| false)>
            {move || error.get().map(|code| view! {
                <p class="error-banner" role="alert">{task_error_message(&code)}</p>
            })}
            {move || {
                let action = request.get_untracked().map(|(action, _)| action);
                usage.get().map(|found| match action {
                    Some(Action::Delete) => delete_form(found).into_any(),
                    _ => rename_form(found).into_any(),
                })
            }}
        </Modal>
    }
}
