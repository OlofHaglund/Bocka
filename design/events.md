# Events

An event is a special view (EV001), for example a vacation. It has a name, a
start date, an end date, tags, and recurring tasks that are paused while it
lasts. Views in general are in [views.md](views.md),
recurrence in [recurrence.md](recurrence.md).

## Where it appears

- The left pane gets a **"Create new Event"** button below "Create new View"
  (owner decision). It opens a dialog like the create-view dialog.
- Events are listed in the pane's **Views** list together with custom views
  (owner decision), after the default views, in creation order. An event's
  entry shows its name and its dates (`MM-DD – MM-DD`, with the year when it
  is not the current year).
- URL: `/?view=event:<uuid>` with a random handle, parsed like `custom:`
  (views.md). Unknown or malformed handles show Today.

## Fields (create dialog)

| Field | Rule |
|---|---|
| Name | Required, same rules as a view name (1–50 characters, no Cc/Cf); unique together with the custom view names, ignoring case (`view_name_taken`). |
| Start date, end date | Required, `YYYY-MM-DD` in the task date range; the start is not after the end (`date_order`). |
| Tags | 1 to 10 existing tags (chosen like in the create-view dialog). A task is **part of the event** when it has at least one of them. |
| Paused tasks | A checklist of the active recurring tasks (title, rule description), none selected by default. All of them can be paused: there is no limit but the 500 active tasks (owner decision, 2026-12-20). A button above the list selects all of them, or none when all are selected. |

Errors use the existing view and date codes plus `event_tags` (no tag). Created with a Create button, in the instance lock. At most
**100 events** (`event_limit`; owner decision, 2026-12-20: not counted with the
custom views), and 5 views and events together per minute (`view_rate`).

## The event view

- Shows the active tasks that are part of the event (any of its tags), with
  no date filter, newest first, in four phase sections (see "Phases"), and the
  completed-today area with the same condition.
- **Warning, no automatic change** (owner decision): a task whose due date
  does not fit its phase gets a marker next to its date (see "Phases").
  Nothing is moved.
- Above the list: the event's dates, and the number of paused tasks.
- **Prefill** of the create form: all of the event's tags and the due date
  the day before the start date (owner decision). The owner can change both.

## Phases (EV001 update)

The owner wants to say which tasks are done **before** the event, **on the
day it starts**, **during** it and **after** it, as an **explicit field** on
the task (owner decision). Everything else in this section was chosen by the
team.

- **Values:** `before` (the default), `start_day`, `during`, `after`. Shown as
  "Before", "On the start day", "During", "After".
- **Per event:** a task is part of an event through its tags, and may be part
  of several events, so the phase is stored **per task and event**:
  `event_task_phases(event_id references events on delete cascade, task_id
  references tasks on delete cascade, phase text not null check (phase in
  ('start_day','during','after')), primary key (event_id, task_id))`. No row
  means `before` (so existing tasks need no migration of data, and a row is
  deleted when the phase is set back to `before`). A row whose task is no
  longer part of the event (a tag was removed) is kept but has no effect; it
  comes back into effect if the tag is added again.
- **The event view** shows **four sections** in phase order, each with a
  heading ("Before", "On the start day", "During", "After") and its tasks
  (newest first); an empty section shows its heading with "No tasks." The
  completed-today area stays one list below. The 500-row cap applies to the
  whole view.
- **Due-date marker** (replaces the single "Due after the event starts"
  marker; still a warning, nothing is moved): a task whose due date does not
  fit its phase gets "Due date outside this phase", one with no due date gets
  "No due date". Fits: `before` due < start; `start_day` due = start; `during`
  start ≤ due ≤ end; `after` due > end.
- **Setting the phase:**
  - In the task detail dialog (TK004): for each event the task is part of, a
    select "Phase in <event name>" (the event name as a text node in the
    label) with the four values. It saves when changed (auto-save) through
    `set_task_event_phase(task, event, phase)` (dialog function, Origin guard,
    session; unknown or malformed task handle `task_gone`, event handle
    `event_gone`, a task that is not part of the event `event_not_member`,
    another value `event_phase`). `get_task_detail` returns the task's events
    with their phase.
  - In the event view: each section has its own **"Add task"** entry that
    opens the create form with the phase chosen. The create form in an event
    view gets a **Phase** select (default Before). The prefill of the due date
    follows the phase: `before` the day before the start (as today),
    `start_day` the start, `during` the start, `after` the day after the end;
    changing the select changes the prefilled due date unless the owner has
    already changed the date. `create_task` gets an optional `event` and
    `phase`: with them (and only when the new task is part of that event) the
    phase row is written in the same transaction; otherwise they are ignored.
