# Recurrence

How a task repeats (TK001). Applies to creating (TK001), editing (TK004),
checking (TK003), listing (TK002, VL001) and pausing by events (EV001).

## Rules

A task has at most one recurrence rule. A rule needs a **due date** (the first
occurrence); without one it is `recur_needs_due`.

| Kind | Parameters | Occurrences |
|---|---|---|
| `weekly` | one or more weekdays (Monday to Sunday) | every week on each of those weekdays; all seven is a daily rule, Monday to Friday a workday rule |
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

## Forever or until

Owner decision: a rule repeats **forever** (default) or **until** a date. The date (`until`) is the last day the task may be due, included. When the next date of a check is later than `until`, the task is completed for good, like at the end of the calendar (step 5 below).

- Only a check ends the rule; a date that passes does nothing by itself. Delaying the task (TK011) or an event that moves it can put the current occurrence after `until`: it stays, and the next check completes it.
- `until` may be before the due date; the section then says "Checking it will complete the task."
- Changing only `until` keeps the anchor and the undo dates.
- Templates have no `until`: their dates are relative. "Save as template" leaves it out.
- There is no "N times" and no list of earlier completions (owner decision: the choice is Forever or Until): only the latest completion is stored and can be undone.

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
   It is never before 2000-01-01, the first accepted date: a rule that counts from the
   day of the check can move a task to an earlier due date.
4. Store the previous due and start dates and the completion time
   (`last_completed_at`), and set the new dates, in one statement inside the
   instance lock. `completed_at` stays null: the task stays active.
5. If `next` is after `until` or after 2100-12-31, the rule ends: the task is completed like a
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
  picked) is a **Repeat** section: "Does not repeat" (default), "Weekly",
  "Monthly", "Yearly on <date>", "Every <N> <days/weeks/months>", "<N>
  <days/weeks/months> after completion". The parameters default from the
  chosen due date.
- "Weekly" shows a row of toggle buttons, M T W T F S S; at least one day stays
  on. Under it the buttons "Daily" and "Workdays" fill the row with all seven
  days or with Monday to Friday.
- "Monthly" shows the day of the month and the buttons "First day" and "Last day",
  which set it to 1 or 31 (31 means the last day of every month). The kinds
  `monthly_first` and `monthly_last` stay valid (existing tasks, backups) and are
  shown as "Monthly" on day 1 or 31.
- After a task is created the Repeat and Remind me lists go back to "Does not
  repeat" and "No reminder", also after a reload: what they show is always what
  is sent.
- With a kind chosen, a second list has "Forever" (default) and "Until". "Until"
  starts with the due date and opens a calendar for the last day.
- The rule is sent with the dates: `create_task` and `update_task_dates` take
  the fields `recur` (kind or empty), `recur_n`, `recur_unit`, `recur_weekday`,
  `recur_month`, `recur_day`, `recur_until` (empty: forever). Empty `recur` removes the rule. Changing the
  rule (other than its last day) or the due date resets the anchor to the due date.
- Clearing the due date of a task with a rule is `recur_needs_due` (the owner
  removes the rule first).

## Validation

Strict, like dates (task-model.md): `recur` is one of the kind names or empty;
numbers are ASCII digits only, in their ranges; `recur_unit` is `day`, `week`
or `month`; `recur_weekday` is the digits of the weekdays in ascending order
without separators (1 Monday to 7 Sunday: `135` is Monday, Wednesday and Friday),
at least one and none twice; parameters that the kind doesn't use must be empty; anything else
is `recur_invalid`, and so is a `recur_until` that is not a date of the date rules or comes without a kind. Nothing is written on an error. Database `CHECK`s repeat
the ranges and the per-kind parameter rules.

## Storage

`task_recurrence(task_id bigint primary key references tasks(id) on delete
cascade, kind text not null, n int, unit text, weekday text, month int, day
int, anchor date not null, prev_due_date date, prev_start_date date, until date, unpaused_due_date date, moved_due_date date)` with
`CHECK`s per kind, and `tasks.last_completed_at timestamptz` (null for
non-recurring tasks). Occurrence arithmetic is pure Rust (`chrono`) in a
module shared with the browser (`tasks/recurrence.rs`), so the dialog can
show the next date; the server never trusts a date computed by the browser.

## Display

A row of a recurring task shows a repeat icon next to its due date, inside an
element whose text is a short description ("Every Monday and Friday", "Every
workday", "Every day", "Monthly, last day", "3 days after completion"), with "until 2027-06-30" after it when the rule has a
last day; the description is built from the stored
rule (no user text).

## Details

- A rule whose next date is after 2100-12-31 has ended: it is kept with `active = false` and becomes active again when the task is unchecked.
- Changing the rule or a date starts the rule afresh from the new due date (the anchor) and forgets the undo of the last check. Undo works only on the day of the check.
- A check with a missing or different shown due date changes nothing and reports success, so a replay moves a task once.
- Delaying a task after a check and then undoing that check gives back the dates from before the check, so the delay is lost.
- The last chosen weekday can't be turned off. Every weekday is described as "Every day", Monday to Friday as "Every workday". "Next after checking: …" is computed in the browser, for display only.
