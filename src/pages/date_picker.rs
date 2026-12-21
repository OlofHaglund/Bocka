//! The calendar field of the create form and the date text helpers.
//!
//! A native date input is drawn by the browser in the browser's locale, so a
//! page can't choose its format or hide the year. This field always shows
//! `YYYY-MM-DD` without the year when it is the current year (see
//! `design/task-model.md`). The form still submits a full `YYYY-MM-DD`.

use leptos::{html, prelude::*};

use super::{browser, reminders::enable_push};

use crate::tasks::{
    recurrence::{RecurText, Weekdays, next_due_until, parse_fields, parse_until, weekday_name},
    validation::parse_date,
};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

/// First and last month the calendar can show, matching the server's date range.
const FIRST_MONTH: i32 = 2000 * 12;
const LAST_MONTH: i32 = 2100 * 12 + 11;

/// Splits `YYYY-MM-DD` into year, month and day, if it has that shape.
pub fn parse(date: &str) -> Option<(i32, u32, u32)> {
    let mut parts = date.splitn(3, '-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok()?;
    let day = parts.next()?.parse().ok()?;
    Some((year, month, day))
}

/// Number of days in `month` (1 to 12) of `year`.
pub fn days_in_month(year: i32, month: u32) -> u32 {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Weekday of the first day of `month`, with Monday as 0 and Sunday as 6.
pub fn first_weekday(year: i32, month: u32) -> u32 {
    const OFFSETS: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    let sunday_based = (y + y / 4 - y / 100 + y / 400 + OFFSETS[month as usize - 1] + 1) % 7;
    (sunday_based as u32 + 6) % 7
}

/// The day after `date`, or an empty string if `date` has the wrong shape.
pub fn next_day(date: &str) -> String {
    let Some((year, month, day)) = parse(date) else {
        return String::new();
    };
    if day < days_in_month(year, month) {
        format!("{year:04}-{month:02}-{:02}", day + 1)
    } else if month < 12 {
        format!("{year:04}-{:02}-01", month + 1)
    } else {
        format!("{:04}-01-01", year + 1)
    }
}

/// `date` for display: `MM-DD` in the same year as `today`, otherwise unchanged.
pub fn short_date(date: &str, today: &str) -> String {
    match (parse(date), parse(today)) {
        (Some((year, month, day)), Some((this_year, ..))) if year == this_year => {
            format!("{month:02}-{day:02}")
        }
        _ => date.to_owned(),
    }
}

/// The month `delta` months from `(year, month)`, kept within the allowed range.
pub fn shift_month((year, month): (i32, u32), delta: i32) -> (i32, u32) {
    let shifted = (year * 12 + month as i32 - 1 + delta).clamp(FIRST_MONTH, LAST_MONTH);
    (shifted / 12, (shifted % 12) as u32 + 1)
}

/// The month to open the calendar on: that of `value`, or else that of `today`.
fn month_of(value: &str, today: &str) -> (i32, u32) {
    parse(value)
        .or_else(|| parse(today))
        .map_or((2000, 1), |(year, month, _)| (year, month))
}

/// The kinds of repeat in the order of the Repeat list: the kind name and its
/// label ("Does not repeat" is the empty kind).
const REPEAT_KINDS: [(&str, &str); 6] = [
    ("", "Does not repeat"),
    ("weekly", "Weekly"),
    ("monthly_day", "Monthly"),
    ("yearly", "Yearly"),
    ("interval", "Every N days, weeks or months"),
    ("after_done", "N days, weeks or months after completion"),
];

/// The day of a monthly rule on the first day of the month.
const FIRST_DAY: &str = "1";
/// The day of a monthly rule on the last day: shorter months use their last day.
const LAST_DAY: &str = "31";

/// The state of a Repeat section: the request fields of a rule (see
/// `design/recurrence.md`), one signal each. Only the fields the chosen kind uses
/// are filled, so the values can be submitted as they are. `Copy`, so it can live
/// in the page next to the other draft state.
#[derive(Clone, Copy)]
pub struct RepeatState {
    /// The kind name, empty for "Does not repeat".
    kind: RwSignal<String>,
    /// `n` of `interval` and `after_done`.
    n: RwSignal<String>,
    /// `day`, `week` or `month`.
    unit: RwSignal<String>,
    /// The [`Weekdays`] as text.
    weekday: RwSignal<String>,
    /// Month 1 to 12.
    month: RwSignal<String>,
    /// Day of the month.
    day: RwSignal<String>,
    /// The last day (`YYYY-MM-DD`), empty for "Forever".
    until: RwSignal<String>,
}

impl Default for RepeatState {
    /// A state without a rule.
    fn default() -> Self {
        Self {
            kind: RwSignal::new(String::new()),
            n: RwSignal::new(String::new()),
            unit: RwSignal::new(String::new()),
            weekday: RwSignal::new(String::new()),
            month: RwSignal::new(String::new()),
            day: RwSignal::new(String::new()),
            until: RwSignal::new(String::new()),
        }
    }
}

impl RepeatState {
    /// A state without a rule.
    pub fn new() -> Self {
        Self::default()
    }

    /// The current fields as text.
    pub fn get(&self) -> RecurText {
        RecurText {
            recur: self.kind.get(),
            n: self.n.get(),
            unit: self.unit.get(),
            weekday: self.weekday.get(),
            month: self.month.get(),
            day: self.day.get(),
            until: self.until.get(),
        }
    }

    /// The current fields as text, without subscribing.
    pub fn get_untracked(&self) -> RecurText {
        RecurText {
            recur: self.kind.get_untracked(),
            n: self.n.get_untracked(),
            unit: self.unit.get_untracked(),
            weekday: self.weekday.get_untracked(),
            month: self.month.get_untracked(),
            day: self.day.get_untracked(),
            until: self.until.get_untracked(),
        }
    }

    /// Replaces all fields. The stored kinds `monthly_first` and `monthly_last` are
    /// shown as the same rule on a day: "Monthly" on day 1 or 31.
    pub fn set(&self, text: &RecurText) {
        let (kind, day) = match text.recur.as_str() {
            "monthly_first" => ("monthly_day", FIRST_DAY),
            "monthly_last" => ("monthly_day", LAST_DAY),
            kind => (kind, text.day.as_str()),
        };
        self.kind.set(kind.to_owned());
        self.n.set(text.n.clone());
        self.unit.set(text.unit.clone());
        self.weekday.set(text.weekday.clone());
        self.month.set(text.month.clone());
        self.day.set(day.to_owned());
        self.until.set(text.until.clone());
    }
}

/// A list of options with `selected` marking the one equal to `current`. It is set
/// as a property: browsers ignore the attribute once the user has made a choice, so
/// a reset form would keep showing the old one.
fn options(choices: Vec<(String, String)>, current: RwSignal<String>) -> impl IntoView {
    choices
        .into_iter()
        .map(|(value, label)| {
            let mine = value.clone();
            view! {
                <option value=value prop:selected=move || current.get() == mine>{label}</option>
            }
        })
        .collect_view()
}

/// The weekdays of a weekly rule as a row of toggle buttons, Monday first
/// (`design/TK001-create-task.md`). The last chosen day stays on.
#[component]
fn WeekdayRow(weekday: RwSignal<String>, on_change: Callback<()>) -> impl IntoView {
    let chosen = move || Weekdays::parse(&weekday.get());
    let buttons = (1..=7u32)
        .map(|day| {
            let name = weekday_name(day);
            view! {
                <button type="button" class="repeat-toggle" aria-label=name title=name
                    aria-pressed=move || chosen().is_some_and(|c| c.contains(day)).to_string()
                    on:click=move |_| {
                        let next = Weekdays::parse(&weekday.get_untracked())
                            .and_then(|c| c.toggled(day));
                        if let Some(next) = next {
                            weekday.set(next.to_string());
                            on_change.run(());
                        }
                    }>
                    {&name[..1]}
                </button>
            }
        })
        .collect_view();
    view! { <span class="weekday-row" role="group" aria-label="Weekdays">{buttons}</span> }
}

/// The parameters of a weekly rule: the weekday row and two buttons that fill it,
/// "Daily" (all days) and "Workdays" (Monday to Friday).
#[component]
fn WeeklyParams(weekday: RwSignal<String>, on_change: Callback<()>) -> impl IntoView {
    let fill = move |label: &'static str, days: Weekdays| {
        view! {
            <button type="button" class="repeat-toggle" on:click=move |_| {
                weekday.set(days.to_string());
                on_change.run(());
            }>{label}</button>
        }
    };
    view! {
        <WeekdayRow weekday=weekday on_change=on_change/>
        {fill("Daily", Weekdays::ALL)}
        {fill("Workdays", Weekdays::WORKDAYS)}
    }
}

/// The two buttons of a monthly rule that fill its day, "First day" and "Last day";
/// the one that applies is shown as on.
#[component]
fn MonthDayButtons(day: RwSignal<String>, on_change: Callback<()>) -> impl IntoView {
    let fill = move |label: &'static str, value: &'static str| {
        view! {
            <button type="button" class="repeat-toggle"
                aria-pressed=move || (day.get() == value).to_string()
                on:click=move |_| {
                    day.set(value.to_owned());
                    on_change.run(());
                }>{label}</button>
        }
    };
    view! {
        {fill("First day", FIRST_DAY)}
        {fill("Last day", LAST_DAY)}
    }
}

/// How long a rule applies (`design/recurrence.md`, "Forever or until"): "Forever", or
/// "Until" with its last day `until` on a button that opens a calendar. Choosing
/// "Until" starts with the due date `due` (or `today`) and opens the calendar, so what is
/// shown is always what is sent.
#[component]
fn RepeatEnd(
    until: RwSignal<String>,
    #[prop(into)] due: Signal<String>,
    #[prop(into)] today: Signal<String>,
    on_change: Callback<()>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let field_ref = NodeRef::<html::Div>::new();
    browser::close_on_press_outside(open, move || {
        vec![field_ref.get_untracked().map(Into::into)]
    });
    browser::close_on_escape(open, move || field_ref.get_untracked().map(Into::into));
    let on_choice = move |ev| {
        let last = event_target_value(&ev) == "until";
        until.set(match due.get_untracked() {
            _ if !last => String::new(),
            due if due.is_empty() => today.get_untracked(),
            due => due,
        });
        open.set(last);
        on_change.run(());
    };
    view! {
        <div class="repeat-end" node_ref=field_ref>
            <select aria-label="How long it repeats" autocomplete="off" on:change=on_choice>
                <option value="" prop:selected=move || until.get().is_empty()>"Forever"</option>
                <option value="until" prop:selected=move || !until.get().is_empty()>"Until"</option>
            </select>
            {move || (!until.get().is_empty()).then(|| view! {
                <button type="button" class="date-value secondary" aria-label=move || {
                        format!("Last day: {}", until.get())
                    }
                    aria-expanded=move || open.get().to_string()
                    on:click=move |_| open.update(|o| *o = !*o)>
                    {move || short_date(&until.get(), &today.get())}
                </button>
            })}
            {move || open.get().then(|| view! {
                <Calendar value=until today=today on_pick=Callback::new(move |date| {
                    until.set(date);
                    open.set(false);
                    on_change.run(());
                })/>
            })}
        </div>
    }
}

/// The Repeat section under a due date field (always visible): the kind list and
/// the parameters of the chosen kind, with the next due date as a hint. Choosing a
/// kind fills its parameters from the due date `due`; every change calls
/// `on_change`. Also used on its own by the task template dialog (TK008), with
/// the due date that the due offset gives today. With `with_end` there is also the
/// choice between "Forever" and "Until" ([`RepeatEnd`]; not for templates).
#[component]
pub(super) fn RepeatSection(
    state: RepeatState,
    #[prop(into)] due: Signal<String>,
    #[prop(into)] today: Signal<String>,
    on_change: Callback<()>,
    id: String,
    #[prop(optional)] with_end: bool,
) -> impl IntoView {
    let kind_id = format!("{id}_kind");
    let on_kind = move |ev| {
        let kind = event_target_value(&ev);
        let mut defaults = RecurText::defaults(&kind, &due.get_untracked());
        if !kind.is_empty() {
            defaults.until = state.until.get_untracked();
        }
        state.set(&defaults);
        on_change.run(());
    };
    let set_field = move |field: RwSignal<String>| {
        move |ev| {
            field.set(event_target_value(&ev));
            on_change.run(());
        }
    };
    let kind_choices: Vec<(String, String)> = REPEAT_KINDS
        .iter()
        .map(|(value, label)| ((*value).to_owned(), (*label).to_owned()))
        .collect();
    let month_choices: Vec<(String, String)> = (1..=12usize)
        .map(|m| (m.to_string(), MONTHS[m - 1].to_owned()))
        .collect();
    let unit_choices: Vec<(String, String)> =
        [("day", "days"), ("week", "weeks"), ("month", "months")]
            .iter()
            .map(|(value, label)| ((*value).to_owned(), (*label).to_owned()))
            .collect();
    let number = move |field: RwSignal<String>, label: &'static str, max: &'static str| {
        view! {
            <input type="number" min="1" max=max step="1" aria-label=label class="repeat-number"
                prop:value=move || field.get() on:change=set_field(field)/>
        }
    };
    let params = move || {
        let kind = state.kind.get();
        match kind.as_str() {
            "weekly" => {
                view! { <WeeklyParams weekday=state.weekday on_change=on_change/> }.into_any()
            }
            "monthly_day" => view! {
                {number(state.day, "Day of the month", "31")}
                <MonthDayButtons day=state.day on_change=on_change/>
            }
            .into_any(),
            "yearly" => view! {
                <select aria-label="Month" on:change=set_field(state.month)>
                    {options(month_choices.clone(), state.month)}
                </select>
                {number(state.day, "Day of the month", "31")}
            }
            .into_any(),
            "interval" | "after_done" => view! {
                {number(state.n, "Number", "365")}
                <select aria-label="Unit" on:change=set_field(state.unit)>
                    {options(unit_choices.clone(), state.unit)}
                </select>
            }
            .into_any(),
            _ => ().into_any(),
        }
    };
    let hint = move || {
        let text = state.get();
        let rule = parse_fields(&text.as_fields()).ok().flatten()?;
        let until = parse_until(&text.as_fields()).ok().flatten();
        let Some(due_date) = parse_date(&due.get()).ok().flatten() else {
            return Some("Set a due date for a repeating task.".to_owned());
        };
        let today_date = parse_date(&today.get()).ok().flatten().unwrap_or(due_date);
        Some(
            match next_due_until(rule, until, due_date, due_date, today_date, &[]) {
                Some(next) => format!(
                    "Next after checking: {}",
                    short_date(&next.to_string(), &today.get())
                ),
                None => "Checking it will complete the task.".to_owned(),
            },
        )
    };
    // A memo: an answered auto-save sets the same kind again, which must not build
    // `RepeatEnd` anew and close its calendar.
    let show_end = Memo::new(move |_| with_end && !state.kind.get().is_empty());
    view! {
        // A label and one control cell, like a date field, so the section lines up
        // in the two-column grids of the create form and the detail dialog.
        <label for=kind_id.clone() class="repeat-label">"Repeat"</label>
        <div class="repeat-section">
            // No autocomplete: a reload must not bring back an old choice.
            <select id=kind_id autocomplete="off" on:change=on_kind>
                {options(kind_choices, state.kind)}
            </select>
            <span class="repeat-params">{params}</span>
            {move || show_end.get().then(|| view! {
                <RepeatEnd until=state.until due=due today=today on_change=on_change/>
            })}
            <p class="muted repeat-hint">{hint}</p>
        </div>
    }
}

/// The Remind me section under Repeat: "No reminder" or an hour (00 to 23) and a
/// minute (steps of 5), 24-hour. `remind` holds `HH:MM` or an empty text, the field
/// `remind_at`. Needs a due date `due`; choosing a time turns notifications on for
/// this browser (permission, subscription) and every change calls `on_change`.
/// Also used on its own by the task template dialog (TK008).
#[component]
pub(super) fn RemindSection(
    remind: RwSignal<String>,
    #[prop(into)] due: Signal<String>,
    on_change: Callback<()>,
    id: String,
) -> impl IntoView {
    let note = RwSignal::new(String::new());
    let hour_id = format!("{id}_hour");
    let part =
        move |range: std::ops::Range<usize>| remind.get().get(range).unwrap_or("").to_owned();
    let set = move |value: String| {
        let chosen = !value.is_empty();
        remind.set(value);
        note.set(String::new());
        on_change.run(());
        if chosen {
            enable_push(note, "The reminder still shows in the app.");
        }
    };
    let on_hour = move |ev| {
        let hour = event_target_value(&ev);
        if hour.is_empty() {
            set(String::new());
        } else {
            let minute = part(3..5);
            let minute = if minute.is_empty() {
                "00"
            } else {
                minute.as_str()
            };
            set(format!("{hour}:{minute}"));
        }
    };
    let on_minute = move |ev| {
        let hour = part(0..2);
        if !hour.is_empty() {
            set(format!("{hour}:{}", event_target_value(&ev)));
        }
    };
    let hours = (0..24u32)
        .map(|h| {
            let value = format!("{h:02}");
            let mine = value.clone();
            view! { <option value=value prop:selected=move || part(0..2) == mine>{mine.clone()}</option> }
        })
        .collect_view();
    // Built on each render: views are not `Clone` in every build configuration
    // (`cargo leptos` debug builds erase component types).
    let minutes = move || {
        (0..12u32)
            .map(|m| {
                let value = format!("{:02}", m * 5);
                let mine = value.clone();
                view! { <option value=value prop:selected=move || part(3..5) == mine>{mine.clone()}</option> }
            })
            .collect_view()
    };
    let hint = move || {
        let time = remind.get();
        if due.get().is_empty() && time.is_empty() {
            "Set a due date for a reminder.".to_owned()
        } else if time.is_empty() {
            String::new()
        } else {
            format!("Reminds you at {time} on the due date.")
        }
    };
    view! {
        <label for=hour_id.clone() class="repeat-label">"Remind me"</label>
        <div class="repeat-section remind-section">
            <select id=hour_id aria-label="Reminder hour" autocomplete="off"
                disabled=move || due.get().is_empty() && remind.get().is_empty()
                on:change=on_hour>
                <option value="" prop:selected=move || remind.get().is_empty()>"No reminder"</option>
                {hours}
            </select>
            {move || (!remind.get().is_empty()).then(|| view! {
                <span>":"</span>
                <select aria-label="Reminder minute" on:change=on_minute>{minutes()}</select>
            })}
            <p class="muted repeat-hint">{hint}</p>
            <p class="muted repeat-hint" role="status">{move || note.get()}</p>
        </div>
    }
}

/// A month calendar with buttons for the previous and next month and year. It
/// opens on the month of `value` (of `after` when that is later, of `today` when
/// both are empty) and calls `on_pick` with the day
/// clicked as `YYYY-MM-DD`. Days up to and including `after` cannot be chosen
/// (empty: every day can).
#[component]
pub fn Calendar(
    #[prop(into)] value: Signal<String>,
    #[prop(into)] today: Signal<String>,
    #[prop(optional)] after: String,
    on_pick: Callback<String>,
) -> impl IntoView {
    let opens_on = value.get_untracked().max(after.clone());
    let shown = RwSignal::new(month_of(&opens_on, &today.get_untracked()));
    let move_by = move |delta: i32| shown.update(|m| *m = shift_month(*m, delta));
    let days = move || {
        let (year, month) = shown.get();
        let selected = value.get();
        let blanks = (0..first_weekday(year, month)).map(|_| view! { <span></span> }.into_any());
        let buttons = (1..=days_in_month(year, month)).map(|day| {
            let date = format!("{year:04}-{month:02}-{day:02}");
            let is_selected = date == selected;
            let class = match (is_selected, today.get() == date) {
                (true, _) => "calendar-day selected",
                (false, true) => "calendar-day today",
                (false, false) => "calendar-day",
            };
            let label = date.clone();
            view! {
                <button type="button" class=class aria-label=label
                    aria-pressed=is_selected.to_string()
                    disabled=date <= after
                    on:click=move |_| on_pick.run(date.clone())>
                    {day}
                </button>
            }
            .into_any()
        });
        blanks.chain(buttons).collect_view()
    };
    view! {
        <div class="calendar">
            <div class="calendar-header">
                <button type="button" aria-label="Previous year"
                    on:click=move |_| move_by(-12)>"«"</button>
                <button type="button" aria-label="Previous month"
                    on:click=move |_| move_by(-1)>"‹"</button>
                <strong>
                    {move || {
                        let (year, month) = shown.get();
                        let name = MONTHS[month as usize - 1];
                        let this_year = parse(&today.get()).map(|d| d.0);
                        if this_year == Some(year) {
                            name.to_owned()
                        } else {
                            format!("{name} {year}")
                        }
                    }}
                </strong>
                <button type="button" aria-label="Next month"
                    on:click=move |_| move_by(1)>"›"</button>
                <button type="button" aria-label="Next year"
                    on:click=move |_| move_by(12)>"»"</button>
            </div>
            <div class="calendar-grid">
                {WEEKDAYS.map(|d| view! { <span class="muted">{d}</span> }).collect_view()}
                {days}
            </div>
        </div>
    }
}

/// One optional date: a button showing the value that opens a month calendar,
/// and a clear button. Submits a full `YYYY-MM-DD` as the form field `name`.
/// `today` may change while the field is shown (it arrives with the list).
/// With `repeat` (the due date field) a Repeat section is shown under the field for
/// that state, submitted as the fields `recur`, `recur_n`, `recur_unit`,
/// `recur_weekday`, `recur_month`, `recur_day` and `recur_until`; `on_repeat` is called when it
/// changes. With `remind` (also the due date field) a Remind me section follows,
/// submitted as the field `remind_at`; `on_remind` is called when it changes.
/// The month calendar closes on a pointer press outside the field and its label,
/// and on Escape, which then closes nothing else. Whether it is open is kept
/// in `open`, if given, so that it survives the field being drawn anew.
#[component]
pub fn DateField(
    label: &'static str,
    name: &'static str,
    #[prop(into)] value: Signal<String>,
    #[prop(into)] today: Signal<String>,
    on_pick: Callback<String>,
    #[prop(optional)] repeat: Option<RepeatState>,
    #[prop(optional)] on_repeat: Option<Callback<()>>,
    #[prop(optional)] remind: Option<RwSignal<String>>,
    #[prop(optional)] on_remind: Option<Callback<()>>,
    #[prop(optional)] open: Option<RwSignal<bool>>,
) -> impl IntoView {
    let open = open.unwrap_or_else(|| RwSignal::new(false));
    let field_ref = NodeRef::<html::Div>::new();
    let label_ref = NodeRef::<html::Label>::new();
    // The label counts as inside: a click on it is also a click on the button, which
    // closes the calendar. Closed by the press already, that click would open it again.
    browser::close_on_press_outside(open, move || {
        vec![
            field_ref.get_untracked().map(Into::into),
            label_ref.get_untracked().map(Into::into),
        ]
    });
    browser::close_on_escape(open, move || field_ref.get_untracked().map(Into::into));
    let button_id = format!("{name}_button");
    let repeat_id = format!("{name}_repeat");
    let remind_id = format!("{name}_remind");
    let remind_field = remind.map(|state| {
        view! { <input name="remind_at" type="hidden" prop:value=move || state.get()/> }
    });
    let repeat_fields = repeat.map(|state| {
        view! {
            <input name="recur" type="hidden" prop:value=move || state.kind.get()/>
            <input name="recur_n" type="hidden" prop:value=move || state.n.get()/>
            <input name="recur_unit" type="hidden" prop:value=move || state.unit.get()/>
            <input name="recur_weekday" type="hidden" prop:value=move || state.weekday.get()/>
            <input name="recur_month" type="hidden" prop:value=move || state.month.get()/>
            <input name="recur_day" type="hidden" prop:value=move || state.day.get()/>
            <input name="recur_until" type="hidden" prop:value=move || state.until.get()/>
        }
    });
    view! {
        <label for=button_id.clone() node_ref=label_ref>{label}</label>
        <div class="date-field" node_ref=field_ref>
            <input name=name type="hidden" value=move || value.get()/>
            {repeat_fields}
            {remind_field}
            <button id=button_id type="button" class="date-value secondary"
                aria-expanded=move || open.get().to_string()
                on:click=move |_| {
                    open.update(|o| *o = !*o);
                }>
                {move || {
                    let date = value.get();
                    if date.is_empty() {
                        "Not set".to_owned()
                    } else {
                        short_date(&date, &today.get())
                    }
                }}
            </button>
            {move || (!value.get().is_empty()).then(|| view! {
                <button type="button" class="date-clear" aria-label=format!("Clear {label}")
                    on:click=move |_| {
                        // A reminder needs a due date: clearing it clears the reminder.
                        if let Some(state) = remind {
                            state.set(String::new());
                        }
                        on_pick.run(String::new());
                    }>"×"</button>
            })}
            {move || open.get().then(|| view! {
                <Calendar value=value today=today on_pick=Callback::new(move |date| {
                    on_pick.run(date);
                    open.set(false);
                })/>
            })}
        </div>
        // Always visible under the due date, not inside the calendar: picking a
        // day closes the calendar, which used to hide the Repeat options.
        {repeat.map(|state| view! {
            <RepeatSection state=state due=value today=today id=repeat_id.clone() with_end=true
                on_change=on_repeat.unwrap_or(Callback::new(|()| {}))/>
        })}
        {remind.map(|state| view! {
            <RemindSection remind=state due=value id=remind_id.clone()
                on_change=on_remind.unwrap_or(Callback::new(|()| {}))/>
        })}
    }
}

#[cfg(test)]
mod tests;
