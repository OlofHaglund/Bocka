# Templates

## User Story

As a user I often have reoccuring events. I would like to be able to create a template that I can use to create new events.

I would also like to select tasks I already have when I add tasks to an event template. For tempaltes that will include tasks list them.

For some templates I don't know the length of the event. Example: business trips can be everything from a few days to a week.


### Decisions
Design in [templates.md](../design/templates.md). Owner decisions: a template holds the event (length, tags, paused tasks) and a list of tasks that are created with due dates relative to the event's start; using it asks for the start date; templates are made with "Save as template" from an event and created, edited and deleted on the Templates page (TK008); "select tasks" picks from the existing active tasks and copies their title and tags into new task lines; the length may be left empty when it differs from time to time (the rules for that were chosen by the team). The task lines of an event template are listed on the Templates page and in the create-event dialog when it is chosen (owner, 2026-12-22; design in templates.md "Listing the task lines").

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### EV002-A1 Mass task creation through one event
- **Actor:** A script with a session, a CSRF attacker, or the owner by mistake.
- **Target asset:** Storage, the task list, the task limits.
- **Goal:** Create many tasks at once, or a half-created event when a limit is reached.
- **Abuse path:** 1) An event template with 50 task lines, used again and again. 2) Use it when 480 tasks are active.
- **Impact:** M. **Likelihood:** M.

### EV002-A2 CSRF and missing session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** Events, tasks, recurring tasks, templates.
- **Goal:** Create an event from a template that pauses the owner's recurring tasks, or change or delete templates.
- **Abuse path:** 1) A cross-site POST to `create_event` with a template, `save_event_template`, `save_event_as_template` or `delete_template`. 2) Or without a session.
- **Impact:** M. **Likelihood:** L.

### EV002-A3 Hostile template content
- **Actor:** Anyone with a session, or a crafted backup.
- **Target asset:** Page integrity, the created event and tasks.
- **Goal:** Stored XSS through the name or a task line, or an event or task the dialogs would refuse (length 0 or 10 000 days, 51 lines, dates before 2000, 11 tags on a created task).
- **Abuse path:** 1) Save or restore such a template. 2) Use it.
- **Impact:** M. **Likelihood:** L.

### EV002-A4 Naming records the server never issued
- **Actor:** Anyone with a session.
- **Target asset:** Templates, tags and tasks.
- **Goal:** Attach unknown tags, pause tasks that are not recurring or not existing, or use a guessed template.
- **Abuse path:** 1) Send guessed, malformed or cross-type handles for the template, its tags and its paused tasks.
- **Impact:** L. **Likelihood:** L.

### EV002-A5 Stale template silently pauses the wrong tasks
- **Actor:** The app (design bug).
- **Target asset:** Recurring tasks and their reminders.
- **Goal:** (Accidental) a template pauses a task the owner did not expect, or a deleted task's pause breaks the create.
- **Abuse path:** 1) A paused task in the template was deleted or lost its rule. 2) The template is used months later.
- **Impact:** M. **Likelihood:** L.

### EV002-A6 Reading tasks through the task chooser
- **Actor:** Anonymous client; hostile stored task text.
- **Target asset:** Task titles and tags; page integrity.
- **Goal:** Read all active tasks without logging in, or run script when the chooser lists a hostile title.
- **Abuse path:** 1) Call `list_task_choices` without a session. 2) Create a task with HTML in its title and open the chooser.
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | At most 50 lines per template; the task and tag limits apply to every created task; event, tasks and tags in one transaction under the instance lock (all or nothing); the event limits (`event_limit`, `view_rate`) apply. | Tests at the limits; nothing written on failure. |
| A2 | `guard()` and session on every function before any read or write. | Tests: cross-origin and no-session calls write nothing. |
| A3 | The event, view, tag, task and offset rule functions at save, at use and in the restore checker; database `CHECK`s; text nodes only. | Tests for each hostile value at save, use and restore. |
| A4 | UUID handles looked up by `public_id`; malformed and unknown give the same code; tags and pauses sent with the dialog are checked as in EV001 (`tag_gone`, `task_gone`). | Tests with malformed, unknown and cross-type handles. |
| A5 | Pauses are references with `ON DELETE CASCADE`; tasks without an active rule are left out when the dialog is filled; the dialog shows the checklist so the owner sees what will be paused before Create. | Tests: deleted and rule-less tasks are not in the filled checklist; the event's pauses equal what was sent. |
| A6 | `list_task_choices` requires a session and only reads; texts are shown as text nodes only; a copied line passes the same rules as a typed one at save. | Tests: no session gives 401 and no data; a copied text is stored through the normal rules. |

### Validation checks (tests)
- The Templates page lists each event template's task lines grouped by phase, with their days text and subtask lines; a template without lines shows none; a hostile text is shown as text.
- In the create-event dialog the chosen template's lines are listed by phase; after a start (and end) date is chosen each line shows the due date the create gives it, which matches the created tasks, also for During lines in an event shorter than the template.
- Save: valid template round-trips through `list_templates`; each rule gives its code and writes nothing (name empty, 51 characters, Cc/Cf, duplicate name in another case, length 0 and 367, no tag and 11 tags, unknown tag, non-recurring task, 51 task lines, a line with a bad text, days −1 and 366).
- Use: `create_event` with the template and start S creates the event and one task per line, due S − N (none when N is none), with the line's tags plus the event's tags, no start date, rule or reminder; the tasks are in the event view; a line whose tags and the event's tags are more than 10 gives `tag_count`; a due date before 2000-01-01 gives `date_range`.
- All or nothing: with `task_limit`, `task_total`, `tag_limit`, `event_limit` or `view_rate` reached, nothing is written (no event, no task, no tag).
- The tags and pauses sent with the form are used, not the template's; the dialog prefill lists only active recurring tasks.
- Save as template: name, length, tags, pauses and one line per active task of the event (tags without the event's tags, days = start − due, none for no due date or due on or after the start); more than 50 tasks is `template_tasks`; a taken name is `template_name_taken`.
- Deleting a task removes it from the template's pauses; deleting a tag used by a template is prevented from the orphan cleanup.
- Handles: malformed, unknown, task, view and event handles all give `template_gone` for use, edit and delete.
- Limits: the 21st event template is `template_limit`; the rate is shared with task templates.
- Choose tasks: `list_task_choices` returns the active tasks newest first (subtasks included, completed ones not) with the title and ` #tag` per tag, only `id` and `text`; it writes nothing; 401 with no data without a session; a returned text saved as a line is accepted unchanged.
- Unknown length: saving with an empty length round-trips as none, also through edit in both directions, "Templates" shows "Any length", and a During line may then have 0–365 days; with a length the limit is back.
- Using such a template needs an end date (`date_invalid` without one); a During task after the chosen end is due on the last day; the dialog fills in no end date and clears one that came from another template's length.
- A backup with and without the length restores the same; a length of 0, 367 or text is refused.
- CSRF and session for every writing function.
- Rendering: the create-event dialog has the Template select; the event's context menu and the event view header have "Save as template"; hostile names are escaped.
- Backup: event templates with tags, pauses and lines are exported and restored with their ids; a backup without `event_templates` restores with none; a template naming an unknown tag or task in a backup is refused.
