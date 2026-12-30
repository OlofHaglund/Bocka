//! The "When checked" (TK012, `design/actions.md`) and "When the time is up" (TK013)
//! sections of the task detail view: the actions that run then, with "Add action" and buttons to move
//! and remove them. A change is handed to the dialog's save queue as the whole list;
//! lines without a title are left out. Titles are input values, never markup.

use leptos::prelude::*;

use super::{local::is_local, reminders::enable_push};
use crate::tasks::actions::{ActionKind, MAX_ACTIONS, TaskAction};

/// One action as edited.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    /// Identifies the line while the dialog is open.
    key: u32,
    /// What the action does.
    kind: ActionKind,
    /// The title field.
    text: String,
    /// The days field.
    days: String,
}

/// The actions of the open task as edited. `Copy`; lives in the dialog's state.
#[derive(Clone, Copy)]
pub struct ActionLines {
    /// The lines in order.
    lines: RwSignal<Vec<Line>>,
    /// The next line's key.
    next_key: StoredValue<u32>,
}

impl Default for ActionLines {
    /// No actions.
    fn default() -> Self {
        Self {
            lines: RwSignal::new(Vec::new()),
            next_key: StoredValue::new(0),
        }
    }
}

impl ActionLines {
    /// A key that no line has had.
    fn new_key(self) -> u32 {
        self.next_key.update_value(|key| *key += 1);
        self.next_key.get_value()
    }

    /// Shows the stored actions.
    pub fn fill(self, actions: Vec<TaskAction>) {
        let lines = actions
            .into_iter()
            .map(|action| Line {
                key: self.new_key(),
                kind: ActionKind::parse(&action.kind).unwrap_or(ActionKind::CreateTask),
                text: action.text,
                days: action.days.map(|n| n.to_string()).unwrap_or_default(),
            })
            .collect();
        self.lines.set(lines);
    }

