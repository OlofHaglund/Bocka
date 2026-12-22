# Templates

Templates for tasks (TK008) and events (EV002). Owner decisions: a task
template creates its task with **one click**; an event template holds the
event **and its tasks** and is used by choosing a start date; templates are
made with **"Save as template"** from an existing task or event, and created,
edited and deleted on a **Templates page** reached from a link at the bottom of
the left pane. Everything else here was chosen by the team.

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
| Length | Days from the start to the end, both included: 1–366 (`template_length`), or empty when it differs from time to time (owner, see "Events of unknown length"). |
| Tags | 1–10 existing tags, chosen like in the create-event dialog (`event_tags`). Stored as references (`event_template_tags`), so they keep the tags from the orphan cleanup ([tags.md](tags.md)). |
| Paused tasks | Recurring tasks to pause, as in the create-event checklist, without a limit. (One request holds 128 KB, so 500 pauses together with 50 lines of almost only emoji are refused and nothing is saved; ordinary text fits by far.) Stored as references; a deleted task drops out of the template (cascade). A task whose rule was removed is left out when the template is used. |
| Tasks | 0–50 task lines (`template_tasks`). Each line: a text with `#tag` words (the task template text rules), a **phase** (EV001 phases, [events.md](events.md) "Phases": Before, On the start day, During, After; default Before; another word is `event_phase`) and a **number of days** for that phase, None for no due date or: Before N days before the start, 0–365 (0 = on the start day); On the start day 0 (due on the start; any other number is `template_offset`); During N days after the start, 0 to length − 1 (0–365 without a length); After N days after the end, 0–365 (0 = the day after the end). Out of range is `template_offset`. Kept in the order entered. |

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
  by the line's phase (Before start − N, On the start day the start, During
  start + N but at most the event's last day, because the event may be shorter
  than the template (owner decision, 2026-12-20), After end + 1 + N; none when
  the line has no number), no start
  date, no rule, no reminder, and the line's phase stored for the event (no
  row for Before). All or nothing: a task or tag limit (`task_total`, `task_limit`,
  `tag_limit`, `tag_rate`) fails the whole create and nothing is written. The
  per-minute task rate (`task_rate`) is not applied to these tasks; the event
  rate (`view_rate`) bounds them. A due date before 2000-01-01 is `date_range`.
- An unknown or malformed template handle is `template_gone`.
- The tags and pauses actually used are the ones sent with the form, so a
  change in the dialog wins over the template.

### Events of unknown length

Owner: some events, such as business trips, last from a few days to a week, so a
template may leave the length empty. Chosen by the team:

- The dialog's label is "Length (days)" with the hint "Leave empty if it differs
  from time to time." The Templates page shows "Any length".
- Using such a template doesn't fill in the end date; it has to be chosen, as for an
  event without a template. An end date that is filled in already stays, unless it
  came from the length of a template chosen before.
- Tasks in During that would come after the end are due on the last day, the rule
  that already applies to an event shorter than its template.
- "Save as template" from an event keeps that event's length; clear it under Edit.
- Stored as `length_days` NULL. In a backup `length_days` is `null`
  ([backup-format.md](backup-format.md)); a Bocka older than 0.4.0 refuses such a file.

### Save as template (from an event)

- The event's context menu in the left pane (next to "Delete") and the event
  view's header get **"Save as template"**. It saves: the event's name, its
  length, its tags, its paused tasks, and one task line for each active task
  that is part of the event (newest first, at most 50; more is
  `template_tasks`): the task's title with ` #tag` for each of its tags that
  is not one of the event's tags, the task's phase in the event, and the
  number of days for that phase computed from its due date (Before start − due,
  On the start day 0, During due − start, After due − end − 1; more than 365 is
  saved as 365). A due date that does not fit the phase, or none, gives a line
  with no date.
- The name must be free among event templates (`template_name_taken`); then
  the owner renames the existing template first.
- Success shows "Saved as template." with a link to `/templates`.
- Server function `save_event_as_template(event)` (dialog function).

## Subtasks in templates (TK015)

Owner decisions: both kinds of template hold subtasks; "Save as template" includes
them, the checked ones too, which are open in the new tasks; using a template creates
them; they are edited on the Templates page. Chosen by the team:

