# Hide Old Events

## User Story

As a user I want old events where all tasks are done to be automatically hidden from the views list. This as since all tasks are done they are now only clutter.

### Decisions
Design in [events.md](../design/events.md) "Old events". Chosen by the team: what counts as old and done, that a pinned event stays, and that the event stays in the list while it is open.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### EV004-A1 An event with open tasks is hidden
- **Actor:** The app (bug); a wrong clock or time zone.
- **Target asset:** The owner's overview of what is left to do.
- **Goal:** (Accidental) tasks are forgotten because their event is gone from the list.
- **Abuse path:** 1) "Today" is taken from the server's zone instead of the owner's, so an event is hidden on its last day. 2) Or a task with a sub tag of the event's tag isn't counted.
- **Impact:** M. **Likelihood:** M.

### EV004-A2 The list becomes slow
- **Actor:** The owner with much data; script with a session.
- **Target asset:** Availability: the pane is read with every list.
- **Goal:** Make every page slow.
- **Abuse path:** 1) 100 old events with 10 tags each and 500 open tasks. 2) Load the page.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | The same day as the list itself (owner's zone), the same tag rule as the event view; nothing is changed or deleted, so the event comes back as soon as a task is open again. | Tests around midnight in other zones, with sub tags, unchecking and pinning. |
| A2 | One query that reads the open tasks of all events once; at most 100 events, 10 tags each and 500 active tasks. | The existing "slow task list" log line; test with the limits. |

### Validation checks (tests)
- An event whose last day has passed is left out of the pane when it has no tasks or only completed ones; on its last day, or with an open task, it is listed.
- An open task counts through a sub tag of the event's tag, too.
- A repeating task doesn't keep the event in the list. Neither does an open task that also belongs to an event that isn't over; when that event is over, the task counts.
- Unchecking a task, or adding an open one, brings the event back.
- A pinned event stays in "Pinned Views"; unpinned, it is hidden.
- The link to a hidden event still shows it, and it is in the pane while it is open.
- The day follows the owner's zone, not the server's.
- A hidden event still pauses nothing, keeps its name taken, counts towards the limit and is in the backup.
