//! The settings page `/settings` (APP001 to APP007, APP009 and EV005, `design/settings.md`): the left
//! pane and, in the right pane, eight sections in this order: Backup (a download
//! link), Restore (an upload form), Change password (the AU007 form), Notifications
//! on this device (the switch, [`super::notifications`]), Appearance (the theme),
//! Old events ([`super::old_events`]), Log out and About (the version).
//!
//! Without a server (APP010) the parts for the password, notifications and logout are left
//! out, and backup and restore are those of [`super::local`].
//!
//! Banners at the top come from `?notice=` and `?error=` codes only; no request
//! text is echoed and password fields are never refilled. The restore form is a plain
//! multipart `POST` to `/settings/restore` (a route, not a server function; it
//! answers with a redirect back here).

use leptos::{form::ActionForm, html, prelude::*};
use leptos_router::hooks::use_query_map;

use super::{
    UsernameField, browser, clear_on_answer,
    completed::CompletedSection,
    context_menu::{ContextMenu, MenuState, MenuTarget},
    deleting::{ConfirmDeleteView, Deleting},
    event_dialog::{EventDialog, EventDialogState},
    left_pane::{LeftPane, MenuButton, PANE_ID},
    local::{self, LocalBackupSection, LocalRestoreSection, PlaceSection},
    notifications::NotificationsSection,
    old_events::OldEventsSection,
    pinning::{PinError, Pinning},
    tag_dialogs::{TagDialog, TagDialogState},
    template_menu::{TemplateSavedBanner, TemplateSaving},
    view_dialog::{ViewDialog, ViewDialogState},
};
use crate::{
    auth::{
        api::{ChangePassword, Logout, LogoutOthers},
        messages::notice_message,
    },
    tasks::{api::list_tasks, messages::task_error_message},
    theme::{self, Theme},
};