- One level, like [subtasks.md](subtasks.md). A subtask line is only a text with
  `#tag` words (the task template text rules), like "Add subtask" in the task's
  dialog: no description, dates, repeat rule or reminder. "Save as template" keeps
  the title and tags of each subtask only.
- Task template: up to 50 subtasks (`template_subtasks`), in order, in the
  "Subtasks" section of its dialog ("Add subtask", ×). The list shows "· N subtasks".
- Event template: a subtask line comes after its task line (`sub\t\t<text>` in
  `save_event_template`; first is `template_subtask`, as is one with days). It gets
  the event's tags like every line, no due date, and no phase row. 50 lines in all,
  subtasks counted. Every task line has "Add subtask"; removing it removes its
  subtasks; a task line left empty drops its subtasks at Save. "Choose tasks" brings
  a chosen task's subtasks along and counts them against the room.
- "Save as template" from an event: each task of the event is followed by its
  subtasks. A subtask that is part of the event is saved only under its parent; one
  whose parent isn't part of the event is a task line of its own.
- Use: parent and subtasks are created in order in one transaction, all or nothing,
  with every task limit. The per-minute `task_rate` is checked once, for the
  task itself; the tasks created count in the window, so the next use within a minute
  may be refused.
- Storage: `task_template_subtasks(template_id, position, text)` and
  `event_template_tasks.subtask`. Backup: [backup-format.md](backup-format.md).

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
  lines (text field, phase select, days field whose label says what it counts
  for the phase, a remove button each, and "Add task"; rows with an empty text
  are left out when saving). **"Choose tasks"** next to "Add task" opens a
  dialog with a filter and the active tasks (subtasks included, newest first), a
  checkbox each; "Add" copies the title and ` #tag` per tag of each chosen task
  into a new line (Before, no days). It is a copy: the task is not changed and
  later changes to it do not reach the template; description, dates, repeat rule
  and subtasks are not copied. The `tasks` field of `save_event_template` sends
  each line as `phase<TAB>days<TAB>text` (the older `days<TAB>text` and a
  line of text only mean Before).
- Server functions: `list_templates()` and `list_task_choices()` (read only), `save_task_template(id?,
  …)`, `save_event_template(id?, …)` (no id: create; with id: replace all
  fields in one transaction; unknown id `template_gone`), `delete_template(id)`.
  All writing functions are dialog functions with the Origin guard and the
  session.

### Listing the task lines (EV002 update)

Owner (2026-12-22): the tasks of an event template are listed on the Templates
page and in the create-event dialog when the template is chosen. Chosen by the team:

- One shared component shows the lines **grouped by phase** in phase order
  (Before, On the start day, During, After; a phase without lines is left out),
  each line as its text with its tags (`TypedText`), the days text of its phase
  ("3 days before", "On the start day", …; nothing for a line without days), and
  its subtask lines indented under it. Texts are text nodes only.
- **Templates page:** under each event template's summary line, the list
  collapsed in a `<details>` with the summary "N tasks" (open by default when
  there are at most 5 top-level lines). A template without lines shows no list.
- **Create-event dialog:** the existing "These tasks will be created:" list uses
  the component and, once a start date is chosen (and for After, an end date),
  shows each line's due date as the create would compute it (the same rule:
  During at most the last day), instead of the days text. It changes when the
  dates change. The list is shown directly under the Template select.
- Nothing new on the server: `list_templates` already returns the lines with
  phase, days and subtasks. The due dates are computed in the browser with the
  shared rule function of `phases.rs`, so dialog and server can't disagree.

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
  days_before, phase default 'before', primary key (template_id, position))`;
  `days_before` holds the line's number of days for its phase, and a
  `start_day` line has 0 or none (a `CHECK`).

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
    "tasks": [ { "text": "Pack #travel", "days_before": 1 },
               { "text": "Swim", "days_before": 2, "phase": "during" } ],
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

## Details

- "Save as template" copies an active rule only and the tags in name order. With only a start date, its offset counts from today.
- "Create task" on the Templates page goes to the All view. Choosing the same template again in the event dialog does not fill the fields again.

### Decisions of the developer (EV002 update)

- Before the end date is chosen, the dialog shows the dates of Before and On
  the start day, During as start + N (the last-day cap needs the end), and the
  days text for After. Dates are shown relative to today, like the task rows.
- With the lines grouped by phase, the During text is "N days after the start"
  (no "During, " in front), and a line without days shows nothing.
- Every group has its phase name, also when all lines are in Before.
