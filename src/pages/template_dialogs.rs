//! The edit dialogs of the Templates page (TK008, EV002, `design/templates.md`):
//! one for a task template and one for an event template. Both are used for New
//! (no template) and Edit (a template), and save with an explicit Save button
//! (not auto-save, because a template is changed as a whole); Cancel and the
//! other ways of closing keep the stored template. A failed save shows the error
//! next to the form and keeps the input.
//!
//! Template texts, names and task titles are user text and appear only as text
//! nodes or element properties, never in attributes; ids come from handles or
//! counters.

use leptos::{prelude::*, task::spawn_local};

use super::{
    date_picker::{RemindSection, RepeatSection, RepeatState},
    dialog::Modal,
    tag_chips::TagChips,
    tag_suggest::{CreateEntry, Suggest, Suggestion, TagPicker, TagTitleInput},
    task_choice::TaskChoiceDialog,
};
use crate::tasks::{
    api::{TagView, error_code},
    event_api::list_recurring_tasks,
    messages::task_error_message,
    phases::Phase,
    recurrence::{RecurText, Rule, add_days},
    template_api::{EventTemplate, TaskTemplate, save_event_template, save_task_template},
    validation::parse_date,
};

/// The most task lines in an event template (the server's `template_tasks` rule).
const MAX_LINES: usize = 50;

/// The text of an optional number field.
fn number_text(n: Option<i32>) -> String {
    n.map(|n| n.to_string()).unwrap_or_default()
}

/// `today` plus the offset typed in a field, as date text; empty when either is
/// missing or not a number. Only for the Repeat and Remind me sections (their
/// defaults and hints); the server never gets a date from here.
fn date_after(today: &str, offset: &str) -> String {
    let (Some(today), Ok(days)) = (
        parse_date(today).ok().flatten(),
        offset.trim().parse::<i64>(),
    ) else {
        return String::new();
    };
    add_days(today, days)
        .map(|d| d.to_string())
        .unwrap_or_default()
}

