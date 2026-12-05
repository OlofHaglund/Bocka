# Templates

Templates for tasks (TK008) and events (EV002). Owner decisions: a task
template creates its task with **one click**; an event template holds the
event **and its tasks** and is used by choosing a start date; templates are
made with **"Save as template"** from an existing task or event, and created,
edited and deleted on a **Templates page** reached from a link at the bottom of
the left pane. Everything else here was chosen by the team (AS-65 in
[known-gaps.md](../known-gaps.md)).

Related: [task-model.md](task-model.md), [tags.md](tags.md),
[recurrence.md](recurrence.md), [reminders.md](reminders.md),
[events.md](events.md), [conventions.md](conventions.md),
[backup-format.md](backup-format.md), [deleting.md](deleting.md).

## Task template

| Field | Rule |
|---|---|
| Text | The title **as typed in the create form**, including `#tag` words (1–200 characters as typed). Checked at save with the create rules: the tag split, title rules (`title_*`) and tag name rules (`tag_*`, at most 10 tags). Tags are stored as words, not as references: a tag that no longer exists is created again when the template is used (with the tag limits). |
| Description | Optional, the task description rules (`description_*`). |
| Due | None, or **N days after the day of use**, N 0–365 (0 = the same day). Otherwise `template_offset`. |
| Start | None, or N days after the day of use, 0–365, not after the due offset (`date_order`). |
| Repeat | Optional recurrence rule, the same kinds and parameter rules as the create form; needs a due offset (`recur_needs_due`). The anchor is set when the task is created (the computed due date). |
| Remind me | Optional `HH:MM` (reminder rules); needs a due offset (`remind_needs_due`). |

The list shows the text (title and tags) and a short summary of the due offset
("due in 3 days", "due today", nothing when none) and the repeat rule.
Templates are listed by their text, ignoring case; duplicates are allowed.

### Using a task template (one click)

- The create form gets a **templates button** (a document icon,
  `aria-label="Create from template"`, `aria-haspopup="menu"`) inside the
  title field to the left of the calendar button. It opens a menu of the task
  templates (the shared menu pattern of `context_menu.rs`: arrow keys, Escape).
  With no templates the menu has one entry, "No templates. Manage templates",
  linking to `/templates`.
- **Choosing an entry creates the task at once** (no form fill), in the
  current view's page; the list reloads and the notice banner says
  "Created from template." The view's prefill is not applied: the task gets
  exactly what the template says.
- The Templates page also has a **Create task** button on every task template.
- Server function `create_task_from_template(template)` (form action like
  `create_task`; Origin guard, session). Dates are computed from today in the
  owner's zone (the `tz` cookie, as for the lists). The task is created by the
  same code as `create_task` with the template's text, description, dates,
  rule and reminder, so every task rule, limit (`task_total`, `task_limit`,
  `task_rate`) and tag limit applies. An unknown or malformed handle is
  `template_gone` and nothing is written.

### Save as template (from a task)

