# Delay Task

## User Story

As a user I would like to be able to delay a task by right clicking on it. I should be presented with the option to either postpone it to tomorrow or to another day.

### Decisions
Design in [task-model.md](../design/task-model.md) "Delaying".

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK011-A1 A delay breaks the task's schedule
- **Actor:** The app (design bug).
- **Target asset:** Repeating tasks, start dates, reminders.
- **Goal:** (Accidental) delaying one occurrence shifts the whole series, hides the task behind its start date, or loses the reminder.
- **Abuse path:** 1) Delay a task that repeats every two weeks by one day. 2) Check it. 3) Every later date is now one day off.
- **Impact:** M. **Likelihood:** M.

### TK011-A2 CSRF and missing session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** Due dates.
- **Goal:** Push the owner's tasks out of Today so they are missed.
- **Abuse path:** 1) A cross-site POST to `delay_task`. 2) Or without a session.
- **Impact:** M. **Likelihood:** L.

### TK011-A3 Hostile or impossible dates and handles
- **Actor:** Anyone with a session.
- **Target asset:** Task integrity.
- **Goal:** Store an invalid date, move a task back in time, change a checked task, or probe for handles.
- **Abuse path:** 1) Send `2026-02-30`, `9999-01-01`, an earlier day, other words, or an unknown handle.
- **Impact:** L. **Likelihood:** L.

### TK011-A4 Wrong "tomorrow"
- **Actor:** The app (design bug).
- **Target asset:** Due dates.
- **Goal:** (Accidental) a page left open past midnight, or a server in another time zone, delays to the wrong day.
- **Abuse path:** 1) Open the list at 23:50. 2) Choose "Delay to tomorrow" at 00:10.
- **Impact:** L. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Only the dates are written; the rule and its anchor are not touched; the start date moves with the due date; the reminder is due again on the new day. | Tests: the dates after a delay and a check, per kind of rule. |
| A2 | `guard()` and session before anything is read or written. | Tests: cross-origin and no-session calls write nothing. |
| A3 | The date rules of the task model, "later than today and the due date", and the handle parser; one transaction under the instance lock; database `CHECK`s. | Tests for each value; nothing written on an error. |
| A4 | The browser sends the word `tomorrow`; the server counts it in the owner's zone. | Tests around midnight in two zones. |

### Validation checks (tests)
- `tomorrow` sets the due date to the day after today in the owner's zone, for a task that is overdue, due today, or without a due date; a chosen date sets that date.
- A day that is today or earlier, or not after the current due date, is `delay_date` (also `tomorrow` for a task due tomorrow); bad text is `date_invalid`, out of range `date_range`; a checked task is `delay_done`; a malformed or unknown handle is `task_gone`. Nothing is written.
- The start date moves by the same number of days; without a due date it stays, and is `date_order` when after the new day.
- A repeating task keeps its rule and anchor: after a delay and a check, the next date is the one the rule gives without the delay (or the first after the delayed day).
- The reminder is due again; title, description, tags, parent, subtasks, event phase and completion do not change.
- CSRF and session for `delay_task`.
- The home page has the delay dialog.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
