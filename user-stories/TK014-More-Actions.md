# Change Title and Notify

## User Story
As a user I want to choose "Change the title" and "Notify my devices" as actions.

Example: when the washing machine timer ends, the title becomes "Hang up the
clothes" and all my devices are notified.

### Decisions
Design in [timer.md](../design/timer.md). Owner decision: on a repeating task the title goes back for the next occurrence.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK014-A1 The owner's title is lost
- **Actor:** The app (bug); the owner changing the title at the same time.
- **Target asset:** The title of a task.
- **Goal:** (Accidental) an old title comes back over one the owner typed, or the first title never comes back.
- **Abuse path:** 1) A timer changes the title. 2) The owner types another one. 3) The task is checked or unchecked.
- **Impact:** M. **Likelihood:** M.

### TK014-A2 A flood of notifications
- **Actor:** Script with a session; a loop the owner builds by mistake.
- **Target asset:** The owner's attention; the push services.
- **Goal:** Hundreds of notifications.
- **Abuse path:** 1) Check and uncheck a task with "Notify my devices" in a loop. 2) Or 10 of them on one task.
- **Impact:** M. **Likelihood:** L.

### TK014-A3 Text in a notification
- **Actor:** A changed backup file; someone with a look at the locked phone.
- **Target asset:** The devices; the titles.
- **Goal:** Run script or open a foreign page from a notification, or read more than the title.
- **Abuse path:** 1) A title with HTML or a link. 2) The action sends it.
- **Impact:** M. **Likelihood:** L.

### TK014-A4 A notification twice, or for something that didn't happen
- **Actor:** Server restart, a refused check.
- **Target asset:** Trust in notifications.
- **Goal:** (Accidental) the same one twice, or one for a check that was refused.
- **Abuse path:** 1) The server stops while sending. 2) Or a limit refuses the check after `notify` ran.
- **Impact:** L. **Likelihood:** M.

### TK014-A5 Hostile settings
- **Actor:** Script with a session; a changed backup file.
- **Target asset:** Stored data.
- **Goal:** A title that breaks the rules, or fields a type doesn't have.
- **Abuse path:** 1) Save or restore a `change_title` with 201 characters, control characters or a tag, or a `notify` with text or days. 2) Or a `title_before` that breaks the rules.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | A title typed by the owner clears the one that would come back; unchecking compares the title first; all in one transaction under the instance lock. | A test per order of events. |
| A2 | At most one waiting notification per task, sent every 5 seconds; at most 50 per pass. | The number sent is logged. |
| A3 | Title and a fixed text only, as JSON strings; the service worker shows text and opens only Bocka. Endpoints are checked as for reminders. | The payload tests of the reminders, also for this one. |
| A4 | Queued in the transaction of the check or timer, and taken out of the queue before it is sent. | Failed sends are logged; tests for both orders. |
| A5 | The same rule functions at save and restore, and database `CHECK`s. | Refusals are logged with their code. |

### Validation checks (tests)
- Both types are saved, shown and restored; each wrong value has its code and changes nothing.
- The owner's example: the timer ends, the title is new, and one notification with the new title goes to every device.
- Repeating task: the title comes back at the next occurrence, also after two changes, for subtasks, and when the check itself changes the title; not at the last occurrence.
- A title typed by the owner stays, and so does the title when the repeat rule is removed.
- Unchecking puts the titles back (plain, repeating, with subtasks), but not one that was changed since.
- Several `notify`, or checking again before it was sent: one notification. Older than 24 hours: none. Two passes at once: one. A deleted task: none.
- A refused check sends nothing; a timer whose actions were refused sends one with the fixed text.
- Payload: title and fixed text only, also with a hostile title.
- A backup keeps `title_before`; hostile values are refused; old files restore.
- In the browser: choosing the types shows the right fields, and the open dialog shows the new title without losing one that is being typed.