/// The task template dialog. `open` is set by the page; `editing` is the template
/// being edited (`None`: a new one). Opening fills the fields from it. `today`
/// gives the Repeat section its defaults. `on_saved` runs after a successful save.
#[component]
pub fn TaskTemplateDialog(
    open: RwSignal<bool>,
    editing: RwSignal<Option<TaskTemplate>>,
    #[prop(into)] today: Signal<String>,
    on_saved: Callback<()>,
) -> impl IntoView {
    let text = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let due = RwSignal::new(String::new());
    let start = RwSignal::new(String::new());
    let repeat = RepeatState::new();
    let remind = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let pending = RwSignal::new(false);
    let suggest = Suggest::new();
    Effect::new(move |_| {
        if !open.get() {
            return;
        }
        let template = editing.get_untracked();
        let template = template.as_ref();
        text.set(template.map(|t| t.text.clone()).unwrap_or_default());
        description.set(
            template
                .and_then(|t| t.description.clone())
                .unwrap_or_default(),
        );
        due.set(number_text(template.and_then(|t| t.due_offset)));
        start.set(number_text(template.and_then(|t| t.start_offset)));
        repeat.set(&RecurText::of_rule(
            template
                .and_then(|t| t.recurrence.as_ref())
                .and_then(Rule::from_spec),
        ));
        remind.set(
            template
                .and_then(|t| t.remind_at.clone())
                .unwrap_or_default(),
        );
        error.set(None);
    });
    let due_date = Signal::derive(move || date_after(&today.get(), &due.get()));
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if pending.get_untracked() {
            return;
        }
        pending.set(true);
        error.set(None);
        let id = editing.get_untracked().map(|t| t.id).unwrap_or_default();
        let rule = repeat.get_untracked();
        spawn_local(async move {
            let result = save_task_template(
                id,
                text.get_untracked(),
                description.get_untracked(),
                due.get_untracked(),
                start.get_untracked(),
                Some(rule.recur),
                Some(rule.n),
                Some(rule.unit),
                Some(rule.weekday),
                Some(rule.month),
                Some(rule.day),
                Some(remind.get_untracked()),
            )
            .await;
            pending.set(false);
            match result {
                Ok(_) => {
                    open.set(false);
                    on_saved.run(());
                }
                Err(e) => error.set(Some(error_code(&e))),
            }
        });
    };
    let number_field = move |id: &'static str, label: &'static str, value: RwSignal<String>| {
        view! {
            <label for=id>{label}</label>
            <input id=id type="number" min="0" max="365" step="1" inputmode="numeric"
                autocomplete="off" class="repeat-number"
                prop:value=move || value.get()
                on:input=move |ev| value.set(event_target_value(&ev))/>
        }
    };
    view! {
        <Modal open=open label="Task template" inner_open=suggest.open>
            <form class="view-form template-form" on:submit=submit>
                <h2>{move || if editing.get().is_some() { "Edit task template" } else { "New task template" }}</h2>
                <label for="template-text">"Task"</label>
                <TagTitleInput id="template-text" list_id="template-text-list" value=text
                    suggest=suggest placeholder="Title #tag"/>
                <label for="template-description">"Description"</label>
                <textarea id="template-description" rows="4" maxlength="2000"
                    prop:value=move || description.get()
                    on:input=move |ev| description.set(event_target_value(&ev))></textarea>
                <div class="detail-dates">
                    {number_field("template-due", "Due (days after use)", due)}
                    {number_field("template-start", "Start (days after use)", start)}
                    <RepeatSection state=repeat due=due_date today=today
                        on_change=Callback::new(|()| {}) id="template_repeat".to_owned()/>
                    <RemindSection remind=remind due=due_date
                        on_change=Callback::new(|()| {}) id="template_remind".to_owned()/>
                </div>
                <p class="muted">"Leave the days empty for no date; 0 is the day the template is used."</p>
                <p class="error-banner" role="alert" hidden=move || error.get().is_none()>
                    {move || error.get().map(|code| task_error_message(&code))}
                </p>
                <div class="confirm-actions">
                    <button type="submit" disabled=move || pending.get()>"Save"</button>
                    <button type="button" class="secondary" on:click=move |_| open.set(false)>"Cancel"</button>
                </div>
            </form>
        </Modal>
    }
}

/// One task line in the event template dialog: a key for the list and the three
/// fields as typed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    /// Unique within the dialog (a counter), for the keyed list.
    key: u32,
    /// The text with `#tag` words.
    text: String,
    /// The phase word (EV001 phases): `before`, `start_day`, `during`, `after`.
    phase: String,
    /// The days for the phase (empty: no due date).
    days: String,
}

/// What the days of a line count in its phase, for the field's label.
fn days_label(phase: &str) -> &'static str {
    match Phase::parse(phase).unwrap_or_default() {
        Phase::Before => "days before the start",
        Phase::StartDay => "0 for due on the start day, empty for no due date",
        Phase::During => "days after the start",
        Phase::After => "days after the end (0 = the day after)",
    }
}

