# Backup Format

The JSON file made by Backup (APP001) and read by Restore (APP002). The owner
asked for a common format (JSON) with a structure that stays stable across
versions of the app.

## Stability rules

1. The file always has `"format": "bocka-backup"` and an integer
   `"version"`. This document describes **version 1**.
2. Within a version, fields are only **added**, never renamed, removed or
   given a new meaning. New fields are optional; a reader treats a missing
   field as its default (`null` or empty list).
3. A reader **ignores unknown fields** (a newer app's additions), but refuses
   a file whose `version` is higher than it knows (`backup_version`).
4. A change that cannot follow rule 2 creates a new version. The app keeps a
   reader for every older version and converts it to the current one, so
   every backup ever made can be restored.
5. Values use plain, portable forms: dates `YYYY-MM-DD`, instants RFC 3339 in
   UTC (`2026-11-14T18:00:00Z`), times `HH:MM`, enums as fixed lower-case
   words, ids as UUID strings.
6. Records refer to each other by `id` (the record's public UUID), never by
   database ids. Restore keeps these ids, so links such as
   `/?view=tag:<uuid>` keep working.

## Version 1

```json
{
  "format": "bocka-backup",
  "version": 1,
  "exported_at": "2026-11-14T18:00:00Z",
  "app_version": "0.1.0",
  "time_zone": "Europe/Stockholm",
  "tags": [
    { "id": "uuid", "name": "Work", "created_at": "…" }
  ],
  "tasks": [
    {
      "id": "uuid",
      "title": "Take out the trash",
      "description": null,
      "due_date": "2026-11-16",
      "start_date": null,
      "remind_at": "07:00",
      "created_at": "…",
      "completed_at": null,
      "last_completed_at": null,
      "tags": ["tag uuid"],
      "recurrence": {
        "kind": "weekly", "n": null, "unit": null, "weekday": 1,
        "month": null, "day": null, "anchor": "2026-11-16",
        "active": true, "prev_due_date": null, "prev_start_date": null
      }
    },
    {
      "id": "uuid", "title": "Buy bags", "…": "…",
      "recurrence": null, "parent": "task uuid"
    }
  ],
  "views": [
    {
      "id": "uuid", "name": "Work this week", "match_mode": "all",
      "start_from": null, "start_to": null, "due_from": null, "due_to": null,
      "window_basis": "due", "window_days": 7, "tags": ["tag uuid"],
      "created_at": "…"
    }
  ],
  "events": [
    {
      "id": "uuid", "name": "Vacation", "start_date": "2026-12-20",
      "end_date": "2027-01-02", "tags": ["tag uuid"],
      "pauses": ["task uuid"],
      "phases": [{ "task": "task uuid", "phase": "during" }],
      "created_at": "…"
    }
  ]
}
```

An event's `phases` (EV001 phases, [events.md](events.md) "Phases") is an
optional list added within version 1: the tasks whose phase in the event is not
`before`, each with `task` (a task of the file, `backup_refs` otherwise; listed
once) and `phase` (`start_day`, `during` or `after`; `before` is accepted and
means no row; another word is `backup_values`). The export leaves it out when
empty; a file without it restores every task as `before`. Whether the task is
part of the event is not checked (such a row has no effect, as in the app).

`task_templates` and `event_templates` (TK008, EV002, [templates.md](templates.md))
are optional lists added within version 1: a file without them restores with no
templates, and the export leaves a list out when it is empty. A task template's
`recurrence` is a rule without `anchor` and history; its weekly days are only in
`weekdays` (an empty list for other kinds). An event template's `pauses` lists only
tasks that still have an active rule; `tasks` keeps the order of the lines and
`days_before` is `null` for a line without a due date. A line's optional `phase`
(EV001 phases: `before`, `start_day`, `during`, `after`; missing means `before`,
another word is `backup_values`) says what `days_before` counts: days before the
start, 0 on the start day (or `null`), days after the start (less than
`length_days`), days after the end (0 = the day after the end); a number out of
range for the phase is `template_offset`. The export leaves `phase` out for
`before`.

An event template's `length_days` is `null` (or missing) when the length differs from
time to time (EV002, [templates.md](templates.md) "Events of unknown length"); it was
required before 0.4.0, so an older app refuses a file with such a template.

Subtasks in templates (TK015): a task template's optional `subtasks` is a list of texts
(the template text rules, at most 50, `template_subtasks`); an event template line's
optional `subtask: true` makes it a subtask of the line before it, with no
`days_before` and no `phase` other than `before`, and not first (`template_subtask`).
The export leaves both out when there are none. An older app ignores them, so the
subtasks are lost when such a file is restored there.

A task's `parent` (TK009, [subtasks.md](subtasks.md)) is an optional field added
within version 1: the id of the task's parent when it is a subtask. The export
leaves it out for a task without a parent; a file without it restores every
task as a task of its own. The parent may come before or after the subtask in
the file. The subtask rules are checked by the app's own rule functions on the
whole file, in file order, with the position of the subtask: the parent must be
a task of the file (`backup_refs`, also for a malformed id), not the task itself
(`subtask_self`), not a subtask itself (`subtask_depth`, which also refuses every
cycle), the subtask must have no subtasks of its own (`subtask_depth`) and no
`recurrence` (`subtask_recur`), and a parent has at most 50 subtasks (the 51st is
`subtask_limit`).

A task's `actions` (TK012, [actions.md](actions.md)) is an optional list added within
version 1, in order; the export leaves it out when it is empty.
So is its `timer_minutes` (TK013, [timer.md](timer.md)), a number from 1 to 1440. Whether
a timer runs is not in the file. `title_before` (TK014) is an optional title.

A task's `position` (TK017, [task-model.md](task-model.md) "Order") is an optional instant added
within version 1: its place in the lists, when the owner moved it. It is checked like
`pinned_at`. An older app ignores it and sorts by `created_at`.

The `pinned_at` of a tag, view or event (VL004, [views.md](views.md) "Pinning") is
an optional instant added within version 1: when it was pinned. The export leaves
it out for one that is not pinned; a file without it restores nothing as pinned. It
may not be more than a day in the future (`backup_values`).

`recurrence` is `null` for a task without a rule. A weekly rule on several
weekdays also has `"weekdays": [1, 3, 5]` (ascending, 1 Monday to 7 Sunday), and
`weekday` is its first day, so an app that doesn't know the list restores that
day. A missing or empty list means `weekday` only. `"until": "2027-06-30"` is an optional
last day added within version 1; it is left out for a rule that repeats forever (an
older app restores the rule as forever). `"unpaused_due_date"` and `"moved_due_date"`
(both or neither, optional, added within version 1) are the dates of a task that an
event moved ([events.md](events.md) "Pausing"). `app_version` is
informational only. The top-level `time_zone` is informational (restore
keeps the instance's zone).

## Validation on restore

All rules of the app apply to every record, as if it were created through the
UI: title, description, dates and their range and order, recurrence
(including `anchor` within the date range), reminder time, tag names (sub
tags with `/` included, TA003) and case uniqueness, view and event names and their uniqueness, view conditions,
event period, the limits (2000 tasks, 500 active, 100 tags counting the missing
parents of sub tags that the restore creates (TA003), 10 tags per task
or view, 20 views, 100 events), and the template
rules of the template dialogs (text, offsets 0–365, length 1–366 or none, at most 50 task
lines, event template names unique ignoring case, 100 task templates and 20 event
templates; codes `template_*`). Also:

- `format` must be `bocka-backup` (`backup_format`); `version` 1
  (`backup_version`); the file must be valid UTF-8 JSON with an object at the
  top (`backup_json`).
- Every `id` is a UUID and unique within its list (`backup_ids`); every
  reference (`tags`, `pauses`, `parent`) names a record in the file (`backup_refs`);
  pauses of event templates name tasks with an active rule. An event's pause of a
  task without one, or of a completed task, is dropped: version 0.2.0 exported those, the app now leaves them out.
- Instants are RFC 3339, not before 1970 in UTC; `completed_at`, `created_at` and `position` may not be in the
  future by more than a day (`backup_values`).
- A field with the wrong JSON type, or an unknown enum word: `backup_values`.
- The redirect carries only the error code (conventions). The server log
  records the list, position and rule (for example `tasks[17] title_long`),
  never the content of a field.

## Details

- Times are UTC (RFC 3339) with up to six decimals, so they come back exactly.
- A task listed twice in a tag or pause list counts once; twice in an event's `phases` is `backup_values`. An ended rule on an active task, or a tag name that is taken in another case, is also `backup_values`.
- Missing parents of a sub tag get the spelling of the sub tag.
- Pauses that no longer apply (the task is finished or does not repeat) are left out without an error.
