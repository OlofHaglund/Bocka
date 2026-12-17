//! The page side of delaying a task (TK011, `design/task-model.md` "Delaying"):
//! "Delay to tomorrow" and "Delay to…" of the context menu, the dialog with the
//! calendar, and the banner that says where the task went (it often leaves the view).

use std::time::Duration;

use leptos::{prelude::*, task::spawn_local};

use super::{
    context_menu::DelayOffer,
    date_picker::{Calendar, short_date},
    dialog::Modal,
};
use crate::tasks::{api::error_code, delay_api::delay_task, messages::task_error_message};

/// How long the banner stays.
const BANNER_SECS: u64 = 10;

/// What the banner shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DelayBanner {
    /// "Delayed to <date>." with a button that opens the task.
    Done {
        /// The delayed task's handle.
        task: String,
        /// The new due date (`YYYY-MM-DD`).
        date: String,
    },
    /// A failure, by error code.
    Failed(String),
}

/// The delaying state of the home page. `Copy`, like the other page state.
#[derive(Clone, Copy)]
pub struct Delaying {
    /// The banner, if any.
    banner: RwSignal<Option<DelayBanner>>,
    /// The task the dialog is for.
    target: RwSignal<Option<DelayOffer>>,
    /// Whether the dialog is open.
    open: RwSignal<bool>,
    /// The error shown in the dialog, by code.
    error: RwSignal<Option<String>>,
    /// The page's counter that makes the list fetch again.
    refresh: RwSignal<u32>,
}

impl Delaying {
    /// Nothing delayed. `refresh` is the page's refetch counter.
    pub fn new(refresh: RwSignal<u32>) -> Self {
        Self {
            banner: RwSignal::new(None),
            target: RwSignal::new(None),
            open: RwSignal::new(false),
            error: RwSignal::new(None),
            refresh,
        }
    }

    /// "Delay to tomorrow"; the server decides which day that is.
    pub fn to_tomorrow(self, offer: DelayOffer) {
        spawn_local(async move {
            let banner = match delay_task(offer.id.clone(), "tomorrow".to_owned()).await {
                Ok(date) => DelayBanner::Done {
                    task: offer.id,
                    date,
                },
                Err(e) => DelayBanner::Failed(error_code(&e)),
            };
            self.show(banner);
            self.refresh.update(|n| *n += 1);
        });
    }

    /// Opens the "Delay to…" dialog.
    pub fn choose_day(self, offer: DelayOffer) {
        self.error.set(None);
        self.target.set(Some(offer));
        self.open.set(true);
    }

    /// Delays to the day picked in the dialog, which closes on success.
    fn to_day(self, task: String, date: String) {
        spawn_local(async move {
            match delay_task(task.clone(), date).await {
                Ok(date) => {
                    self.open.set(false);
                    self.show(DelayBanner::Done { task, date });
                }
                Err(e) => self.error.set(Some(error_code(&e))),
            }
            self.refresh.update(|n| *n += 1);
        });
    }

    /// Shows a banner and hides it after [`BANNER_SECS`] unless it was replaced.
    fn show(self, banner: DelayBanner) {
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
}

/// The banner after a delay: "Delayed to <date>." with "Open task", or the error.
#[component]
pub fn DelayNotice(
    state: Delaying,
    #[prop(into)] today: Signal<String>,
    open_task: Callback<String>,
) -> impl IntoView {
    move || {
        state.banner.get().map(|banner| match banner {
            DelayBanner::Done { task, date } => view! {
                <p class="notice-banner move-banner" role="status">
                    <span>{move || format!("Delayed to {}.", short_date(&date, &today.get()))}</span>
                    <button type="button" class="secondary" on:click=move |_| {
                        state.banner.set(None);
                        open_task.run(task.clone());
                    }>"Open task"</button>
                </p>
            }
            .into_any(),
            DelayBanner::Failed(code) => view! {
                <p class="error-banner" role="alert">{task_error_message(&code)}</p>
            }
            .into_any(),
        })
    }
}

/// The "Delay to…" dialog: a month calendar where only days after today and after
/// the current due date can be chosen; choosing one delays the task at once.
#[component]
pub fn DelayDialog(state: Delaying, #[prop(into)] today: Signal<String>) -> impl IntoView {
    view! {
        <Modal open=state.open label="Delay task" inner_open=Signal::derive(|| false)>
            <h2>"Delay to…"</h2>
            {move || state.error.get().map(|code| view! {
                <p class="error-banner" role="alert">{task_error_message(&code)}</p>
            })}
            // Built anew each time, so the calendar starts on the right month.
            {move || state.open.get().then(|| state.target.get()).flatten().map(|offer| {
                let DelayOffer { id, due, .. } = offer;
                // Canonical dates, so text order is date order.
                let after = due.clone().max(today.get_untracked());
                view! {
                    <Calendar value=Signal::stored(due) today=today after=after
                        on_pick=Callback::new(move |date| state.to_day(id.clone(), date))/>
                }
            })}
        </Modal>
    }
}