/// The event template dialog. `open` is set by the page; `editing` is the
/// template being edited (`None`: a new one). Opening fills the fields from it and
/// reads the checklist of recurring tasks. `on_saved` runs after a successful
/// save.
#[component]
pub fn EventTemplateDialog(
    open: RwSignal<bool>,
    editing: RwSignal<Option<EventTemplate>>,
    on_saved: Callback<()>,
) -> impl IntoView {
    let name = RwSignal::new(String::new());
    let length = RwSignal::new(String::new());
    let tags = RwSignal::new(Vec::<TagView>::new());
    let paused = RwSignal::new(Vec::<String>::new());
    let lines = RwSignal::new(Vec::<Line>::new());
    let next_key = StoredValue::new(0u32);
    let error = RwSignal::new(None::<String>);
    let pending = RwSignal::new(false);
    let picker_open = RwSignal::new(false);
    let recurring = Resource::new(
        move || open.get(),
        |is_open| async move {
            if is_open {
                list_recurring_tasks().await.unwrap_or_default()
            } else {
                Vec::new()
            }
        },
    );
    let new_key = move || {
        let key = next_key.get_value();
        next_key.set_value(key + 1);
        key
    };
    Effect::new(move |_| {
        if !open.get() {
            return;
        }
        let template = editing.get_untracked();
        let template = template.as_ref();
        name.set(template.map(|t| t.name.clone()).unwrap_or_default());
        length.set(
            template
                .map(|t| t.length_days.to_string())
                .unwrap_or_default(),
        );
        tags.set(template.map(|t| t.tags.clone()).unwrap_or_default());
        paused.set(template.map(|t| t.pauses.clone()).unwrap_or_default());
        lines.set(
            template
                .map(|t| t.tasks.clone())
                .unwrap_or_default()
                .into_iter()
                .map(|line| Line {
                    key: new_key(),
                    text: line.text,
                    phase: line.phase,
                    days: number_text(line.days_before),
                })
                .collect(),
        );
        error.set(None);
    });
    let pick_tag = Callback::new(move |entry: Suggestion| {
        if let Suggestion::Tag(tag) = entry {
            tags.update(|list| {
                if !list.contains(&tag) {
                    list.push(tag);
                }
            });
        }
    });
    let remove_tag =
        Callback::new(move |tag: TagView| tags.update(|list| list.retain(|t| *t != tag)));
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if pending.get_untracked() {
            return;
        }
        pending.set(true);
        error.set(None);
        let id = editing.get_untracked().map(|t| t.id).unwrap_or_default();
        let tag_handles = tags
            .get_untracked()
            .iter()
            .map(|t| t.id.clone())
            .collect::<Vec<_>>()
            .join(" ");
        let pause_handles = paused.get_untracked().join(" ");
        // Rows with an empty text are left out (design/templates.md); the server
        // still refuses a blank line.
        let task_lines = lines
            .get_untracked()
            .iter()
            .filter(|line| !line.text.trim().is_empty())
            .map(|line| format!("{}\t{}\t{}", line.phase, line.days.trim(), line.text))
            .collect::<Vec<_>>()
            .join("\n");
        spawn_local(async move {
            let result = save_event_template(
                id,
                name.get_untracked(),
                length.get_untracked(),
                tag_handles,
                pause_handles,
                task_lines,
            )
            .await;
            pending.set(false);
            match result {
                Ok(_) => {
                    open.set(false);
                    on_saved.run(());
                }
                Err(e) => error.set(Some(error_code(&e))),
            }
        });
    };
    let checklist = move || {
        recurring.get().map(|tasks| {
            if tasks.is_empty() {
                return view! { <p class="muted">"No recurring tasks."</p> }.into_any();
            }
            tasks
                .into_iter()
                .map(|task| {
                    let id = task.id.clone();
                    let toggled = task.id.clone();
                    view! {
                        <label>
                            <input type="checkbox"
                                prop:checked=move || paused.get().contains(&id)
                                on:change=move |ev| {
                                    let on = event_target_checked(&ev);
                                    paused.update(|list| {
                                        list.retain(|h| *h != toggled);
                                        if on {
                                            list.push(toggled.clone());
                                        }
                                    });
                                }/>
                            <span>{task.title}</span>
                            <span class="muted">{task.rule}</span>
                        </label>
                    }
                })
                .collect_view()
                .into_any()
        })
    };
    let set_line = move |key: u32, change: fn(&mut Line, String), value: String| {
        lines.update(|list| {
            if let Some(line) = list.iter_mut().find(|l| l.key == key) {
                change(line, value);
            }
        });
    };
    let line_value = move |key: u32, pick: fn(&Line) -> String| {
        lines.with(|list| {
            list.iter()
                .find(|l| l.key == key)
                .map(pick)
                .unwrap_or_default()
        })
    };
    let choice_open = RwSignal::new(false);
    let room = Signal::derive(move || lines.with(|l| MAX_LINES.saturating_sub(l.len())));
    // New lines start in the Before phase with no due date.
    let add_lines = move |texts: Vec<String>| {
        lines.update(|list| {
            list.extend(texts.into_iter().map(|text| Line {
                key: new_key(),
                text,
                phase: Phase::Before.as_str().to_owned(),
                days: String::new(),
            }));
        });
    };
    // Keyed, so typing in a line keeps its fields (and the focus).
    let line_rows = move || {
        view! {
            <For each=move || lines.get() key=|line| line.key children=move |line| {
                let key = line.key;
                let number = move || {
                    lines.with(|list| list.iter().position(|l| l.key == key).unwrap_or(0) + 1)
                };
                view! {
                    <li class="template-line">
                        <input type="text" maxlength="200" autocomplete="off"
                            aria-label=move || format!("Task {}", number()) placeholder="Title #tag"
                            prop:value=move || line_value(key, |l| l.text.clone())
                            on:input=move |ev| set_line(key, |l, v| l.text = v, event_target_value(&ev))/>
                        <select aria-label=move || format!("Task {}: phase", number())
                            on:change=move |ev| set_line(key, |l, v| l.phase = v, event_target_value(&ev))>
                            {Phase::ALL.into_iter().map(|p| view! {
                                <option value=p.as_str() selected=p.as_str() == line.phase>{p.label()}</option>
                            }).collect_view()}
                        </select>
                        <input type="number" min="0" max="365" step="1" inputmode="numeric"
                            class="repeat-number" autocomplete="off" placeholder="Days"
                            aria-label=move || format!(
                                "Task {}: {}", number(), days_label(&line_value(key, |l| l.phase.clone()))
                            )
                            prop:value=move || line_value(key, |l| l.days.clone())
                            on:input=move |ev| set_line(key, |l, v| l.days = v, event_target_value(&ev))/>
                        <button type="button" class="secondary"
                            aria-label=move || format!("Remove task {}", number())
                            on:click=move |_| lines.update(|list| list.retain(|l| l.key != key))>"×"</button>
                    </li>
                }
            }/>
        }
    };
    view! {
        <Modal open=open label="Event template" inner_open=picker_open>
            <form class="view-form template-form" on:submit=submit>
                <h2>{move || if editing.get().is_some() { "Edit event template" } else { "New event template" }}</h2>
                <label for="event-template-name">"Name"</label>
                <input id="event-template-name" type="text" maxlength="50" autocomplete="off"
                    prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))/>
                <label for="event-template-length">"Length (days)"</label>
                <input id="event-template-length" type="number" min="1" max="366" step="1"
                    inputmode="numeric" autocomplete="off" class="repeat-number"
                    prop:value=move || length.get()
                    on:input=move |ev| length.set(event_target_value(&ev))/>
                <div class="detail-tags">
                    <span class="label">"Tags"</span>
                    <TagChips tags=tags id_prefix="event-template" on_remove=remove_tag/>
                    <TagPicker list_id="event-template-tag-list" input_id="event-template-tag-input"
                        create=CreateEntry::Never on_pick=pick_tag open=picker_open/>
                </div>
                <fieldset class="event-pauses">
                    <legend>"Pause recurring tasks during the event"</legend>
                    <Suspense fallback=|| view! { <p class="muted">"Loading…"</p> }>
                        {checklist}
                    </Suspense>
                </fieldset>
                <fieldset class="template-lines">
                    <legend>"Tasks"</legend>
                    <ol class="template-line-list">{line_rows}</ol>
                    <div class="template-line-actions">
                        <button type="button" class="secondary"
                            disabled=move || room.get() == 0
                            on:click=move |_| add_lines(vec![String::new()])>"Add task"</button>
                        <button type="button" class="secondary"
                            disabled=move || room.get() == 0
                            on:click=move |_| choice_open.set(true)>"Choose tasks"</button>
                    </div>
                </fieldset>
                <p class="error-banner" role="alert" hidden=move || error.get().is_none()>
                    {move || error.get().map(|code| task_error_message(&code))}
                </p>
                <div class="confirm-actions">
                    <button type="submit" disabled=move || pending.get()>"Save"</button>
                    <button type="button" class="secondary" on:click=move |_| open.set(false)>"Cancel"</button>
                </div>
            </form>
        </Modal>
        <TaskChoiceDialog open=choice_open room=room on_add=Callback::new(add_lines)/>
    }
}
