//! The task lines of an event template, listed read-only and grouped by phase
//! (EV002 update, `design/templates.md` "Listing the task lines"): shared by the
//! Templates page (inside a `<details>`) and the create-event dialog (with the due
//! dates once the dates are chosen).
//!
//! Texts are user text and appear only as text nodes ([`TypedText`]).

use leptos::prelude::*;

use super::{date_picker::short_date, tag_chips::TypedText};
use crate::tasks::{phases::Phase, template_api::TemplateTask, validation::parse_date};

/// The due date of a template line in words, by its phase (EV001 phases): "N days
/// before the start", "On the start day", "N days after the start" (During),
/// "The day after the end" or "N days after the end" (After); `None` for a line
/// without days (no due date).
pub fn days_text(phase: Phase, days: Option<i32>) -> Option<String> {
    let n = days?;
    let unit = if n == 1 { "day" } else { "days" };
    Some(match phase {
        Phase::Before if n == 0 => "On the start day".to_owned(),
        Phase::Before => format!("{n} {unit} before the start"),
        Phase::StartDay => "On the start day".to_owned(),
        Phase::During => format!("{n} {unit} after the start"),
        Phase::After if n == 0 => "The day after the end".to_owned(),
        Phase::After => format!("{} days after the end", n + 1),
    })
}

/// Groups the lines by the phase of their task line, in phase order and keeping
/// the order of the lines; a subtask line goes with the task line before it (one
/// at the start, which the rules never allow, with Before). Phases without lines
/// are left out.
fn group(lines: Vec<TemplateTask>) -> Vec<(Phase, Vec<TemplateTask>)> {
    let mut groups: Vec<(Phase, Vec<TemplateTask>)> =
        Phase::ALL.into_iter().map(|p| (p, Vec::new())).collect();
    let mut current = Phase::Before;
    for line in lines {
        if !line.subtask {
            current = Phase::parse(&line.phase).unwrap_or_default();
        }
        if let Some((_, list)) = groups.iter_mut().find(|(p, _)| *p == current) {
            list.push(line);
        }
    }
    groups.retain(|(_, list)| !list.is_empty());
    groups
}

/// The lines of an event template grouped by phase: for each phase with lines its
/// name, then its task lines in order, each as its text with its tags, a muted
/// when (the days text of [`days_text`], nothing without days) and its subtask
/// lines indented under it (class `template-subline`, no when).
///
/// `dates` (start and end, `YYYY-MM-DD` or empty) is given by the create-event
/// dialog: once the start is a date, a line with days shows the due date the
/// create gives it ([`Phase::line_due_preview`], the server's own rule), as a
/// short date relative to `today`; a line whose date is not known yet (After
/// without an end) keeps its days text.
#[component]
pub fn TemplateLines(
    lines: Vec<TemplateTask>,
    #[prop(optional)] dates: Option<(String, String)>,
    #[prop(optional, into)] today: String,
) -> impl IntoView {
    let parse = |raw: &str| parse_date(raw).ok().flatten();
    let (start, end) = dates
        .as_ref()
        .map(|(start, end)| (parse(start), parse(end)))
        .unwrap_or_default();
    group(lines)
        .into_iter()
        .map(|(phase, lines)| {
            let today = today.clone();
            let rows = lines
                .into_iter()
                .map(|line| {
                    if line.subtask {
                        return view! {
                            <li class="template-subline"><TypedText text=line.text/></li>
                        }
                        .into_any();
                    }
                    let due = start
                        .and_then(|start| phase.line_due_preview(line.days_before, start, end))
                        .map(|due| short_date(&due.to_string(), &today));
                    let when = due.or_else(|| days_text(phase, line.days_before));
                    view! {
                        <li>
                            <TypedText text=line.text/>
                            {when.map(|when| view! { " "<span class="muted">{when}</span> })}
                        </li>
                    }
                    .into_any()
                })
                .collect_view();
            view! {
                <div class="template-phase">
                    <p class="template-phase-name">{phase.label()}</p>
                    <ul>{rows}</ul>
                </div>
            }
        })
        .collect_view()
}
