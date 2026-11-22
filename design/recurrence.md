# Recurrence

How a task repeats (TK001). Applies to creating (TK001), editing (TK004),
checking (TK003), listing (TK002, VL001) and pausing by events (EV001).
Assumptions and gaps: AS-48, AS-50, GAP-69, GAP-70 in [known-gaps.md](../known-gaps.md).

## Rules

A task has at most one recurrence rule. A rule needs a **due date** (the first
occurrence); without one it is `recur_needs_due`.

| Kind | Parameters | Occurrences |
|---|---|---|
| `weekly` | weekday (Monday to Sunday) | every week on that weekday |
| `monthly_day` | day 1–31 | that day every month; a day past the month's end means its last day (31 → 30 April, 28/29 February) |
| `monthly_first` | — | the 1st of every month |
| `monthly_last` | — | the last day of every month |
| `yearly` | month 1–12, day 1–31 (must exist in a leap year) | that date every year; 29 February means 28 February in other years |
| `interval` | N 1–365, unit day/week/month | the anchor date plus k × N units (k = 1, 2, …); months are counted from the anchor and clamped to the month's end, so 31 January, monthly, gives 28 February, then 31 March |
| `after_done` | N 1–365, unit day/week/month | N units after the day the task was last completed (in the owner's zone) |

The **anchor** is the due date when the rule was set (stored with the rule, so
`interval` months don't drift). For `weekly`, `monthly_*` and `yearly`, the due
date the owner enters does not have to be an occurrence; the next due date
after a check is always an occurrence.

## Checking a recurring task

The same task moves on (owner decision); no row is added.

1. `next = ` the first occurrence strictly after **both** the current due date
   and today (owner decision: missed occurrences are skipped). For
   `after_done`: today + N units.
2. Pauses ([events.md](events.md)): while `next` falls inside the period of an
   event that pauses this task, take the next occurrence after the event's end
   (for `after_done`: the day after the end).
3. If the task has a start date, the new start date keeps the same number of
   days before the new due date.
4. Store the previous due and start dates and the completion time
   (`last_completed_at`), and set the new dates, in one statement inside the
   instance lock. `completed_at` stays null: the task stays active.
5. If `next` is after 2100-12-31, the rule ends: the task is completed like a
   normal task (`completed_at` set) and the rule is kept but inactive.

**Replays and double clicks:** the check request carries the due date that the
row showed (`due_date`). A recurring task only moves on if the stored due date
equals it (compare-and-set); otherwise nothing changes and the result is
success (the page reloads with the current state). So replaying or
double-submitting a check moves the task at most once.

**Completed today:** a recurring task with `last_completed_at` today is also
shown in the completed-today area (with the due date it had), while its row
in the active list shows the new due date if the view includes it. Unchecking
that completed row restores the previous due and start dates and clears
`last_completed_at` (only the latest completion can be undone; one level).

## Setting and editing

- Create form (TK001) and detail view (TK004): directly under the due date
  field (always visible, not inside the calendar, which closes when a day is
  picked) is a **Repeat** section: "Does not repeat" (default), "Weekly on
  <weekday>", "Monthly on day <n>", "Monthly on the first day", "Monthly on
  the last day", "Yearly on <date>", "Every <N> <days/weeks/months>", "<N>
  <days/weeks/months> after completion". The parameters default from the
  chosen due date.
- The rule is sent with the dates: `create_task` and `update_task_dates` take
  the fields `recur` (kind or empty), `recur_n`, `recur_unit`, `recur_weekday`,
  `recur_month`, `recur_day`. Empty `recur` removes the rule. Changing the
  rule or the due date resets the anchor to the due date.
- Clearing the due date of a task with a rule is `recur_needs_due` (the owner
  removes the rule first).

## Validation

Strict, like dates (task-model.md): `recur` is one of the kind names or empty;
numbers are ASCII digits only, in their ranges; `recur_unit` is `day`, `week`
or `month`; parameters that the kind doesn't use must be empty; anything else
is `recur_invalid`. Nothing is written on an error. Database `CHECK`s repeat
the ranges and the per-kind parameter rules.

## Storage

`task_recurrence(task_id bigint primary key references tasks(id) on delete
cascade, kind text not null, n int, unit text, weekday int, month int, day
int, anchor date not null, prev_due_date date, prev_start_date date)` with
`CHECK`s per kind, and `tasks.last_completed_at timestamptz` (null for
non-recurring tasks). Occurrence arithmetic is pure Rust (`chrono`) in a
module shared with the browser (`tasks/recurrence.rs`), so the dialog can
show the next date; the server never trusts a date computed by the browser.

## Display

A row of a recurring task shows a repeat icon next to its due date, inside an
element whose text is a short description ("Every Monday", "Monthly, last
day", "3 days after completion"); the description is built from the stored
rule (no user text).
