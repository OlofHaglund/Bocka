# Task Model

What a task is. Applies to every story that creates, shows or changes tasks.
How a task row looks is in [TK002-task.md](TK002-task.md). Which tasks a view shows is in [views.md](views.md). Tags are in [tags.md](tags.md).

## Fields

A task has a title, an optional description, an optional due date, an optional start date, tags (see [tags.md](tags.md)), and a completion time (set while the task is checked). There is one owner, so tasks have no owner field (conventions, "Single owner").

## Title

Applied in this order (`tasks::validation`):

1. Trim leading and trailing Unicode whitespace (`char::is_whitespace`). Inner whitespace is kept as typed.
2. Empty after trimming: error `title_empty`.
3. More than **200 characters** (Unicode scalar values, `chars().count()`, not bytes or graphemes): error `title_long`.
4. Contains any control character (Unicode category Cc: includes NUL, newline, tab, DEL) or any format character (category Cf: includes zero-width and bidi override characters such as U+200B, U+202E, U+2066): error `title_chars`. The title is a single line.

A title typed with `#word` tokens is split into title and tags before these rules apply to the rest (order of checks in [tags.md](tags.md)). The 200-character limit applies to the text as typed.

## Description

Optional text for details (TK005). Plain text, may have several lines. Applied in this order (`tasks::validation`):

1. Normalise line breaks: `\r\n` and `\r` become `\n`.
2. Trim leading and trailing Unicode whitespace. Empty after trimming: no description (stored as `NULL`); this is not an error.
3. More than **2000 characters** (Unicode scalar values, after step 1): error `description_long`.
4. Contains a control character (Cc) other than newline (`\n`) and tab, or any format character (Cf): error `description_chars` (NUL is a Cc character, which Postgres cannot store).

It is stored as typed and shown only as text: in a `<textarea>` (set as the element's content or property, never as an attribute) and, if ever shown read-only, in an element with `white-space: pre-wrap`. No Markdown, no HTML, no automatic links. It is **not** part of the task list payload (rows do not show it); only the detail view loads it. It is never logged (length only).

## Dates (due date, start date)

Both are optional. A date is a calendar day without a time or zone (Postgres `date`). Applied per field, due date first, then start date (`tasks::validation`):

1. Trim ASCII whitespace. Empty (or the field is missing): no date.
2. The text must be exactly `YYYY-MM-DD`: four, two and two ASCII digits (`0-9` only, not other Unicode digits) separated by `-`, and a real calendar day (`2026-02-30` is not). Otherwise `date_invalid`.
3. The date must be between **2000-01-01 and 2100-12-31** inclusive. Otherwise `date_range`.
4. If both dates are given, the start date must not be after the due date. Otherwise `date_order`.

Past dates are allowed (a past due date is simply overdue). The text typed is never stored, echoed or logged: the stored `date` is formatted again on output (`YYYY-MM-DD`).

### Showing dates

Dates are shown as `YYYY-MM-DD`, without the year (`MM-DD`) when it is the current year. This applies to the task rows and the date fields, which use the app's own calendar because native date inputs follow the browser's locale.

## Editing a task (TK004, TK005, TA001)

All fields can be edited on active and on completed tasks: title (with tags), description, due date, start date, tags, and the completion state. Rules for every edit function:

- **One function per field group**, each changing only its own columns: `update_task_title`, `update_task_description`, `update_task_dates`, `add_task_tag`, `remove_task_tag`; the completion state keeps using `set_task_completed`. None of them touches `completed_at`, `created_at` or `public_id`, so an edit never moves a task into or out of the completed-today area. `get_task_detail(task)` (read-only) returns the task's fields, description and tags.
- **Order inside:** `guard()` (Origin), session via `session::authenticate` (none: write nothing and return the unauthenticated result), validation, then one statement `UPDATE tasks SET ... , updated_at = clock_timestamp() WHERE public_id = $1` (tags: the link statements inside the `instance`-locked transaction, with the task looked up the same way). No row: `task_gone`, the same for malformed and unknown handles.
- **Dates are saved together** in `update_task_dates(task, due_date, start_date)`: both texts are sent and validated by the rules above (so a start date after the due date is `date_order` whatever the stored values are), and both are written. Empty text clears a date.
- **Validation** is the same as at creation (title, tags, dates, description), including the check constraints in the database as the second layer. Invalid input writes nothing.
- **Concurrent edits:** the last write wins, per field group. There is no version check (GAP-55). Each function is one atomic statement or one transaction, so a reader never sees half of a change.
- **Result:** these functions return the saved values (so the form shows the trimmed or normalised value) or an error code. They do not redirect; the page stays where it is (conventions, "Auto-save").
- **Not limited by a rate limit** (GAP-56): each call changes one row and adds no rows. Tag creation has its own limit ([tags.md](tags.md)).
- Editing does not count against any task limit (it creates no task).

## Completion

`completed_at` is null for an active task and the moment of checking for a completed one. Checking sets it to the database clock; checking an already completed task keeps the original value. Unchecking sets it back to null. The rules for the checkbox are in [TK003](../user-stories/TK003-Check-Tasks.md); which completed tasks are shown is in [views.md](views.md).

## Limits (per instance)

- At most **500 active tasks** (`completed_at is null`). Creating the 501st active task, or unchecking a task when 500 are active, fails with `task_limit`. Nothing is written and no task is removed.
- At most **2000 tasks in total**, active and completed. Creating beyond it fails with `task_total`. This bounds storage because completed tasks stay in the database after they leave the completed area. Deleting tasks (TK007) frees room.
- Checks run in this order inside the `instance` lock (conventions): `task_total`, then `task_limit`, then `task_rate`.

## Identifying a task from the browser

See "Identifying a record from the browser" in [conventions.md](conventions.md). The task's handle is `public_id`.

## Storage

Table `tasks(id bigint identity pk, title text not null check (char_length(title) between 1 and 200), description text check (char_length(description) <= 2000), created_at timestamptz not null default now(), updated_at timestamptz not null default now(), public_id uuid not null default gen_random_uuid(), due_date date, start_date date, completed_at timestamptz)`.

- `UNIQUE INDEX tasks_public_id_idx ON tasks (public_id)`.
- Checks: `due_date between '2000-01-01' and '2100-12-31'`, the same for `start_date`, and `start_date <= due_date` when both are set (second layer behind the application rules).
- Index `(created_at desc, id desc)` serves every list query (at most 2000 rows).
- There is no owner column and no owner filter; the tag and view tables are in [tags.md](tags.md) and [views.md](views.md).
