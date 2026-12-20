//! The "Pause recurring tasks during the event" list (EV001, EV002), shared by the
//! event dialog and the event template dialog: a checkbox for each active recurring
//! task and a button that selects all of them, or none when all are selected.
//!
//! Titles are user text and appear only as text nodes.

use leptos::prelude::*;

use crate::tasks::api::RecurringTask;

/// The list. `tasks` are the tasks to choose from (`None` while they are loading) and
/// `paused` holds the handles of the chosen ones.
#[component]
pub fn PauseList(
    tasks: Resource<Vec<RecurringTask>>,
    paused: RwSignal<Vec<String>>,
) -> impl IntoView {
    let list = move || {
        tasks.get().map(|tasks| {
            if tasks.is_empty() {
                return view! { <p class="muted">"No recurring tasks."</p> }.into_any();
            }
            let all = StoredValue::new(tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>());
            let all_paused = Memo::new(move |_| {
                paused.with(|chosen| all.with_value(|all| all.iter().all(|id| chosen.contains(id))))
            });
            view! {
                <button type="button" class="secondary pause-all"
                    on:click=move |_| {
                        paused.set(if all_paused.get_untracked() {
                            Vec::new()
                        } else {
                            all.get_value()
                        });
                    }>
                    {move || if all_paused.get() { "Select none" } else { "Select all" }}
                </button>
                {tasks.into_iter().map(|task| pause_row(task, paused)).collect_view()}
            }
            .into_any()
        })
    };
    view! {
        <fieldset class="event-pauses">
            <legend>"Pause recurring tasks during the event"</legend>
            <Suspense fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {list}
            </Suspense>
        </fieldset>
    }
}

/// One task with its checkbox, title and rule.
fn pause_row(task: RecurringTask, paused: RwSignal<Vec<String>>) -> impl IntoView {
    let id = task.id.clone();
    view! {
        <label>
            <input type="checkbox"
                prop:checked=move || paused.with(|chosen| chosen.contains(&id))
                on:change=move |ev| {
                    let on = event_target_checked(&ev);
                    paused.update(|chosen| {
                        chosen.retain(|h| *h != task.id);
                        if on {
                            chosen.push(task.id.clone());
                        }
                    });
                }/>
            <span>{task.title}</span>
            <span class="muted">{task.rule}</span>
        </label>
    }
}
