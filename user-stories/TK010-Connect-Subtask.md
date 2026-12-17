# Connect Subtask

## User Story

As a user I would like to be able to convert a task to a subtask by draging the task inline on another task.

### Decisions (the developer follows these)
Design in [subtasks.md](../design/subtasks.md) ("Connecting by dragging"), rules in "Model". Owner decision: a task becomes a subtask by dragging it onto another task. Team decisions: AS-70 in [known-gaps.md](../known-gaps.md) (drag handle, long press on touch, drop zone to make a subtask independent, Undo in the banner, the context menu as the keyboard path).

- **New server function** `set_task_parent(task, parent)` (Origin guard, session, `instance` lock; empty `parent` makes the task independent). Returns the previous parent handle (for Undo) or an error code.
- **UI:** drag handle in `task_rows.rs`, drag state and drop targets on the list, "Make subtask of…" dialog and "Make independent" in `context_menu.rs`.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK010-A1 Building cycles or deep trees by moving tasks
- **Actor:** Anyone with a session, a script, or two tabs.
- **Target asset:** The one-level rule, list queries.
- **Goal:** Make a parent a subtask, a task its own parent, or two tasks each other's parent.
- **Abuse path:** 1) `set_task_parent(A, A)`. 2) `set_task_parent(parent, other)` for a task with subtasks. 3) In parallel: `set_task_parent(A, B)` and `set_task_parent(B, A)`.
- **Impact:** M. **Likelihood:** L.

### TK010-A2 CSRF rearranging tasks
- **Actor:** Malicious website.
- **Target asset:** Task structure.
- **Goal:** Hide tasks under other tasks or detach them.
- **Abuse path:** 1) A cross-site POST to `set_task_parent` with handles (needs valid handles).
- **Impact:** L. **Likelihood:** L.

### TK010-A3 Handles the server never issued
- **Actor:** Anyone with a session.
- **Target asset:** Tasks, the handle scheme.
- **Goal:** Move a task under a guessed or numeric parent, or probe handles.
- **Abuse path:** 1) `set_task_parent` with malformed, numeric, unknown or deleted handles in either field.
- **Impact:** L. **Likelihood:** L.

### TK010-A4 Accidental drops
- **Actor:** The owner (a slip of the mouse or a scroll on a phone).
- **Target asset:** Task structure.
- **Goal:** (Unintended) a task disappears under another one.
- **Abuse path:** 1) Scroll on a phone and drop a task on another. 2) The task vanishes from where the owner expects it.
- **Impact:** L. **Likelihood:** M.

### TK010-A5 Moving recurring tasks or overfull parents
- **Actor:** Anyone with a session, or a stale page.
- **Target asset:** Recurrence, subtask limit.
- **Goal:** Make a recurring task a subtask, or put 51 subtasks under a parent.
- **Abuse path:** 1) Drop a recurring task (the page may not know it changed). 2) Drop tasks in parallel onto a parent with 49 subtasks.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Rules checked in the `instance`-locked transaction (`subtask_self`, `subtask_depth`), so concurrent moves are serialised. | Tests for each path and the parallel case; no 500. |
| A2 | `guard()` and session first; handles in the POST body only. | Origin rejections logged. |
| A3 | Strict UUID parsing; unknown, malformed and deleted the same `task_gone`. | Tests; identical responses. |
| A4 | Drag only from the handle; long press on touch with `touch-action: none` only on the handle; a banner with Undo after every move. | Tests: Undo restores the previous parent. |
| A5 | `subtask_recur` and `subtask_limit` checked on the server in the lock, whatever the page showed. | Tests at the limit and with parallel moves. |

### Validation checks (tests)
- `set_task_parent(A, B)` makes A a subtask of B; listed under B; `set_task_parent(A, "")` makes it independent; the returned previous parent restores the old state (Undo).
- Moving a subtask to another parent.
- `set_task_parent(A, A)`: `subtask_self`; a parent onto another task, or a task onto a subtask: `subtask_depth`; a recurring task: `subtask_recur`; a parent with 50: `subtask_limit`; nothing written.
- Parallel `(A, B)` and `(B, A)`: one wins, the other fails with `subtask_depth`; one level remains.
- Malformed, numeric, unknown and deleted handles in either field: `task_gone`, identical.
- Foreign Origin or no session: nothing written.
- The context menu has "Make subtask of…" (dialog lists only valid parents, titles as text) and, on subtasks, "Make independent".

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
