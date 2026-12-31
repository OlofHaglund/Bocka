# Subtasks

## User Story

As a user I want to be able to create subtasks connected to other tasks.

As a user I want to be able to right click on a task and choice an option that is create subtask that will let me create a new subtask connected to the task.

### Decisions (the developer follows these)
Design in [subtasks.md](../design/subtasks.md) (Model, Creating, Showing, Checking, Deleting, Backup). Owner decisions: one level; subtasks shown indented under their parent when the parent is in the view, otherwise as a normal row with "in: <parent>"; added from the parent's detail dialog; a parent with open subtasks cannot be checked: the owner is asked "Are all subtasks done?" and Yes completes the parent and the subtasks.

- **From the context menu:** "Create subtask" on an active task that is not a subtask opens a small dialog that calls the same `create_subtask`.
- **New server function** `create_subtask(parent, title)` (dialog function: Origin guard, session, `instance` lock, every task and tag limit).
- **Changed:** `set_task_completed` gets `complete_subtasks` (default false) and the error `subtask_open`; `list_tasks` returns subtasks with their parent; `get_task_detail` returns the subtasks or the parent; `update_task_dates` refuses a rule on a subtask (`subtask_recur`); deleting and undo (TK007) include subtasks; backup and restore carry `parent`.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK009-A1 Cycles, deep trees and self-reference
- **Actor:** Anyone with a session, a script, or a hand-edited backup.
- **Target asset:** List queries, the check and delete cascades, the browser.
- **Goal:** Make a task its own ancestor or build a deep chain so a query or the renderer loops, recurses deeply or fails.
- **Abuse path:** 1) `create_subtask` under a subtask. 2) Restore a backup where A's parent is B and B's parent is A, or A's parent is A. 3) Concurrent requests that each make one task the other's subtask.
- **Impact:** M. **Likelihood:** L.

### TK009-A2 Skipping the "Are all subtasks done?" question
- **Actor:** A stale page, a script, or a CSRF attacker.
- **Target asset:** Subtask completion state.
- **Goal:** Complete a parent while subtasks stay open, or complete all subtasks silently.
- **Abuse path:** 1) POST `set_task_completed(parent, true)` without `complete_subtasks`. 2) A cross-site POST with `complete_subtasks=true`. 3) Check the parent from a page loaded before a subtask was added.
- **Impact:** L. **Likelihood:** M.

### TK009-A3 Flooding through subtasks
- **Actor:** A script with a session.
- **Target asset:** Task limits, list size, the dialog.
- **Goal:** Get around the task limits or make one dialog or list huge.
- **Abuse path:** 1) Call `create_subtask` in a loop on one parent. 2) Make 500 parents with 50 subtasks each so a view shows 25 000 rows.
- **Impact:** M. **Likelihood:** L.

### TK009-A4 Handles the server never issued
- **Actor:** Anyone with a session.
- **Target asset:** Tasks, the handle scheme.
- **Goal:** Attach a subtask to a guessed, numeric or database-id parent, or learn which handles exist.
- **Abuse path:** 1) `create_subtask(parent=1)`, a malformed handle, an unknown UUID, a deleted task's handle. 2) Compare responses.
- **Impact:** L. **Likelihood:** L.

### TK009-A5 Stored XSS or leaking through the parent title
- **Actor:** Anyone with a session, or a CSRF attacker.
- **Target asset:** Page integrity.
- **Goal:** Run script through the parent's title shown in "in: <parent>", "Back to <parent>" or "Subtask of <parent>".
- **Abuse path:** 1) Give the parent a title with markup. 2) Open a view where the subtask is shown alone, or its dialog.
- **Impact:** H. **Likelihood:** L.

### TK009-A6 Losing work through cascades
- **Actor:** The owner by mistake, or a CSRF attacker.
- **Target asset:** Subtasks.
- **Goal:** Delete many subtasks at once with no way back, or lose them when a recurring parent moves on.
- **Abuse path:** 1) Delete a parent with 50 subtasks. 2) Check a recurring parent (its subtasks reopen).
- **Impact:** M. **Likelihood:** L.

### TK009-A7 CSRF and missing session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** Tasks.
- **Goal:** Create subtasks or complete parents without the owner.
- **Abuse path:** 1) A cross-site POST to `create_subtask` or `set_task_completed` with `complete_subtasks`. 2) A direct POST without a session.
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | One level enforced in the locked transaction (`subtask_depth`, `subtask_self`), and restore runs the same rule functions on the whole file before writing; list queries read one level only (`parent_id = any($ids)`), no recursion; the renderer nests one level. | Tests for each path; concurrent test ends with one level and no 500. |
| A2 | The server refuses checking a parent with open subtasks unless `complete_subtasks` is true (`subtask_open`); the flag only comes from the confirmation dialog; Origin guard and session first. | Tests; `subtask_open` logged without handles. |
| A3 | 50 subtasks per parent (`subtask_limit`); subtasks count against 2000/500 and the rate; the 500-row cap counts subtasks. | Tests at each limit; limits logged. |
| A4 | Handles parsed strictly as UUIDs; unknown, malformed and deleted are the same `task_gone`; no numbers accepted. | Tests; identical responses. |
| A5 | Titles only as text nodes (conventions); the "in:" and Back buttons get the title as child text, never an attribute. | Rendering tests with markup titles. |
| A6 | Deleting a parent is undoable with its subtasks (TK007 snapshot); a recurring parent's subtasks reopen instead of being deleted. | Tests: undo restores parent and all subtasks. |
| A7 | `guard()` and `session::authenticate` first in `create_subtask` and `set_task_completed`. | Origin rejections and unauthenticated calls logged. |

### Validation checks (tests)
- `create_subtask` creates a subtask with the tags from its title and no dates; listed in the parent's dialog oldest first.
- "Create subtask" is in the context menu of an active task, not of a subtask or a completed task; the subtask appears under its task, and a refused one shows the error in the dialog.
- Under a subtask: `subtask_depth`; 51st subtask: `subtask_limit`; at 2000 tasks `task_total`, at 500 active `task_limit`; nothing written.
- Unknown, malformed (`1`, `abc`) and deleted parent: `task_gone`, identical.
- A view showing the parent shows its active subtasks indented under it, also ones that do not match the view; a subtask matching a view without its parent is a row with "in: <parent>"; no subtask is listed twice; the parent row shows "1/3".
- Checking a parent with an open subtask without `complete_subtasks`: `subtask_open`, nothing written; with it: parent and open subtasks completed with the same time; a parent with only completed subtasks is checked directly.
- Recurring parent: Yes completes the occurrence, the parent moves on and its subtasks are active again.
- Unchecking a parent restores only the parent; unchecking a subtask leaves a completed parent completed.
- Deleting a parent removes its subtasks; undo restores all of them with their tags.
- A rule on a subtask (`update_task_dates`): `subtask_recur`.
- Titles with `<script>` in "in:", "Back to" and "Subtask of" render as text.
- Backup round trip keeps parents; a file with a cycle, self-parent, two levels, 51 subtasks, a recurring subtask or an unknown parent is rejected with its position, nothing written.
- Foreign Origin or no session: nothing written.
