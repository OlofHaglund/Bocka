# Task Timer

## User Story
As a user I want to start a timer on a task that runs actions when the time is up.

- I can set how long the timer runs, start it, stop it and see the time left.
- I can choose which actions run when the time is up.

### Decisions
Design in [timer.md](../design/timer.md) and [actions.md](../design/actions.md). The server runs the timer, so it also works when no device is open. This version has the action "Create a new task"; TK014 adds more.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK013-A1 The actions run twice, half or not at all
- **Actor:** Server restart or crash, two devices, a limit that is reached.
- **Target asset:** Correct tasks.
- **Goal:** (Accidental) the same task twice, or none although the time was up.
- **Abuse path:** 1) The server stops while the timer ends. 2) Or the owner stops, restarts or checks the task at the same moment. 3) Or there is no room for the new task.
- **Impact:** M. **Likelihood:** M.

### TK013-A2 Starting or stopping timers cross-site or without a session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** The owner's timers and titles.
- **Goal:** Trigger actions, stop a timer the owner relies on, or read titles.
- **Abuse path:** 1) A cross-site POST to `start_timer` or `stop_timer`. 2) Or a call to any of the three functions without a cookie.
- **Impact:** M. **Likelihood:** M.

### TK013-A3 Hostile length or settings
- **Actor:** Script with a session; a changed backup file.
- **Target asset:** The server's loop and the stored data.
- **Goal:** A timer that ends at once again and again, or one the server can't handle.
- **Abuse path:** 1) Send or restore 0, −1, 1441, a huge number or text as the length. 2) Or 11 actions for the trigger.
- **Impact:** M. **Likelihood:** L.

### TK013-A4 Flooding with timers
- **Actor:** Script with a session.
- **Target asset:** Server load and the task list.
- **Goal:** Hundreds of timers that end at once, each with 10 actions.
- **Abuse path:** 1) Start a one-minute timer on 500 tasks. 2) Repeat.
- **Impact:** L. **Likelihood:** L.

### TK013-A5 A title that runs as code in the popup
- **Actor:** Someone who gets the owner to add or restore a prepared task.
- **Target asset:** The page.
- **Goal:** Run script when the timer ends.
- **Abuse path:** 1) A title with HTML. 2) The time is up.
- **Impact:** H. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | One transaction per timer under the instance lock marks it as ended and runs all its actions or none; it is checked again that the timer is still due. The end time is stored, so a restart loses nothing. | Ended timers and refused actions are logged; the popup says when actions were not run. |
| A2 | Origin guard and session on both functions, session on `list_timers`. | Origin rejections and requests without a session are logged. |
| A3 | One strict parser for the length at start and restore, a database `CHECK`, and the action rules of TK012. | Refusals are logged with their code. |
| A4 | One timer per task, so at most 500; at most 50 end per pass; the task limits apply. A timer runs once per start. | The number of actions run is logged. |
| A5 | Titles are text nodes only. | A test with HTML in the title. |

### Validation checks (tests)
- Start, stop and start over; the length is kept; the end time is the server's clock plus the length; 0, 1441, −1, text and empty are refused and change nothing; a checked task is refused.
- When the time is up, the actions run once and in order, with today in the owner's zone; not before; also after the server was off for days; a second pass does nothing.
- Stopping, starting over or checking before the pass means no actions run; the actions for checking and for the timer don't mix.
- Two passes at once, or a pass together with stop or check, run the actions at most once.
- With no room for the new tasks nothing is created, the timer ends and the popup has the reason; the other timers go on.
- Checking a task (also a repeating one, and subtasks with their parent) stops its timer and clears the popup; unchecking doesn't start it again or undo what the timer created.
- Deleting a task with a running timer and Undo: the length and actions are back, stopped. The same for backup and restore; hostile values in a file are refused.
- `list_timers` shows running timers, and ended ones for 12 hours, without checked tasks.
- Other sites' `Origin` is refused; without a session it is 401.
- In the browser: the time counts down in the row and the dialog, the popup appears by itself with Open and ×, and a hostile title is shown as text.