- **Event templates** (EV002): a task line gets a **phase** next to its
  number of days: `before` N days before the start (as today; N 0–365),
  `start_day` (no number; due on the start), `during` N days after the start
  (0 to length − 1; `template_offset` otherwise), `after` N days after the end
  (0–365, 0 = the day after the end). Used for an event that is
  shorter than the template, a `during` task is due at the latest on the last
  day. Using the template writes the phase rows for the created tasks. **Save as template** from an event takes each
  task's phase and computes N from its due date for that phase (a due date
  that does not fit the phase, or none, gives a line with no date).
  Stored as `event_template_tasks.phase` (new column, default `before`, same
  check) in a new migration.
- **Undo of a task deletion** (TK007) restores the task's phase rows of
  events that still exist.
- **Backup** (format version 1, optional fields): an event gets an optional
  `phases` list `[{"task": "<task uuid>", "phase": "during"}]` (left out when
  empty; each task must be in the file, `backup_refs` otherwise); an event
  template task line gets an optional `phase` (missing means `before`).

## Repeating tasks in an event view (EV006)

Owner (2026-12-22): a repeating task checked in an event moves on to its next
date; when that date is after its phase it is not shown again among the event's
active tasks with "Due date outside this phase". If the next date still fits
(a daily task during the event), it stays. Chosen by the team:

- **Rule**, in the event view's active list only: a task is left out when it
  has an active repeat rule, `last_completed_at` is after the event's
  `created_at`, and its due date is **after** the end of its phase: Before
  after start − 1, On the start day after the start, During after the end.
  After never leaves out a task. A due date before its phase, no due date, or
  a task that was not checked since the event was created keeps the marker.
- Computed at every read from the current dates (no column), so unchecking or
  Undo, which restores the dates, shows the task again. Per event: in another
  event the task follows that event's phase.
- The task is still listed under the tasks completed today of the event view,
  as before, and everywhere else (Today, All, tag views) as before.

## Moving between phases (EV007)

Owner (2026-12-22): move a task between the phase sections of an event view by
dragging, or from its context menu. Chosen by the team:

- **Dragging** uses TK010's drag (the grip, a long press on touch). While a
  task (not a subtask) is dragged in an event view, the **other** phase
  sections are drop targets (`drop-target` class, the whole section outside
  the task rows); a task row stays the subtask target of TK010. Dropping on a
  section calls `set_task_event_phase(task, event, phase)` for the event of the
  view only. A subtask follows its parent and cannot be dragged to a section.
- **Context menu** of a task in an event view (not in other views, not for a
  subtask): "Move to Before", "Move to On the start day", "Move to During",
  "Move to After", without its current phase.
- After a move: the task is shown in its new section, and the banner
  "Moved to <phase>." with **Undo** (10 seconds) sets the old phase back. The
  due date is not changed; the marker shows when it doesn't fit.
- Errors use the existing codes and texts of `set_task_event_phase`
  (`task_gone`, `event_gone`, `event_not_member`, `event_phase`). No new
  server function.

## Pausing

- An event pauses each selected recurring task for the days from its start
  to its end date (both included).
