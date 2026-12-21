# Remove Hidden Events

## User Story

As a user I want from the settings be able to click a button to remove all old events that are hidden. This to free up space.

### Decisions
Design in [settings.md](../design/settings.md) "Old events". Which events are hidden is EV004. Chosen by the team: the hidden events are listed with links, removing asks for confirmation, and the tasks are kept.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### EV005-A1 An event that is still in use is removed
- **Actor:** The owner with an old page open; two devices at once; a bug.
- **Target asset:** The owner's events.
- **Goal:** (Accidental) lose an event that has open tasks again, or one that was never shown in the confirmation.
- **Abuse path:** 1) Open the settings. 2) On another device, open a task of an old event again, or let another event become old. 3) Confirm on the first device.
- **Impact:** M. **Likelihood:** M.

### EV005-A2 Removing cross-site or without a session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** The owner's events.
- **Goal:** Remove events through the owner's browser, or read their names.
- **Abuse path:** 1) A cross-site POST to `delete_old_events`. 2) Or a call to it or `list_old_events` without a cookie.
- **Impact:** M. **Likelihood:** L.

### EV005-A3 Using it to delete something else
- **Actor:** Script with a session.
- **Target asset:** Events that aren't old, views, tags and tasks.
- **Goal:** Delete without the checks of the other functions.
- **Abuse path:** 1) Send the handles of a current or pinned event, a view, a tag or a task, or a very long list.
- **Impact:** M. **Likelihood:** L.

### EV005-A4 Script through an event name
- **Actor:** Anyone who can name an event (the owner, a restored file).
- **Target asset:** The settings page.
- **Goal:** Run script when the settings are opened.
- **Abuse path:** 1) Name an event `<img src=x onerror=…>` and let it become old. 2) Open the settings.
- **Impact:** H. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | The page sends the handles it showed; the server deletes only those that are still hidden, checked in the same transaction under the instance lock. | The number of removed and skipped events is logged; tests with changes in between. |
| A2 | Origin guard and session for deleting, session for reading; `private, no-store`. | Origin rejections and requests without a session are logged. |
| A3 | Only events that are hidden by the rule of EV004 can be deleted; malformed handles and more than 100 are refused. | The number of skipped handles is logged; tests with every other kind of handle. |
| A4 | Names are text nodes; links are built from handles. | Test that a hostile name is escaped. |

### Validation checks (tests)
- The section lists exactly the events that are hidden from the pane, oldest first, with their dates and a link each; with none it says so and has no button.
- Removing deletes the listed events with their tags, pauses and phases; tags nothing uses any more are cleaned up; tasks, also completed ones, stay.
- An event that is no longer hidden when it is confirmed stays; one that became hidden in between stays, too. The answer is the number of removed events.
- Handles of current or pinned events, views, tags and tasks delete nothing; a malformed handle or more than 100 is refused and nothing is written.
- Other site's `Origin` is refused; without a session both functions are 401.
- Removing frees the name and room under the limit of 100 events.
- A hostile event name is escaped.
