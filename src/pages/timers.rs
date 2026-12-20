//! Task timers in the page (TK013, `design/timer.md`): the countdown shared by the rows
//! and the detail view, the "Time is up" lines, and the timer controls of the detail
//! view. Everything is read with one server function and counted down with the server's
//! clock, so a wrong clock on the device doesn't matter. Titles are text nodes only.

use std::time::Duration;

use leptos::{prelude::*, task::spawn_local};

use super::browser;
use crate::tasks::{
    messages::task_error_message,
    timer_api::list_timers,
    timers::{EndedTimer, TimerStatus, left_text},
};

/// Most seconds between two reads of the timers.
const POLL_SECONDS: i64 = 60;
/// Least seconds between two reads while the server has yet to end a timer.
const RETRY_SECONDS: i64 = 3;

/// A step of the clock in seconds after which the server's clock is asked again.
const JUMP_SECONDS: i64 = 5;

/// The timers of the page, provided as context by the home page.
#[derive(Clone, Copy)]
pub struct Timers {
    /// What the server said last.
    status: RwSignal<TimerStatus>,
    /// The server's clock now, in Unix seconds; 0 until the first answer.
    now: RwSignal<i64>,
    /// The server's clock minus the device's, in seconds.
    offset: StoredValue<i64>,
    /// When to read again, on the server's clock.
    next_read: StoredValue<i64>,
}

impl Timers {
    /// The timers of the page. They are read again whenever `changed` notifies, once a
    /// minute, and when one should have ended; `refresh` is the page's counter that
    /// makes the list fetch again, which happens after a timer ended.
    pub fn new(changed: Signal<()>, refresh: RwSignal<u32>) -> Self {
        let timers = Self {
            status: RwSignal::new(TimerStatus::default()),
            now: RwSignal::new(0),
            offset: StoredValue::new(0),
            next_read: StoredValue::new(i64::MAX),
        };
        // Effects run in the browser only.
        Effect::new(move |_| {
            changed.get();
            timers.read(refresh);
        });
        Effect::new(move |_| {
            let tick = move || {
                let now = browser::now_seconds() + timers.offset.get_value();
                let before = timers.now.get_untracked();
                timers.now.set(now);
                // The device's clock was changed, or the device slept.
                let jumped = before != 0 && (now - before).abs() > JUMP_SECONDS;
                if jumped || now >= timers.next_read.get_value() {
                    timers.read(refresh);
                }
            };
            if let Ok(handle) = set_interval_with_handle(tick, Duration::from_secs(1)) {
                on_cleanup(move || handle.clear());
            }
        });
        timers
    }

    /// Reads the timers from the server.
    fn read(self, refresh: RwSignal<u32>) {
        // Until the answer is here; also the next try when there is none.
        let now = browser::now_seconds() + self.offset.get_value();
        self.next_read.set_value(now + POLL_SECONDS);
        spawn_local(async move {
            let Ok(status) = list_timers().await else {
                return;
            };
            self.offset.set_value(status.now - browser::now_seconds());
            let first_end = status.running.first().map_or(i64::MAX, |r| r.ends_at);
            self.next_read.set_value(
                first_end
                    .saturating_add(1)
                    .clamp(status.now + RETRY_SECONDS, status.now + POLL_SECONDS),
            );
            let before = self.status.get_untracked();
            let ended = before.now != 0
                && status
                    .ended
                    .iter()
                    .any(|timer| !before.ended.contains(timer));
            self.now.set(status.now);
            self.status.set(status);
            if ended {
                refresh.update(|n| *n += 1);
            }
        });
    }

    /// The time left of the running timer of `task`, as text.
    fn left(self, task: &str) -> Option<String> {
        let ends_at = self.status.with(|status| {
            let running = status.running.iter().find(|r| r.task == task);
            running.map(|r| r.ends_at)
        })?;
        Some(left_text(ends_at - self.now.get()))
    }
}

/// The time left in a task row; nothing without a running timer.
#[component]
pub fn TimerLeft(
    /// The task's handle.
    task: String,
) -> impl IntoView {
    let left = use_context::<Timers>().map(|timers| Memo::new(move |_| timers.left(&task)));
    move || {
        left.and_then(|left| left.get()).map(|left| {
            view! {
                <span class="task-timer">
                    <svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true"
                        fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round">
                        <circle cx="12" cy="14" r="8"/>
                        <path d="M12 10v4l2 2M9 2h6"/>
                    </svg>
                    <span class="visually-hidden">"Timer: "</span>
                    <span class="task-timer-left">{left}</span>
                </span>
            }
        })
    }
}