- Pausing means skipping: no occurrence of the task falls inside the period
  ([recurrence.md](recurrence.md), check step 2). The task resumes by itself
  after the end, with the first occurrence after the end date (owner: "paused
  tasks are resumed when the event ends").
- When the event is created, a selected task whose current due date is
  already inside the period is moved to its first occurrence after the end
  (for `after_done`: the day after the end), in the same transaction. Its
  start date keeps its distance. Nothing else is changed.
- **Moving back** (owner decision, EV003). A task remembers the due date it would
  have without pauses (`task_recurrence.unpaused_due_date`) and the date it was moved
  to (`moved_due_date`); written when an event moves it and when a check skips a
  period. When an event's period or paused tasks change, or the event is deleted, the
  tasks concerned are placed again:
  - back on the remembered date, or, when that day has passed, on the first date of
    the rule from today on (`after_done`: today), so a task never comes back overdue;
  - still skipping every period that pauses the task now, and never to a later date
    than it has, unless that date is paused;
  - only while the task is still due on the date it was moved to. A date the owner
    changed, a delay, a new rule or a later check wins: the task stays;
  - a task that was not moved only moves if it is due inside the period of the event
    that is being saved.
  Undoing a check gives the old dates back but not the remembered date.
- A task can be paused by several events; all their periods are skipped.
- Removing the rule from a task (TK004) keeps the pause rows but they no
  longer have an effect.

## Editing an event

EV003. "Edit" in the context menu of an event opens the create dialog with the heading "Edit Event", the stored values and a Save button; the Template select is hidden. No auto-save.

- `get_event(event)` (read-only) returns the name, dates, tags and the active recurring tasks it pauses. Save is disabled until it has loaded.
- `update_event(event, …)` takes the fields of `create_event` except the template, with the same rules and error codes but not the limits on creating. The link, pin, creation time and task phases stay. The phase of a task that no longer has one of the event's tags is kept without effect, as when the task loses the tag.
- Due dates of tasks that are not paused do not change when the event moves; the marker shows the ones that no longer fit. Tasks made from a template are not made again.
- Tags that nothing uses any more are deleted. Anything that is not an event is `view_gone`.

## Old events

EV004 (owner): an old event where all tasks are done is hidden from the pane by
itself. It is worked out with every list, nothing is stored or changed, so an event
comes back when one of its tasks is open again. The rules below were chosen by the
team.

- **Old:** the last day is before today, in the owner's zone.
- **All tasks done:** no active task is part of the event (its tags and their sub
  tags). An event without tasks counts as done. Two kinds of active tasks don't count:
  - repeating tasks with an active rule, which are never done for good;
  - tasks that are also part of an event that isn't over, so the trip of last year
    stays hidden when a new trip uses the same tag.
- **A pinned event stays** under "Pinned Views" until it is unpinned.
- The event that is being shown stays in the pane, so checking its last task doesn't
  make it disappear at once. Its link keeps working when it is hidden.
- Hidden events keep their name, count towards the limit and are in the backup.

## Storage

- `events(id bigint identity pk, public_id uuid unique default
  gen_random_uuid(), name text, name_key text, start_date date not null,
  end_date date not null, created_at timestamptz not null default now())`
  with the name and date `CHECK`s and `start_date <= end_date`.
- `event_tags(event_id references events on delete cascade, tag_id
  references tags deferrable initially deferred, primary key (event_id,
  tag_id))`, like `view_tags`, so a tag used by an event is not deleted by
  the orphan cleanup (tags.md).
- `event_pauses(event_id references events on delete cascade, task_id
  references tasks on delete cascade, primary key (event_id, task_id))`.
- Name uniqueness with custom views: one `view_names(name_key)` unique table,
  or a check inside the instance lock against both tables (the lock makes it
  exact).

## Server functions

- `create_event(name, start_date, end_date, tags, pauses)` (dialog function,
  Origin guard, session, instance lock; `tags` and `pauses` are lists of
  handles; an unknown or non-recurring task handle in `pauses` is `task_gone`
  and nothing is written).
- `list_recurring_tasks()` (read only) for the checklist.
- The event view is `list_tasks(view = "event:<uuid>")`; the pane data gains
  the events.

## Details

- A task can be paused only if it is active and its rule has not ended; otherwise `task_gone`. A paused task with no date after the event (past 2100-12-31) stays as it is and is logged.
- The prefilled due date is left out when the day before the start is before 2000-01-01.
- The header shows the name, the dates and "N tasks paused". The markers show in the active list only.
- A phase row has no effect while the task is not part of the event, so undo and restore write it without checking. The create form keeps the chosen phase after a create and resets it when the view changes.

### Decisions of the developer (EV006, EV007)

Chosen by the team while building:

- EV006 is a condition of the event view itself, so the 500-row cap counts the
  tasks that are shown. The open subtasks of a hidden repeating parent are not
  hidden; they show "in: <parent>".
- EV007: the menu passes the task's current phase, which Undo sets back. The
  banner names the phase as shown ("Moved to On the start day."). A drop
  between rows inside a section counts as a drop on the section.
