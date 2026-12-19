# Delete View

## User Story

As the owner I would like to be able to right click on view to get a menu with an option to delete a view.

### Decisions
Design in [deleting.md](../design/deleting.md). Owner decisions: a right-click menu with "Delete"; custom views and events can be deleted; the default views cannot. A confirmation dialog is shown first.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### VL003-A1 Deleting views cross-site or without a session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** Custom views and events (and the pauses an event holds).
- **Goal:** Delete them through the owner's browser or directly.
- **Abuse path:** 1) A cross-site POST to `delete_view`/`delete_event` with a handle from a link (view handles are in URLs, GAP-58). 2) Or without a cookie.
- **Impact:** M. **Likelihood:** M.

### VL003-A2 Deleting what must not be deleted
- **Actor:** Script with a session.
- **Target asset:** Default views, tags, tasks.
- **Goal:** Delete Today/All, a tag, or tasks through the view functions.
- **Abuse path:** 1) Call `delete_view` with `today`, a tag handle, a task handle or an event handle; `delete_event` with a view handle.
- **Impact:** M. **Likelihood:** L.

### VL003-A3 Context menu as an injection point
- **Actor:** Anyone who can name a view (owner, CSRF attacker).
- **Target asset:** The page.
- **Goal:** Run script through the view name in the confirmation dialog or menu.
- **Abuse path:** 1) Create a view named `<img src=x onerror=…>`. 2) Right-click it.
- **Impact:** H. **Likelihood:** L.

### VL003-A4 Silent change of task schedules
- **Actor:** The owner by mistake.
- **Target asset:** Recurring tasks paused by an event.
- **Goal:** (Accidental) deleting an event changes task dates unexpectedly.
- **Abuse path:** 1) Delete an event. 2) Task dates jump.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Origin guard and session; POST only. | Origin rejections logged. |
| A2 | `delete_view` deletes only from `views` by handle, `delete_event` only from `events`; default views are not stored and have no handle; anything else is `view_gone`. | Tests with every wrong kind of handle. |
| A3 | Names only as text nodes in the menu and the dialog (conventions). | Test with a hostile name. |
| A4 | Only tasks that the event itself moved go back, to the date they would have had; a date the owner changed stays ([events.md](../design/events.md) "Pausing"). | The number of moved tasks is logged; tests for moved, changed and other tasks. |

### Validation checks (tests)
- Deleting a custom view or an event removes it and its tag links (and pauses); its URL then shows Today; it is gone from the pane; the views limit has room again.
- Tasks keep their dates, except those the deleted event had moved, which go back (EV003); a later check no longer skips the event's period.
- `today`, `tomorrow`, `all`, tag, task and unknown handles give `view_gone` and delete nothing; a view handle given to `delete_event` and an event handle to `delete_view` too.
- Foreign, `null` or missing `Origin`, or no session: nothing deleted.
- The pane has the context-menu hooks only on custom views and events; a hostile view name is escaped in the markup.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