/// The name of an ended timer in this browser's list of closed lines.
fn dismiss_key(timer: &EndedTimer) -> String {
    format!("timer:{}:{}", timer.task, timer.ended_at)
}

/// The "Time is up" lines at the top of the right pane, with "Open" and a close button
/// that hides the line in this browser only.
#[component]
pub fn TimerPopup(timers: Timers, open_task: Callback<String>) -> impl IntoView {
    let dismissed = RwSignal::new(0u32);
    let shown = Memo::new(move |_| {
        dismissed.track();
        timers.status.with(|status| {
            let open = |timer: &&EndedTimer| !browser::reminder_dismissed(&dismiss_key(timer));
            status
                .ended
                .iter()
                .filter(open)
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    view! {
        <Show when=move || !shown.with(Vec::is_empty)>
            <div class="reminder-popup timer-popup" role="alert">
                <For each=move || shown.get() key=|timer| timer.clone() children=move |timer| {
                    let key = dismiss_key(&timer);
                    let EndedTimer { task, title, failed, .. } = timer;
                    view! {
                        <p class="reminder-line">
                            <span class="reminder-title">"Time is up: "{title}</span>
                            <button type="button" class="secondary"
                                on:click=move |_| open_task.run(task.clone())>"Open"</button>
                            <button type="button" class="secondary" aria-label="Close timer"
                                on:click=move |_| {
                                    browser::dismiss_reminder(&key);
                                    dismissed.update(|n| *n += 1);
                                }>"×"</button>
                            {failed.map(|code| view! {
                                <span class="timer-failed">
                                    "Its actions were not run: "{task_error_message(&code)}
                                </span>
                            })}
                        </p>
                    }
                }/>
            </div>
        </Show>
    }
}

/// The timer of the detail view: hours, minutes and Start, or the time left and Stop.
#[component]
pub fn TimerControls(
    /// The open task's handle.
    #[prop(into)]
    task: Signal<Option<String>>,
    /// The hours field.
    hours: RwSignal<String>,
    /// The minutes field.
    minutes: RwSignal<String>,
    /// The task is checked: its timer can't be started.
    #[prop(into)]
    completed: Signal<bool>,
    /// The last start was refused.
    #[prop(into)]
    invalid: Signal<bool>,
    /// Starts the timer with the two fields (the button, or Enter in a field).
    on_start: Callback<()>,
    /// Stops the timer.
    on_stop: Callback<()>,
) -> impl IntoView {
    let timers = use_context::<Timers>();
    let left = Memo::new(move |_| timers.and_then(|timers| timers.left(&task.get()?)));
    let running = Memo::new(move |_| left.with(Option::is_some));
    let on_enter = move |ev: leptos::ev::KeyboardEvent| {
        if ev.key() == "Enter" && !completed.get_untracked() {
            on_start.run(());
        }
    };
    view! {
        <div class="detail-timer" role="group" aria-labelledby="detail-timer-heading">
            <h3 id="detail-timer-heading">"Timer"</h3>
            <Show when=move || running.get() fallback=move || view! {
                <div class="timer-row">
                    <input type="text" inputmode="numeric" maxlength="2" autocomplete="off" aria-label="Hours"
                        aria-invalid=move || invalid.get().to_string() on:keydown=on_enter
                        prop:value=move || hours.get()
                        on:input=move |ev| hours.set(event_target_value(&ev))/>
                    <span aria-hidden="true">"h"</span>
                    <input type="text" inputmode="numeric" maxlength="4" autocomplete="off" aria-label="Minutes"
                        aria-invalid=move || invalid.get().to_string() on:keydown=on_enter
                        prop:value=move || minutes.get()
                        on:input=move |ev| minutes.set(event_target_value(&ev))/>
                    <span aria-hidden="true">"min"</span>
                    <button type="button" class="secondary" disabled=move || completed.get()
                        on:click=move |_| on_start.run(())>"Start"</button>
                </div>
                <p class="field-error" role="alert" hidden=move || !invalid.get()>
                    "The timer was not started. It can run from 1 minute to 24 hours."
                </p>
            }>
                <div class="timer-row">
                    <span class="timer-left">{move || left.get()}" left"</span>
                    <button type="button" class="secondary"
                        on:click=move |_| on_stop.run(())>"Stop"</button>
                </div>
            </Show>
        </div>
    }
}
