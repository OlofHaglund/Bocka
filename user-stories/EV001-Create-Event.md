# Create Event

## User Story
As the owner I want to be able to create an event. The event is a view with some special featuers. I want to be able to specify start date and end date for event.

I want to be able to specify tags that should be part of the event. All tasks that are part of the event will have a due date before the start date of the event. And tasks that are reoccuring can be selected to be paused for the duration of the event.

Example, the event is a vacation. Every thing I need to pack, throw out trash and water the flowers should be completed before the vacation starts. During the vacation the reoccuring tasks of throwign out the trash should be paused since I'm not home, no trash will pile up.

Puased tasks should be resumed when event ends.

### Decisions
Design in [events.md](../design/events.md). Owner decisions: a "Create new Event" button below "Create new View"; events are listed in the same Views list as custom views; tasks due on or after the start are marked, not moved; creating a task in the event view prefills the event's tags and the day before the start.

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
- **Abuse path:** 1) Create events in a loop, each with 10 tags and 50 pauses.
- **Impact:** L. **Likelihood:** L.

### EV001-A6 Expensive event view
- **Actor:** Script with a session.
- **Target asset:** Database CPU.
- **Goal:** Slow the server with the event view query.
- **Abuse path:** 1) Load `/?view=event:<uuid>` in parallel for an event with 10 tags over 2000 tasks.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Handles parsed strictly as UUIDs; every handle is looked up and must exist (tags) or be an active recurring task (pauses), otherwise `tag_gone`/`task_gone` and nothing is written; duplicates count once; the event view treats unknown and malformed handles as Today, identical responses. | Tests for each case; `*_gone` logged without the handle. |
| A2 | View-name rules (trim, 1–50, no Cc/Cf), unique with custom views ignoring case; names only as text nodes; strict date parser, range and `start <= end` with DB `CHECK`s. | Tests with hostile names and dates. |
| A3 | Origin guard and `session::authenticate` first; nothing written without both. | Origin rejections and unauthenticated calls are logged. |
| A4 | The pause list is opt-in (nothing selected by default) and shown in the event view with the number of paused tasks; the period is bounded by the date range. Paused tasks are still in All. | The event view shows how many tasks it pauses. |
| A5 | Events count against the 20 views and 5 per minute limits in the instance lock; at most 10 tags and 50 pauses per event. | `view_limit`/`view_rate` logged. |
| A6 | Fixed SQL with bound parameters, `LIMIT 500`, index on `task_tags(tag_id)` and `event_tags(event_id)`. | Slow-query log over 200 ms. |

### Validation checks (tests)
- A valid event is stored with its tags and pauses, listed in the pane's Views list after the custom views, and opens at `/?view=event:<uuid>`.
- The event view shows active tasks with any of its tags and no others; tasks with no due date or due on or after the start are marked; tasks due before the start are not.
- The create form in the event view prefills the event's tags and the day before the start.
- A paused weekly task due inside the period is moved to the first occurrence after the end at creation; checking a paused task before the event skips occurrences inside the period; an `after_done` task whose next date falls inside the period gets the day after the end; tasks not selected are unchanged.
- Name taken by a custom view (other case), empty or 51-character name, end before start, dates out of range, no tag, 11 tags, 51 pauses, an unknown, malformed or non-recurring task handle, an unknown tag handle: an error and nothing written.
- Foreign, `null` or missing `Origin`, or no session: nothing written.
- The 21st view-or-event is `view_limit`; the 6th within a minute is `view_rate`.
- `/?view=event:<unknown>` and `event:zzz` show Today, identical to each other.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
