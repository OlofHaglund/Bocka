# Create Event

## User Story
As the owner I want to be able to create an event. The event is a view with some special featuers. I want to be able to specify start date and end date for event.

I want to be able to specify tags that should be part of the event. All tasks that are part of the event will have a due date before the start date of the event. 

I want to be able to specify what tasks should be done:
- Before the event
- Same day as the event starts
- During the event
- After the event

Tasks that are reoccuring can be selected to be paused for the duration of the event.

Example, the event is a vacation. Every thing I need to pack, throw out trash and water the flowers should be completed before the vacation starts. During the vacation the reoccuring tasks of throwign out the trash should be paused since I'm not home, no trash will pile up.

Puased tasks should be resumed when event ends.

### Decisions
Design in [events.md](../design/events.md). Owner decisions: a "Create new Event" button below "Create new View"; events are listed in the same Views list as custom views; tasks due on or after the start are marked, not moved; creating a task in the event view prefills the event's tags and the day before the start. Phase update: each task has an **explicit phase** (Before, On the start day, During, After) per event; design in events.md ("Phases"), team decisions in AS-68.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### EV001-A1 Naming records the server never issued
- **Actor:** Anyone with a session, or a script.
- **Target asset:** Tasks, tags and events.
- **Goal:** Pause arbitrary tasks, attach unknown tags, probe handles or trigger errors.
- **Abuse path:** 1) Call `create_event` with guessed, numeric, database-id, malformed or duplicated tag and task handles, or a task that is not recurring. 2) Open `/?view=event:<guess>`. 3) Compare responses for the cases.
- **Impact:** M. **Likelihood:** L.

### EV001-A2 Hostile names and dates
- **Actor:** Anyone with a session, or a CSRF attacker.
- **Target asset:** Page integrity, the list query.
- **Goal:** Stored XSS through the event name, or a date that breaks the view or the pause arithmetic.
- **Abuse path:** 1) Submit a name with markup, control or bidi characters, 10 000 characters, or the name of an existing view in another case. 2) Submit end before start, dates outside 2000–2100, malformed dates.
- **Impact:** M. **Likelihood:** L.

### EV001-A3 CSRF and missing session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** The owner's schedule.
- **Goal:** Create an event that pauses the owner's recurring tasks (so reminders silently stop).
- **Abuse path:** 1) A cross-site POST to `create_event` with a long period and the owner's recurring tasks. 2) Or a direct POST without a session.
- **Impact:** M. **Likelihood:** L.

### EV001-A4 Silent loss of recurring tasks through pausing
- **Actor:** The owner by mistake, or an attacker with a session.
- **Target asset:** Recurring tasks (they disappear from Today until after the event).
- **Goal:** Hide recurring tasks for years with an event from 2026 to 2100.
- **Abuse path:** 1) Create an event with a very long period that pauses many tasks. 2) The tasks move past the period and vanish from Today and Tomorrow.
- **Impact:** M. **Likelihood:** L.

### EV001-A5 Event flooding
- **Actor:** Script with a session.
- **Target asset:** Storage, the pane, the views limit.
- **Goal:** Fill the Views list or use up the limit (no delete yet).
- **Abuse path:** 1) Create events in a loop, each with 10 tags and every repeating task paused.
- **Impact:** L. **Likelihood:** L.

### EV001-A6 Expensive event view
- **Actor:** Script with a session.
- **Target asset:** Database CPU.
- **Goal:** Slow the server with the event view query.
- **Abuse path:** 1) Load `/?view=event:<uuid>` in parallel for an event with 10 tags over 2000 tasks.
- **Impact:** L. **Likelihood:** L.