/// "1 task" or "3 tasks".
fn count_text(count: u32, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// A count from the query string: digits only, at most six of them, else 0.
fn count_param(raw: Option<String>) -> u32 {
    raw.filter(|v| v.len() <= 6 && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// The banner text for `?notice=restored`, built from the counts in the URL.
fn restored_text(tasks: u32, tags: u32, views: u32, events: u32) -> String {
    format!(
        "Backup restored: {}, {}, {}, {}.",
        count_text(tasks, "task"),
        count_text(tags, "tag"),
        count_text(views, "view"),
        count_text(events, "event"),
    )
}

/// The notice banner: password changed, or backup restored with counts.
#[component]
fn Notice() -> impl IntoView {
    let query = use_query_map();
    move || {
        let query = query.read();
        let text = match query.get("notice").as_deref() {
            Some("restored") => Some(restored_text(
                count_param(query.get("tasks")),
                count_param(query.get("tags")),
                count_param(query.get("views")),
                count_param(query.get("events")),
            )),
            Some(code) => notice_message(code).map(str::to_owned),
            None => None,
        };
        text.map(|text| view! { <p class="notice-banner" role="status">{text}</p> })
    }
}

/// The error banner for `?error=`.
#[component]
fn ErrorNotice() -> impl IntoView {
    let query = use_query_map();
    move || {
        query.read().get("error").map(|code| {
            view! { <p class="error-banner" role="alert">{task_error_message(&code)}</p> }
        })
    }
}

/// Backup (APP001): a link that downloads `/settings/backup.json`. `download` and
/// `rel="external"` keep the client-side router from handling the click.
#[component]
fn BackupSection() -> impl IntoView {
    view! {
        <section aria-labelledby="backup-heading">
            <h2 id="backup-heading">"Backup"</h2>
            <p>"Download all tasks, tags, views and events as a JSON file."</p>
            <a class="button-link" href="/settings/backup.json" download rel="external">
                "Download backup"
            </a>
        </section>
    }
}

/// Restore (APP002): file and current password, with the warning. A plain form,
/// posted as multipart to `/settings/restore`.
#[component]
fn RestoreSection() -> impl IntoView {
    view! {
        <section aria-labelledby="restore-heading">
            <h2 id="restore-heading">"Restore"</h2>
            <form method="post" action="/settings/restore" enctype="multipart/form-data">
                <UsernameField/>
                <label for="restore-file">"Backup file (.json)"</label>
                <input id="restore-file" name="file" type="file"
                    accept=".json,application/json" required/>
                <label for="restore-password">"Current password"</label>
                <input id="restore-password" name="password" type="password"
                    autocomplete="current-password" required maxlength="128"/>
                <p class="warning">
                    "Restoring replaces all tasks, tags, views and events with the ones in the file. This cannot be undone."
                </p>
                <button type="submit">"Restore"</button>
            </form>
        </section>
    }
}

/// Change password (APP003): the AU007 form, unchanged.
#[component]
fn PasswordSection() -> impl IntoView {
    let action = ServerAction::<ChangePassword>::new();
    let current = NodeRef::<html::Input>::new();
    let password = NodeRef::<html::Input>::new();
    let repeat = NodeRef::<html::Input>::new();
    clear_on_answer(
        move || action.version().get(),
        vec![current, password, repeat],
    );
    view! {
        <section aria-labelledby="password-heading">
            <h2 id="password-heading">"Change password"</h2>
            <ActionForm action=action>
                <UsernameField/>
                <label for="current">"Current password"</label>
                <input id="current" name="current" type="password"
                    autocomplete="current-password" required maxlength="128"
                    node_ref=current/>
                <label for="password">"New password"</label>
                <input id="password" name="password" type="password"
                    autocomplete="new-password" required minlength="12" maxlength="128"
                    aria-describedby="password-hint" node_ref=password/>
                <p id="password-hint" class="muted">"At least 12 characters."</p>
                <label for="repeat">"Repeat new password"</label>
                <input id="repeat" name="repeat" type="password"
                    autocomplete="new-password" required minlength="12" maxlength="128"
                    node_ref=repeat/>
                <p class="muted">"You will be signed out on all other devices."</p>
                <button type="submit" disabled=move || action.pending().get()>
                    {move || if action.pending().get() { "Saving…" } else { "Change password" }}
                </button>
            </ActionForm>
        </section>
    }
}

/// Appearance (APP007): the three theme choices, the current one selected from the
/// cookie the server read. Choosing one sets the cookie and `data-theme` at once, in
/// the browser; there is no server function.
#[component]
fn ThemeSection() -> impl IntoView {
    let current = RwSignal::new(theme::current());
    view! {
        <section aria-labelledby="theme-heading">
            <h2 id="theme-heading">"Appearance"</h2>
            <fieldset class="theme-choices">
                <legend>"Theme"</legend>
                {Theme::ALL.into_iter().map(|choice| view! {
                    <label>
                        <input type="radio" name="theme" value=choice.as_str()
                            checked=move || current.get() == choice
                            on:change=move |_| {
                                browser::set_theme(choice.as_str());
                                current.set(choice);
                            }/>
                        {choice.label()}
                    </label>
                }).collect_view()}
            </fieldset>
        </section>
    }
}

/// Log out (APP004): the `logout` function behind a button, which ends only this
/// device's session, and "Log out on all other devices" (`logout_others`). The
/// forms carry this browser's push address: the first removes its subscription, the
/// second keeps only that one.
#[component]
fn LogoutSection() -> impl IntoView {
    let action = ServerAction::<Logout>::new();
    let others = ServerAction::<LogoutOthers>::new();
    let endpoint = RwSignal::new(String::new());
    Effect::new(move |_| {
        browser::push_status(move |status| {
            if let Some((_, address)) = status.split_once('\n') {
                endpoint.set(address.to_owned());
            }
        });
    });
    view! {
        <section aria-labelledby="logout-heading">
            <h2 id="logout-heading">"Log out"</h2>
            <ActionForm action=action>
                <p>"Log out on this device. Its notifications stop until you log in again."</p>
                <input type="hidden" name="endpoint" prop:value=move || endpoint.get()/>
                <button type="submit" disabled=move || action.pending().get()>"Log out"</button>
            </ActionForm>
            <ActionForm action=others>
                <p>"Lost a device? Log out everywhere except here. The other devices also stop getting notifications."</p>
                <input type="hidden" name="endpoint" prop:value=move || endpoint.get()/>
                <button type="submit" class="secondary" disabled=move || others.pending().get()>
                    "Log out on all other devices"
                </button>
            </ActionForm>
        </section>
    }
}

/// About (APP009): the running version, taken from `Cargo.toml` at build time, and
/// the link to its user guide (DOC001), which is not a page of the client-side router.
#[component]
fn AboutSection() -> impl IntoView {
    view! {
        <section aria-labelledby="about-heading">
            <h2 id="about-heading">"About"</h2>
            <p>{concat!("Bocka version ", env!("CARGO_PKG_VERSION"))}</p>
            <p><a href="/doc" rel="external">"Documentation for this version"</a></p>
        </section>
    }
}

/// `/settings`: the left pane next to the nine sections. On mobile the pane is
/// behind the hamburger, as on the home page (`design/Home-Screen.md` "Mobile").
#[component]
pub fn SettingsPage() -> impl IntoView {
    let refresh = RwSignal::new(0u32);
    let is_local = local::is_local();
    local::follow_other_tabs(refresh);
    let pane = Resource::new(move || refresh.get(), |_| list_tasks("today".to_owned()));
    let menu = MenuState::new();
    let deleting = Deleting::new(refresh);
    let pinning = Pinning::new(refresh);
    let saving = TemplateSaving::new();
    let view_dialog = ViewDialogState::new(refresh);
    let tag_dialog = TagDialogState::new(refresh);
    let event_dialog = EventDialogState::new(refresh);
    let menu_open = RwSignal::new(false);
    let js = browser::hydrated();
    // Today's date for the dialogs, copied from the pane's list in an effect, so
    // the dialogs (outside the Transition) never read the resource.
    let today = RwSignal::new(String::new());
    Effect::new(move |_| {
        if let Some(Ok(list)) = pane.get() {
            today.set(list.today);
        }
    });
    view! {
        <div class="home-layout" data-js=move || js.get().then_some("")>
            <Transition fallback=|| view! { <nav id=PANE_ID class="left-pane" aria-label="Views"></nav> }>
                {move || pane.get().and_then(Result::ok).map(|list| view! {
                    <LeftPane current=None menu_open=menu_open pinned=list.pinned views=list.views events=list.events
                        tags=list.tags today=list.today
                        on_create_view=Callback::new(move |()| view_dialog.create())
                        on_create_event=Callback::new(move |()| event_dialog.create())
                        on_menu=Callback::new(move |request| menu.open(request))/>
                })}
            </Transition>
            <div class="task-page settings-page">
                <div class="pane-bar"><MenuButton menu_open=menu_open/></div>
                <Notice/>
                <ErrorNotice/>
                <h1>"Settings"</h1>
                {if is_local {
                    view! { <PlaceSection/><LocalBackupSection/><LocalRestoreSection/> }.into_any()
                } else {
                    view! {
                        <BackupSection/>
                        <RestoreSection/>
                        <PasswordSection/>
                        <NotificationsSection/>
                    }.into_any()
                }}
                <ThemeSection/>
                <OldEventsSection refresh=refresh today=today/>
                <CompletedSection refresh=refresh/>
                {(!is_local).then(|| view! { <LogoutSection/> })}
                <AboutSection/>
            </div>
        </div>
        <ViewDialog state=view_dialog today=today/>
        <EventDialog state=event_dialog today=today/>
        <ContextMenu state=menu on_delete=Callback::new(move |target| deleting.request(target))
            on_pin=Callback::new(move |target| pinning.toggle(target))
            on_edit_view=Callback::new(move |view| view_dialog.edit(view))
            on_edit_event=Callback::new(move |event| event_dialog.edit(event))
            on_rename_tag=Callback::new(move |tag| tag_dialog.rename(tag))
            on_delete_tag=Callback::new(move |tag| tag_dialog.delete(tag))
            on_template=Callback::new(move |target| {
                if let MenuTarget::Event { id, .. } = target {
                    saving.save_event(id);
                }
            })/>
        <ConfirmDeleteView deleting=deleting current=Signal::derive(String::new)/>
        <TagDialog state=tag_dialog current=Signal::derive(String::new)/>
        <TemplateSavedBanner state=saving/>
        <PinError state=pinning/>
    }
}
