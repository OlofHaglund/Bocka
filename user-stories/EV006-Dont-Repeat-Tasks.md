# Don't Repeat Tasks

## User Story

When I'm in an event marks a repeating task as done I don't want it to show again with the warning "Due date outside this phase."

### Decisions
Owner (2026-12-22): a repeating task that was checked and has moved on to a date after its phase is not shown among the active tasks of the event view; it is listed under the tasks completed today as before. If its next date still fits the phase (a daily task during the event), it stays. Design in [events.md](../design/events.md) "Repeating tasks in an event view (EV006)"; the details there were chosen by the team.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### EV006-A1 A task that still needs doing is hidden
- **Actor:** The owner (mistake); a bug in the rule.
- **Target asset:** The owner's tasks.
- **Goal:** (Accidental) a task disappears from the event that should still be done there: one that was never checked, one checked before the event existed, one whose due date was moved by hand or by a delay, or a task without a repeat.
- **Abuse path:** 1) Have such tasks in an event with due dates outside their phase. 2) Open the event view.
- **Impact:** M. **Likelihood:** M.

### EV006-A2 The task is hidden everywhere
- **Actor:** The owner; a bug.
- **Target asset:** The owner's tasks.
- **Goal:** (Accidental) the hidden task no longer appears in Today, All, its tags' views or other events, so its next date is missed.
- **Abuse path:** 1) Check a repeating task in an event. 2) Look for it elsewhere.
- **Impact:** M. **Likelihood:** L.

### EV006-A3 Undo leaves it hidden
- **Actor:** The owner.
- **Target asset:** The owner's tasks.
- **Goal:** (Accidental) after unchecking or Undo, the task stays hidden although its due date is back in the phase.
- **Abuse path:** 1) Check a repeating task in an event view. 2) Uncheck it.
- **Impact:** L. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | One narrow rule, only in the event view's active list: the task has an active repeat rule, was checked after the event was created, and its due date is after the end of its phase. Everything else shows as before, with its marker. | Tests of every near miss listed in A1. |
| A2 | The rule is part of the event view's query only; no column is written. | Tests that the task is in Today/All/tag views and other events. |
| A3 | The rule is computed from the current due date at every read, so unchecking (which restores the date) shows it again. | Test of check, uncheck and Undo in the event view. |

### Validation checks (tests)
- A weekly task in Before, due the day before the start, checked in the event view: it is no longer among the active tasks, and it is listed under the tasks completed today.
- A daily task in During, checked on the first day: its next date is still in the event, so it stays, without the marker.
- Not hidden: a repeating task never checked whose due date is after its phase; one last checked before the event was created; a task without a repeat (or with an ended rule) whose due date is after its phase; a task whose due date is before its phase; any task in After.
- A task whose due date is after its phase because the owner moved or delayed it, and that was not checked since the event was created, is shown with the marker.
- Unchecking (or Undo) brings the task back in its phase.
- The hidden task is still in All, Today when due, its tags' views and other events (as their own phase rules say).
- The rule holds for each event separately: a task in two events is hidden only in the one where its date has left the phase.