- The task detail dialog (TK004) gets a **"Save as template"** button at the
  bottom. It saves the task's current state as a new task template: the title
  followed by ` #tag` for each tag (in the task's tag order), the description,
  the due and start dates as offsets from today (a date before today becomes
  0; the start offset keeps its distance from the due offset, at least 0), the
  repeat rule (without its history) and the reminder.
- When the composed text is longer than 200 characters the result is
  `template_text_long` and nothing is saved.
- Success shows "Saved as template." in the dialog with a link to
  `/templates`. The task itself is not changed.
- Server function `save_task_as_template(task)` (dialog function).

## Event template

| Field | Rule |
|---|---|
| Name | The event name rules (1–50 characters, no Cc/Cf). Unique among event templates, ignoring case (`template_name_taken`); it may equal a view or event name. |
| Length | Days from the start to the end, both included: 1–366 (`template_length`). |
| Tags | 1–10 existing tags, chosen like in the create-event dialog (`event_tags`). Stored as references (`event_template_tags`), so they keep the tags from the orphan cleanup ([tags.md](tags.md)). |
| Paused tasks | Recurring tasks to pause, as in the create-event checklist; at most 50 (`event_pauses`). Stored as references; a deleted task drops out of the template (cascade). A task whose rule was removed is left out when the template is used. |
| Tasks | 0–50 task lines (`template_tasks`). Each line: a text with `#tag` words (the task template text rules) and **days before the start**, None or 0–365 (0 = on the start day; `template_offset`). Kept in the order entered. |

### Using an event template

- The **Create new Event** dialog gets a **Template** select at the top
  ("None" by default, then the event templates by name). Choosing one fills
  the name (the template's name), the tags and the paused tasks, and shows
  the template's task lines read-only ("These tasks will be created: …").
  When a start date is chosen, the end date is set to start + length − 1. The
  owner can still change every field before Create. Choosing "None" again
  clears what the template filled.
- The Templates page has a **Use** button on every event template that opens
  the same dialog with the template chosen.
- `create_event` gets an optional `template` handle. With it, after the event
  is created in the same transaction, one task is created for each task line:
  the line's text and tags plus **all the event's tags** (so the task is part
  of the event; duplicates once; more than 10 tags in all is `tag_count`), due
  on start − N days (none when the line has none), no start date, no rule, no
  reminder. All or nothing: a task or tag limit (`task_total`, `task_limit`,
  `tag_limit`, `tag_rate`) fails the whole create and nothing is written. The
  per-minute task rate (`task_rate`) is not applied to these tasks; the event
  rate (`view_rate`) bounds them. A due date before 2000-01-01 is `date_range`.
- An unknown or malformed template handle is `template_gone`.
- The tags and pauses actually used are the ones sent with the form, so a
  change in the dialog wins over the template.

### Save as template (from an event)

- The event's context menu in the left pane (next to "Delete") and the event
  view's header get **"Save as template"**. It saves: the event's name, its
  length, its tags, its paused tasks, and one task line for each active task
  that is part of the event (newest first, at most 50; more is
  `template_tasks`): the task's title with ` #tag` for each of its tags that
  is not one of the event's tags, and days before the start = start − due
  (None for no due date or a due date on or after the start: such a task
  becomes "None"; more than 365 days before the start is saved as 365).
- The name must be free among event templates (`template_name_taken`); then
  the owner renames the existing template first.
- Success shows "Saved as template." with a link to `/templates`.
- Server function `save_event_as_template(event)` (dialog function).

## Templates page (`/templates`)

- Linked from the bottom of the left pane: a **templates icon** next to the
  settings icon (`aria-label="Templates"`, `aria-current="page"` on the page),
  also in the mobile menu.
- Same layout as the settings page (left pane, right pane). Heading
  "Templates", then two sections: **Task templates** and **Event templates**,
  each with a "New task template" / "New event template" button and the list.
- Every entry has **Edit**, **Delete** and (task) **Create task** or (event)
  **Use**. Delete asks for confirmation ("Delete template <name>?") and has no
  undo.
- **Edit and New** open a dialog with all fields and **Save** and **Cancel**
  buttons (explicit save, not auto-save, because an event template is
  changed as a whole). The task template dialog reuses the create form's
  title field with tag autocomplete, the description field, number fields for
  the offsets, the Repeat section and Remind me. The event template dialog
  has name, length, the tag picker, the paused-task checklist, and the task
  lines (text field, days field, a remove button each, and "Add task"; rows with an empty text are left out when saving).
- Server functions: `list_templates()` (read only), `save_task_template(id?,
  …)`, `save_event_template(id?, …)` (no id: create; with id: replace all
  fields in one transaction; unknown id `template_gone`), `delete_template(id)`.
  All writing functions are dialog functions with the Origin guard and the
  session.

## Limits (per instance)

At most **100 task templates** and **20 event templates**
(`template_limit`), and **10 new templates per rolling minute** of both kinds
together (`template_rate`), checked in the instance lock. Editing does not
count.

## Identifying and storage

Every template has a random `public_id` (UUID) as its handle; database ids
never reach the browser (conventions). Tables:

- `task_templates(id, public_id unique, text, description, due_offset,
  start_offset, remind_at, created_at, updated_at)` with `CHECK`s for the
  lengths and ranges and `start_offset <= due_offset`.
- `task_template_recurrence(template_id pk references task_templates on
  delete cascade, kind, n, unit, weekday, month, day)`: the rule columns of
  `task_recurrence` without anchor and history.
- `event_templates(id, public_id unique, name, name_key unique, length_days,
  created_at, updated_at)`.
- `event_template_tags(template_id references event_templates on delete
  cascade, tag_id references tags deferrable initially deferred, primary key
  (template_id, tag_id))`.
- `event_template_pauses(template_id … on delete cascade, task_id references
  tasks on delete cascade, primary key (template_id, task_id))`.
- `event_template_tasks(template_id … on delete cascade, position, text,
  days_before, primary key (template_id, position))`.

The tag orphan cleanup ([tags.md](tags.md)) also keeps tags referenced by
`event_template_tags`.

## Backup

Backup and restore include templates as two new optional top-level lists of
version 1 ([backup-format.md](backup-format.md)), so older backups (without
them) still restore with no templates:

```json
"task_templates": [
  { "id": "uuid", "text": "Water the flowers #home", "description": null,
    "due_offset": 0, "start_offset": null, "remind_at": null,
    "recurrence": { "kind": "weekly", "n": null, "unit": null,
                    "weekdays": [1, 4], "month": null, "day": null },
    "created_at": "…" }
],
"event_templates": [
  { "id": "uuid", "name": "Vacation", "length_days": 14,
    "tags": ["tag uuid"], "pauses": ["task uuid"],
    "tasks": [ { "text": "Pack #travel", "days_before": 1 } ],
    "created_at": "…" }
]
```

The restore checker validates them with the same rule functions as the
dialogs, and restoring replaces them like everything else.

## Error codes

New: `template_gone`, `template_offset`, `template_length`,
`template_name_taken`, `template_tasks`, `template_text_long`,
`template_limit`, `template_rate`. Texts go in `tasks/messages.rs`. Existing
codes are reused where the rule is the same.
