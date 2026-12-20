# Task Actions

## User Story
As a user I want to add actions to a task that run when I check it.

- I can add, change, reorder and remove actions on a task.
- I can choose the action "Create a new task", with a title and when it is due.

Example: checking "Hang up the laundry" creates "Put the clothes away" for tomorrow.

### Decisions
Design in [actions.md](../design/actions.md). Owner decisions: unchecking removes the created task if it is unchanged, and the created task gets the same tags.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK012-A1 Unchecking deletes a task the owner has worked on
- **Actor:** The app (bug); two devices at once.
- **Target asset:** The owner's tasks.
- **Goal:** (Accidental) lose a created task with changes, without Undo.
- **Abuse path:** 1) Check a task, then give the created task a description, date, tag, subtask or action, or check it. 2) Uncheck the first task, perhaps much later or from another device.
- **Impact:** H. **Likelihood:** M.

### TK012-A2 Changing actions cross-site or without a session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** The owner's tasks.
- **Goal:** Plant actions that create tasks later, or read them.
- **Abuse path:** 1) A cross-site POST to `save_task_actions` with a handle from a link. 2) Or a call without a cookie.
- **Impact:** M. **Likelihood:** M.

### TK012-A3 Flooding through actions
- **Actor:** Script with a session; the owner by mistake.
- **Target asset:** The task list and the limits.
- **Goal:** Create a great many tasks, or an endless chain.
- **Abuse path:** 1) Ten actions on a task that repeats every day, checked again and again. 2) Or a created task that has actions, too.
- **Impact:** M. **Likelihood:** L.

### TK012-A4 An action runs twice or half
- **Actor:** Double click, two devices, a limit that is reached, a crash.
- **Target asset:** Correct tasks.
- **Goal:** (Accidental) the same task twice, or a checked task without its action.
- **Abuse path:** 1) Check the same task on two devices at once. 2) Or with 499 active tasks and three actions.
- **Impact:** L. **Likelihood:** M.

### TK012-A5 Hostile settings
- **Actor:** Script with a session; a changed backup file.
- **Target asset:** The page and the stored data.
- **Goal:** Run script, or store an action the app can't run.
- **Abuse path:** 1) Save or restore an action with HTML in its title, an unknown type, −1 or 10 000 days, or 11 actions. 2) Check the task.
- **Impact:** H. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | The task is compared with how it was created (all fields, tags, phases, actions) and must have no subtasks; any difference keeps it. One transaction under the instance lock. | The number of removed and kept tasks is logged; a test per kind of change. |
| A2 | Origin guard and session. | Origin rejections and requests without a session are logged. |
| A3 | At most 10 actions; the limits of 500 active and 2000 tasks apply; created tasks have no actions, so there are no chains. | Limit refusals are logged; tests at the limits. |
| A4 | The check and its actions are one transaction under the instance lock and only run when the check changes something. | Tests with two checks at once and with each limit. |
| A5 | The rule functions of task titles and templates at save, at restore and when it runs; database `CHECK`s; text nodes and input properties only. | Tests for each hostile value at save and restore. |

### Validation checks (tests)
- Actions are saved, changed, reordered and removed, and come back in order; each wrong value has its code and changes nothing.
- Checking creates one task per action, in one go, with the title, the due date from the owner's today, the tags (own text first, at most 10) and the phases, and nothing else; also for a repeating task at each check, and when its rule ends.
- A check that changes nothing (already checked, old date, two devices at once) creates nothing.
- Subtasks completed together with the parent fire theirs.
- Unchecking removes the untouched created tasks and unused tags; a created task that was changed in any way, has a subtask or is checked stays. The same for a repeating task on the same day; on the next day nothing is removed.
- Checking again after unchecking creates them again, once.
- With too little room under a limit, the check is refused and nothing is written.
- Deleting the task and undoing it keeps the actions; a backup and restore, too; a file without actions restores with none.
- Other sites' `Origin` is refused; without a session it is 401.
- A hostile title is shown as text.
