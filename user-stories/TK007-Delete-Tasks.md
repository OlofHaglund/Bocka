# Delete Tasks

## User Story
As the owner I would like to be able to delete a tasks.

### Decisions
Design in [deleting.md](../design/deleting.md). Owner decisions: right-click menu on a task row and a Delete button in the detail view; no confirmation, an Undo banner instead; a recurring task is deleted with its series; deleted tasks are removed for real.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK007-A1 Deleting tasks cross-site or without a session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** The owner's tasks.
- **Goal:** Delete tasks through the owner's browser or directly.
- **Abuse path:** 1) A cross-site POST to `delete_task` with a handle (from a screenshot or guess). 2) Or a POST without a cookie.
- **Impact:** H. **Likelihood:** L.

### TK007-A2 Mass deletion with a stolen session or a script
- **Actor:** Someone with a session.
- **Target asset:** All tasks.
- **Goal:** Delete everything quickly; undo tokens expire.
- **Abuse path:** 1) Read all handles from the page. 2) Call `delete_task` for each.
- **Impact:** H. **Likelihood:** L.

### TK007-A3 Abusing undo
- **Actor:** Someone with a session, a replayed request.
- **Target asset:** Data integrity and the limits.
- **Goal:** Restore a task twice (duplicates), restore over the limits, restore a stale snapshot over a newer task, or use someone's token.
- **Abuse path:** 1) Call `undo_delete_task` twice with one token, after 60 seconds, with a guessed or malformed token, or when 500 tasks are active.
- **Impact:** M. **Likelihood:** L.

### TK007-A4 Snapshot table growth or leakage
- **Actor:** Script with a session; anyone with DB or backup access.
- **Target asset:** Storage; deleted task text.
- **Goal:** Fill `deleted_tasks`, or read text the owner meant to delete.
- **Abuse path:** 1) Create and delete tasks in a loop. 2) Snapshots are never purged.
- **Impact:** M. **Likelihood:** L.

### TK007-A5 Malformed handles and an oracle
- **Actor:** Script with a session.
- **Target asset:** Server stability.
- **Goal:** Trigger a 500 or learn something from different answers.
- **Abuse path:** 1) Send empty, 1 MB, SQL text, numeric and unknown handles.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Origin guard and session first; handles only in POST bodies. | Origin rejections and unauthenticated calls logged. |
| A2 | Accepted: whoever holds the session is the owner (AU003); backups (APP001) are the recovery path. Deleting is one task per call; ingress rate limit (optional, [deployment.md](../design/deployment.md)). | Each delete logged (id only); a count per minute is visible in the log. |
| A3 | A token is single use (the row is deleted by the undo, in the instance lock), valid 60 seconds, a random UUID; the task comes back with its old handle only if no task has it; limits are checked as for a create; malformed or unknown tokens give `undo_gone`. | Undo failures logged with the code. |
| A4 | Snapshots older than 60 seconds are purged by the scheduler loop; at most one snapshot per deleted task; the existing create rate limit (20 per minute) bounds the loop. | Log the purge count. |
| A5 | Strict UUID parsing; unknown and malformed give the same `task_gone`. | Code review; tests. |

### Validation checks (tests)
- Deleting removes the task, its tags links, recurrence and pauses; an orphan tag is removed; the task count drops (a new task can be created at the former limit).
- Undo within 60 seconds restores the task with the same handle, title, description, dates, recurrence, reminder, completion, tags (re-creating a cleaned-up tag with its old id) and pauses of events that still exist; a second undo with the same token is `undo_gone`; after 60 seconds `undo_gone`; at 500 active tasks undo is `task_limit`.
- Foreign, `null` or missing `Origin`, or no session: nothing deleted or restored.
- Malformed and unknown handles and tokens give `task_gone` / `undo_gone` without a 500.
- The purge removes snapshots older than 60 seconds only.
- A deleted task with a reminder is never sent by the scheduler.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