    /// The `actions` field of `save_task_actions`: one line per action. One that needs a
    /// title and has none is left out, and so is a field that the type doesn't show.
    pub fn to_field(self) -> String {
        self.lines.with_untracked(|lines| {
            lines
                .iter()
                .filter(|line| line.kind == ActionKind::Notify || !line.text.trim().is_empty())
                .map(|line| {
                    let days = line.days.trim().replace('\t', " ");
                    let (days, text) = match line.kind {
                        ActionKind::CreateTask => (days.as_str(), line.text.trim()),
                        ActionKind::ChangeTitle => ("", line.text.trim()),
                        ActionKind::Notify => ("", ""),
                    };
                    format!("{}\t{days}\t{text}", line.kind.as_str())
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    /// Changes the line `key`.
    fn change(self, key: u32, change: impl FnOnce(&mut Line)) {
        self.lines.update(|lines| {
            if let Some(line) = lines.iter_mut().find(|line| line.key == key) {
                change(line);
            }
        });
    }

    /// The place of the line `key`, from 0.
    fn position(self, key: u32) -> usize {
        self.lines
            .with(|lines| lines.iter().position(|line| line.key == key))
            .unwrap_or(0)
    }

    /// Moves the line `key` one place up or down.
    fn shift(self, key: u32, up: bool) {
        self.lines.update(|lines| {
            let Some(from) = lines.iter().position(|line| line.key == key) else {
                return;
            };
            let to = if up { from.wrapping_sub(1) } else { from + 1 };
            if to < lines.len() {
                lines.swap(from, to);
            }
        });
    }
}

/// The section. `on_change` is called after every finished change; `invalid` marks that
/// the last save failed.
#[component]
pub fn ActionsSection(
    /// The heading: when the actions run.
    heading: &'static str,
    /// The id of the heading.
    id: &'static str,
    /// What the days count from, for the note.
    day: &'static str,
    actions: ActionLines,
    on_change: Callback<()>,
    #[prop(into)] invalid: Signal<bool>,
) -> impl IntoView {
    let lines = actions.lines;
    let value = move |key: u32, pick: fn(&Line) -> String| {
        lines.with(|list| {
            list.iter()
                .find(|line| line.key == key)
                .map(pick)
                .unwrap_or_default()
        })
    };
    // Why this browser can't show notifications, after choosing "Notify my devices".
    let note = RwSignal::new(String::new());
    let has_days =
        move || lines.with(|list| list.iter().any(|line| line.kind == ActionKind::CreateTask));
    let full = move || lines.with(Vec::len) >= MAX_ACTIONS;
    view! {
        <div class="detail-actions-section" role="group" aria-labelledby=id>
            <h3 id=id>{heading}</h3>
            <ol class="template-line-list" hidden=move || lines.with(Vec::is_empty)>
                // Keyed, so typing in a line and moving it keep its fields.
                <For each=move || lines.get() key=|line| line.key children=move |line| {
                    let key = line.key;
                    let kind = move || lines.with(|list| {
                        list.iter().find(|l| l.key == key).map_or(line.kind, |l| l.kind)
                    });
                    let number = move || actions.position(key) + 1;
                    let last = move || number() >= lines.with(Vec::len);
                    view! {
                        <li class="template-line action-line">
                            <select class="action-kind" autocomplete="off"
                                aria-label=move || format!("Action {}: what it does", number())
                                prop:value=move || kind().as_str()
                                on:change=move |ev| {
                                    let chosen = event_target_value(&ev);
                                    let Some(chosen) = ActionKind::parse(&chosen) else {
                                        return;
                                    };
                                    actions.change(key, |line| line.kind = chosen);
                                    note.set(String::new());
                                    if chosen == ActionKind::Notify {
                                        enable_push(note, "The other actions still run.");
                                    }
                                    on_change.run(());
                                }>
                                {ActionKind::ALL.into_iter()
                                    // Without a server only shown where a restored task has it.
                                    .filter(|k| *k != ActionKind::Notify || line.kind == *k || !is_local())
                                    .map(|k| view! {
                                    <option value=k.as_str() selected=k == line.kind>{k.label()}</option>
                                }).collect_view()}
                            </select>
                            <input type="text" maxlength="200" autocomplete="off"
                                hidden=move || kind() == ActionKind::Notify
                                placeholder=move || if kind() == ActionKind::CreateTask { "Title #tag" } else { "New title" }
                                aria-label=move || if kind() == ActionKind::CreateTask {
                                    format!("Action {}: title of the new task", number())
                                } else {
                                    format!("Action {}: the new title", number())
                                }
                                prop:value=move || value(key, |line| line.text.clone())
                                on:input=move |ev| actions.change(key, |line| line.text = event_target_value(&ev))
                                on:change=move |_| on_change.run(())/>
                            <label class="action-days" hidden=move || kind() != ActionKind::CreateTask>
                                "Due in"
                                // Not a number field: it would hide a wrong value instead of refusing it.
                                <input type="text" maxlength="4" inputmode="numeric" autocomplete="off"
                                    aria-label=move || format!("Action {}: due in days, empty for no due date", number())
                                    prop:value=move || value(key, |line| line.days.clone())
                                    on:input=move |ev| actions.change(key, |line| line.days = event_target_value(&ev))
                                    on:change=move |_| on_change.run(())/>
                                "days"
                            </label>
                            <button type="button" class="secondary"
                                aria-label=move || format!("Move action {} up", number())
                                disabled=move || actions.position(key) == 0
                                on:click=move |_| {
                                    actions.shift(key, true);
                                    on_change.run(());
                                }>"↑"</button>
                            <button type="button" class="secondary"
                                aria-label=move || format!("Move action {} down", number())
                                disabled=last
                                on:click=move |_| {
                                    actions.shift(key, false);
                                    on_change.run(());
                                }>"↓"</button>
                            <button type="button" class="secondary"
                                aria-label=move || format!("Remove action {}", number())
                                on:click=move |_| {
                                    lines.update(|list| list.retain(|line| line.key != key));
                                    on_change.run(());
                                }>"×"</button>
                        </li>
                    }
                }/>
            </ol>
            <p class="muted" hidden=move || !has_days()>
                "The days count from "{day}". Leave them empty for no due date."
            </p>
            <p class="muted" role="status" hidden=move || note.with(String::is_empty)>{move || note.get()}</p>
            <p class="field-error" role="alert" hidden=move || !invalid.get()>
                "These actions were not saved."
            </p>
            <button type="button" class="secondary" disabled=full
                on:click=move |_| {
                    let key = actions.new_key();
                    lines.update(|list| list.push(Line { key, kind: ActionKind::CreateTask, text: String::new(), days: String::new() }));
                }>"Add action"</button>
        </div>
    }
}
