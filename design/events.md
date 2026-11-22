# Events

An event is a special view (EV001), for example a vacation. It has a name, a
start date, an end date, tags, and recurring tasks that are paused while it
lasts. Assumptions and gaps: AS-49, AS-51, GAP-71 in
[known-gaps.md](../known-gaps.md). Views in general are in [views.md](views.md),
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
| Paused tasks | A checklist of the active recurring tasks (title, rule description), none selected by default. At most 50 (`event_pauses`). |

Errors use the existing view and date codes plus `event_tags` (no tag) and
`event_pauses`. Created with a Create button, in the instance lock, counted
against the custom view limits (20 views and events together, 5 per minute;
`view_limit`, `view_rate`).

## The event view

- Shows the active tasks that are part of the event (any of its tags), with
  no date filter, newest first, and the completed-today area with the same
  condition.
- **Warning, no automatic change** (owner decision): a task in the event that
  has no due date, or is due on or after the start date, gets the marker "Due
  after the event starts" (or "No due date") next to its date. Nothing is
  moved.
- Above the list: the event's dates, and the number of paused tasks.
- **Prefill** of the create form: all of the event's tags and the due date
  the day before the start date (owner decision). The owner can change both.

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
- A task can be paused by several events; all their periods are skipped.
- Removing the rule from a task (TK004) keeps the pause rows but they no
  longer have an effect.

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
