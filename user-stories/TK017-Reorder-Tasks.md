# Reorder tasks

## User Story

As a user I would like to be able to reorder tasks in the list.

### Decisions (the developer follows these)
Design in [task-model.md](../design/task-model.md) ("Order") and [subtasks.md](../design/subtasks.md) ("Connecting by dragging"). All chosen by the team.

- **New server function** `move_task(task, other, newer)` (Origin guard, session): puts a task right next to another one.
- **UI:** a drop near the top or bottom edge of a row, and "Move up" and "Move down" in the context menu.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK017-A1 A backup with impossible places
- **Actor:** Someone who gives the owner a changed backup file.
- **Target asset:** The order of the lists.
- **Goal:** Keep a task above all new ones for ever, or make a later backup impossible to restore.
- **Abuse path:** 1) Set `position` far in the future, before 1970 or to text that is no time. 2) The owner restores the file.
- **Impact:** L. **Likelihood:** L.

### TK017-A2 A drop with another result than meant
- **Actor:** The owner (a slip of the mouse or finger).
- **Target asset:** Task structure.
- **Goal:** (Unintended) a task becomes a subtask instead of moving, or the other way round.
- **Abuse path:** 1) Drag a task between two others. 2) Let go a few pixels too far.
- **Impact:** L. **Likelihood:** M.

### TK017-A3 Many writes from one move
- **Actor:** A script with a session.
- **Target asset:** Server time, the size of a sync answer.
- **Goal:** Make each move change as many tasks as possible.
- **Abuse path:** 1) Create many tasks at the same moment, for example with an event template. 2) Call `move_task` between them in a loop.
- **Impact:** L. **Likelihood:** L.

### TK017-A4 CSRF, missing session and handles the server never issued
- **Actor:** Malicious website; anonymous client; anyone with a session.
- **Target asset:** The order of the tasks, the handle scheme.
- **Goal:** Change the order without the owner, or learn which handles exist.
- **Abuse path:** 1) A cross-site or anonymous POST to `move_task`. 2) Malformed, unknown and deleted handles in either field.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | `position` is checked like the other instants: not before 1970, at most a day in the future (`backup_values`). The app itself never makes one outside that. | The log has the position of the record and the rule. |
| A2 | A line shows where the task goes, and the row is marked when it would become a subtask. Undo in the banner for a subtask; a move changes nothing but the order. | Browser test of both drops. |
| A3 | A move without room makes room with steps of a millisecond, so it only touches the tasks that are closer than that, at most all 2000; the next moves there have room. | `task moved: shifted=` in the log. |
| A4 | `guard()` and session first; unknown, malformed and deleted handles are the same `task_gone`. | Origin rejections and unauthenticated calls logged. |

### Validation checks (tests)
- A task moved above or below another one is right next to it in every view, also when other tasks between them are hidden in that view; the rest keep their order. The order stays after a reload.
- Subtasks change places within their parent (list and detail dialog).
- A new task is above all others, also after moves to the top.
- Moves between tasks of the same moment, and many moves to the same place, keep every other task in order.
- Moving a task next to itself changes nothing.
- A row of the same list: near the edges above or below, in the middle a subtask. A repeating task or a parent is only moved. A row of another phase or another parent takes no move.
- "Move up" and "Move down" are only offered when there is a row there.
- Two devices: the later move of a task wins; a move next to a task that was deleted meanwhile is dropped without a message.
- Backup round trip keeps the order; `position` too far in the future, before 1970 or malformed: `backup_values`, nothing written. A file without it has the order of creation.
- Malformed, unknown and deleted handles in either field: `task_gone`, identical. Foreign Origin or no session: nothing written.