### EV001-A7 Phase rows for records the server never issued
- **Actor:** Anyone with a session, a script, or a CSRF attacker.
- **Target asset:** Tasks, events, the phase table.
- **Goal:** Write phase rows for tasks that are not in the event, flood the table, or probe handles.
- **Abuse path:** 1) Call `set_task_event_phase` with guessed, malformed or mixed task and event handles, a task without the event's tags, a value such as `DURING`, `''`, `1` or 10 000 characters. 2) Call `create_task` with `event`/`phase` in a view of another event, or with no tag of that event. 3) Send a backup with phases for unknown tasks.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Handles parsed strictly as UUIDs; every handle is looked up and must exist (tags) or be an active recurring task (pauses), otherwise `tag_gone`/`task_gone` and nothing is written; duplicates count once; the event view treats unknown and malformed handles as Today, identical responses. | Tests for each case; `*_gone` logged without the handle. |
| A2 | View-name rules (trim, 1–50, no Cc/Cf), unique with custom views ignoring case; names only as text nodes; strict date parser, range and `start <= end` with DB `CHECK`s. | Tests with hostile names and dates. |
| A3 | Origin guard and `session::authenticate` first; nothing written without both. | Origin rejections and unauthenticated calls are logged. |
| A4 | The pause list is opt-in (nothing selected by default) and shown in the event view with the number of paused tasks; the period is bounded by the date range. Paused tasks are still in All. | The event view shows how many tasks it pauses. |
| A5 | At most 100 events, and 5 views and events together per minute, in the instance lock; at most 10 tags per event; only active repeating tasks can be paused, so at most 500. | `event_limit`/`view_rate` logged. |
| A7 | Handles parsed as UUIDs and looked up; membership checked in the same statement (the task has one of the event's tags, sub tags included) or `event_not_member`; the phase from a closed enum (`event_phase` otherwise); at most one row per task and event (primary key), cascades on delete; Origin guard and session first; `create_task` ignores `event`/`phase` unless the new task is part of that event; restore checks `backup_refs`. | Tests for each path; no 500; `*_gone` logged without the handle. |
| A6 | Fixed SQL with bound parameters, `LIMIT 500`, index on `task_tags(tag_id)` and `event_tags(event_id)`. | Slow-query log over 200 ms. |

### Validation checks (tests)
- A valid event is stored with its tags and pauses, listed in the pane's Views list after the custom views, and opens at `/?view=event:<uuid>`.
- The event view shows active tasks with any of its tags and no others; tasks with no due date or due on or after the start are marked; tasks due before the start are not.
- The create form in the event view prefills the event's tags and the day before the start.
- A paused weekly task due inside the period is moved to the first occurrence after the end at creation; checking a paused task before the event skips occurrences inside the period; an `after_done` task whose next date falls inside the period gets the day after the end; tasks not selected are unchanged.
- Name taken by a custom view (other case), empty or 51-character name, end before start, dates out of range, no tag, 11 tags, an unknown, malformed or non-recurring task handle, an unknown tag handle: an error and nothing written.
- Foreign, `null` or missing `Origin`, or no session: nothing written.
- An event can pause all 500 active tasks when they all repeat, and an event template can hold them.
- "Select all" ticks every repeating task and turns into "Select none"; what is ticked is what is paused, in the event dialog and in the event template dialog (browser test).
- The 101st event is `event_limit`, whatever the number of views, and the 21st view is `view_limit`, whatever the number of events; the 6th view or event within a minute is `view_rate`.
- `/?view=event:<unknown>` and `event:zzz` show Today, identical to each other.

Phase checks (A7):
- A new task in an event has phase Before (no row) and is in the Before section; `set_task_event_phase` to During moves it to During and back to Before deletes the row.
- The create form in an event view with phase After prefills the day after the end; the created task has the After row; the same call in another event's view or for a task without the event's tags writes no row.
- Markers: Before with due = start, On the start day with due ≠ start, During outside the period, After with due ≤ end show "Due date outside this phase"; no due date shows "No due date"; fitting dates show none.
- A task in two events has an independent phase in each; the detail dialog shows one select per event.
- `set_task_event_phase` with an unknown or malformed task (`task_gone`), event (`event_gone`), a task not in the event (`event_not_member`), `DURING`, empty or long value (`event_phase`), foreign Origin or no session: nothing written.
- Deleting the event or the task removes the rows; undoing a task deletion restores them.
- An event template line with phase During 2 used with start 2027-01-10 gives due 2027-01-12 and the During row; Save as template keeps phases and offsets; During N beyond the length is `template_offset`.
- Backup round trip keeps phases; a phase for a task not in the file is `backup_refs`; a file without `phases` restores all tasks as Before.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
