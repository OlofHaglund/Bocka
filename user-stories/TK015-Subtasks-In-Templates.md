# Subtasks in templates

## User Story
As a user I have tasks with subtasks that I do again and again. I would like templates for tasks and for events to include the subtasks, so that using a template creates them too.

### Decisions
Design in [templates.md](../design/templates.md) "Subtasks in templates". Owner decision (2026-12-20): both kinds of template hold subtasks. "Save as template" includes them, using a template creates them, and they can be edited on the Templates page. Owner decision (2026-12-20): subtasks that are already checked are included too, as open ones. A subtask line holds only its title and tags (team decision).

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK015-A1 Task flooding through one click
- **Actor:** A script with a session, or the owner by mistake.
- **Target asset:** Storage and the task list.
- **Goal:** Create thousands of tasks with few requests, because one template now creates many.
- **Abuse path:** 1) Save a template with as many subtasks as possible, or an event template where every line has many. 2) Use it in a loop.
- **Impact:** M. **Likelihood:** M.

### TK015-A2 Hostile or impossible subtask lines
- **Actor:** Anyone with a session, a CSRF attacker, or a crafted backup.
- **Target asset:** Page integrity; the one-level rule for subtasks.
- **Goal:** Stored XSS, or tasks the app would refuse: a subtask of a subtask, a subtask without a parent, hidden characters, too many tags.
- **Abuse path:** 1) Send a subtask line first, two levels deep, or with markup, control characters or 11 tags. 2) Or put them in a backup and restore it. 3) Use the template.
- **Impact:** M. **Likelihood:** L.

### TK015-A3 Half-created tasks
- **Actor:** The owner by accident; a script with a session.
- **Target asset:** The task list.
- **Goal:** Leave a parent without some of its subtasks.
- **Abuse path:** 1) Use a template when a limit is reached in the middle of it.
- **Impact:** L. **Likelihood:** M.

### TK015-A4 CSRF, missing session and guessed handles
- **Actor:** Malicious website; anonymous client; anyone with a session.
- **Target asset:** Tasks and templates.
- **Goal:** Create or change templates and tasks as the owner, or probe handles.
- **Abuse path:** 1) The calls of TK008-A1 and TK008-A4, with subtask lines.
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | At most 50 subtasks per task and per task template, and 50 lines in all per event template, subtasks counted. Every created task counts towards `task_total` and `task_limit`; a task template use is checked once against `task_rate` and its tasks count in that window; event templates stay bound by `view_rate`. | Tests at the limits; the existing limit logs. |
| A2 | The same rule functions for the text of every line; a subtask line must follow a task line and can't have its own; a database `CHECK` as second layer; the restore checker uses the same functions; text only as text nodes. | Tests for each value at save, at use and in a restored backup. |
| A3 | Parent and subtasks are created in one transaction: all or nothing. | Tests that a failing limit writes nothing. |
| A4 | No new way in: the functions of TK008 and EV002 with their Origin guard, session and handles. | Their tests, also run with subtask lines. |

### Validation checks (tests)
- Save as template from a task with subtasks (checked ones included), and from an event whose tasks have subtasks: the template holds them in the same order under the right parent; the tasks are unchanged.
- Use: parent and subtasks are created, linked and in order; completed subtasks of the original come back as open ones.
- Edit: adding, changing and removing subtask lines round-trips; removing a task line removes its subtask lines.
- Each value in A2 gives its error code and writes nothing.
- Limits: 50 subtasks work and 51 fail; an event template with 50 lines in all works and 51 fail; a use that would pass a task limit writes nothing.
- Wrong `Origin`, no session, and unknown handles write nothing.
- Backup: subtask lines are exported and restored; a backup without them, and one from an older version, restores as before.
- Templates saved before this change still work and have no subtasks.
