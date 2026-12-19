# Edit Event

## User Story

As the owner I would like to be able to edit an event, so that I don't have to delete it and make it again. Repeating tasks that the event moved should move back when the event no longer pauses them.

### Decisions
Design in [events.md](../design/events.md) "Editing an event" and "Pausing". Right-click an event and choose "Edit". Owner decision: moved tasks move back. The same happens when the event is deleted (VL003).

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### EV003-A1 Changing or reading an event cross-site or without a session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** The owner's events and the dates of their repeating tasks.
- **Goal:** Change an event through the owner's browser, or read it.
- **Abuse path:** 1) A cross-site POST to `update_event` with a handle from a link. 2) Or `get_event`/`update_event` without a cookie.
- **Impact:** M. **Likelihood:** M.

### EV003-A2 Lost or wrong task dates
- **Actor:** The owner by mistake; two devices at once.
- **Target asset:** Due dates of repeating tasks.
- **Goal:** (Accidental) an edit overwrites a date the owner chose, or makes tasks overdue.
- **Abuse path:** 1) An event moves a task; the owner changes its date. 2) The event is shortened or deleted. 3) Or two devices save the event, or check the task, at the same time.
- **Impact:** M. **Likelihood:** M.

### EV003-A3 Script through an event name
- **Actor:** Anyone who can name an event (the owner, a restored file).
- **Target asset:** The page.
- **Goal:** Run script when the event is opened for editing.
- **Abuse path:** 1) Name an event `"><img src=x onerror=…>`. 2) Choose "Edit".
- **Impact:** H. **Likelihood:** L.

### EV003-A4 Getting around the rules of creating
- **Actor:** Script with a session; a changed backup file.
- **Target asset:** The rules for events and stored dates.
- **Goal:** Store through an edit or a restore what a create refuses.
- **Abuse path:** 1) Save no tags, 51 pauses, a taken name, reversed dates, unknown handles, or the handle of a view, tag or task. 2) Restore a file with only one of the two moved dates, or with impossible dates.
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Origin guard and session for `update_event`, session for `get_event`; `private, no-store`. | Origin rejections and requests without a session are logged. |
| A2 | A task goes back only while it is due on the date it was moved to, and never to a day that has passed; one transaction under the instance lock, like a check. | The number of moved tasks is logged; tests with changed, delayed and checked tasks and with simultaneous saves. |
| A3 | The name is an input property and a text node, never markup. | Test that a hostile name is returned as data and escaped in the pane. |
| A4 | The same validation function as a create; only rows of `events` are found by handle; the restore requires both moved dates or none, and the database checks it too. | Refusals logged by code, without the text; tests with every rule and every wrong kind of handle. |

### Validation checks (tests)
- `get_event` returns exactly what was stored; `update_event` with those values changes nothing, no task date either.
- Name, dates, tags and pauses can each be changed; the handle, pin, creation time, phases and place in the pane stay.
- A task moved by the event goes back when the event is shortened, moved, no longer pauses it or is deleted, also through deleting its only tag (TA004); its start date keeps its distance.
- If the old date has passed, the task gets its first date from today on, for every kind of rule; it never moves to a later date unless its date is paused.
- A task moved by a check that skipped the event goes back too, to the date it would have had.
- With two events pausing the task, removing one only moves it as far back as the other allows; removing both brings the first date back.
- A longer event, or a newly paused task due inside it, moves the task out; moving it twice still remembers the first date.
- A task whose date or rule the owner changed, a delayed task, a checked, completed or unpaused task stays.
- Every rule of `create_event` gives the same code and changes nothing; editing works with 20 views and is not limited by the creation rate; the event may keep its name, also in another case.
- A task the owner put inside one event stays there when another event that pauses it changes or is deleted.
- A pause of a task that is completed or no longer repeats survives an edit, unless the event would get more than 50 pauses.
- A tag that only this event used is deleted when removed; one still used stays.
- The handle of a view, tag or task, an unknown or malformed handle is `view_gone` for both functions.
- Foreign, `null` or missing `Origin` (`update_event`), or no session (both): nothing is changed or returned.
- Simultaneous saves leave one of the two versions, complete, and the task dates fit it.
- Backup and restore keep the remembered dates; one without the other is refused; a file without them restores.
- "Edit" is in the menu of custom views and events only.
