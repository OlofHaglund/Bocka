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
4. Contains any control character (Unicode category Cc: includes NUL, newline, tab, DEL) or any format character (category Cf: includes zero-width and bidi override characters such as U+200B, U+202E, U+2066): error `title_chars`. The title is a single line. One exception, see "Joining characters" below.

A title typed with `#word` tokens is split into title and tags before these rules apply to the rest (order of checks in [tags.md](tags.md)). The 200-character limit applies to the text as typed.

### Joining characters

The zero-width joiner (U+200D) and non-joiner (U+200C) hold together emoji such as 👩‍💻 and belong to the spelling of Persian and other languages. They are allowed between two visible characters that are both outside ASCII (`has_hidden_chars`). Anywhere else they are refused like the other format characters, so a word in plain Latin letters can't hide one and look the same as another. The rule is the same for titles, descriptions and the names of views, events and templates. Tags can't hold them, because a tag has only letters, digits, `_` and `-`: a `#word` with one stays plain text in the title. The flags of England, Scotland and Wales are still refused: they are spelled with invisible tag characters, which can hide text.

## Description

Optional text for details (TK005). Plain text, may have several lines. Applied in this order (`tasks::validation`):

1. Normalise line breaks: `\r\n` and `\r` become `\n`.
2. Trim leading and trailing Unicode whitespace. Empty after trimming: no description (stored as `NULL`); this is not an error.
3. More than **2000 characters** (Unicode scalar values, after step 1): error `description_long`.
4. Contains a control character (Cc) other than newline (`\n`) and tab, or any format character (Cf) except joining characters (above): error `description_chars`.

It is stored as typed (the Markdown source) and edited as plain text in a `<textarea>` (set as the element's content or property, never as an attribute). When it is **not being edited** it is shown rendered as Markdown (TK005, below). It is **not** part of the task list payload (rows do not show it); only the detail view loads it. It is never logged (length only).

### Markdown (TK005)

The owner writes the description in Markdown and sees it rendered when it is not being edited (owner decision). Everything else in this section was chosen by the team.

- **Parser:** `pulldown-cmark` (CommonMark, pure Rust, compiled for both targets), in a module `src/pages/markdown.rs` (or `src/tasks/markdown.rs` if the server needs it). Extensions on: strikethrough, task-list markers (shown as disabled checkboxes, not clickable), tables. Off: footnotes, math, heading attributes, smart punctuation, metadata blocks.
- **Testable in two steps:** a pure function (no Leptos, both targets) turns the source into a small typed tree (`enum MdNode { Element { tag: MdTag, children }, Text(String), Link { href, children }, ... }` with `MdTag` a closed enum of the allowed elements), and a component turns that tree into Leptos elements. The rules below are applied in the first step, so they are unit-tested without a browser.
- **No HTML from text, ever:** the parser's events are turned into **Leptos elements built in code** (`<p>`, `<h1>`–`<h6>` shown as `<h3>`–`<h6>` so they stay below the dialog title, `<em>`, `<strong>`, `<del>`, `<code>`, `<pre><code>`, `<blockquote>`, `<ul>`, `<ol start>` (start as a number), `<li>`, `<hr>`, `<br>`, `<table>`/`<thead>`/`<tbody>`/`<tr>`/`<th>`/`<td>`, `<a>`), and every piece of text becomes a text node. `inner_html` is never used. **Raw HTML** in the source (`Html`/`InlineHtml` events) is shown as literal text.
- **Links:** only `http:`, `https:` and `mailto:` URLs (scheme checked case-insensitively after trimming, on the parser's destination) become links, with `target="_blank"` and `rel="noopener noreferrer nofollow"` and `referrerpolicy="no-referrer"`. Any other destination (`javascript:`, `data:`, `vbscript:`, relative, empty) is rendered as its link text only, no element. Autolinks (`<https://…>`) follow the same rule; bare URLs in text are not turned into links. The link URL is the only user-written text placed in an attribute (the `href`), a deliberate exception to "Showing user-written text" in [conventions.md](conventions.md), limited to those schemes; the link title attribute is dropped.
- **Images** are not loaded: `![alt](url)` is shown as its alt text (with the link rule above if the URL is allowed). The CSP (`img-src 'self' data:`) is the second layer.
- **Limits:** the source is at most 2000 characters, so nesting is bounded; the renderer caps nesting at 20 levels (deeper content is shown flat as text) so a crafted list cannot overflow the browser stack.
- **Where it is shown:** only in the task detail dialog. With a description, the dialog shows the rendered block (class `description-rendered`) and an **Edit** button (`aria-label="Edit description"`). Clicking Edit (the keyboard path), or clicking the rendered block outside a link (a mouse shortcut; the block itself is not focusable), switches to the `<textarea>` with the caret at the end. Leaving the text area saves (auto-save, unchanged) and shows the rendered result of the **saved** value; a failed save stays in edit mode with the error. With no description the empty `<textarea>` is shown, as before (placeholder "Description (Markdown)").
- **Styling:** in `style/main.css` only (no inline styles); long words and URLs wrap (`overflow-wrap: anywhere`), code blocks scroll horizontally, tables scroll inside the dialog.
- **Backup, templates:** unchanged; the source text is what is stored, exported and copied into templates.

## Dates (due date, start date)

Both are optional. A date is a calendar day without a time or zone. Applied per field, due date first, then start date (`tasks::validation`):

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
- **Order inside:** `guard()` (Origin), session via `session::authenticate` (none: write nothing and return the unauthenticated result), validation, then the change, all of it or nothing. No such task: `task_gone`, the same for malformed and unknown handles.
- **Dates are saved together** in `update_task_dates(task, due_date, start_date)`: both texts are sent and validated by the rules above (so a start date after the due date is `date_order` whatever the stored values are), and both are written. Empty text clears a date.
- **Validation** is the same as at creation (title, tags, dates, description). Invalid input writes nothing.
- **Concurrent edits:** the last write wins, per field group. There is no version check and no warning: one owner rarely edits the same task on two devices at the same time (owner decision, 2026-12-20). Each function is one change, so a reader never sees half of a change.
- **Result:** these functions return the saved values (so the form shows the trimmed or normalised value) or an error code. They do not redirect; the page stays where it is (conventions, "Auto-save").
- **Not limited by a rate limit** ([conventions.md](conventions.md) "State changes that can be repeated"): each call changes one row and adds no rows. Tag creation has its own limit ([tags.md](tags.md)).
- Editing does not count against any task limit (it creates no task).

## Delaying (TK011)

The context menu of an active task ([deleting.md](deleting.md)) has **"Delay to tomorrow"** and **"Delay to…"**. The second opens a dialog with the month calendar; choosing a day delays the task at once. The rest was chosen by the team.

- Server function `delay_task(task, to)` (dialog function; Origin guard, session, instance lock). `to` is a date, or the word `tomorrow`, which the server counts in the owner's zone. It returns the new due date.
- The new day must be after today **and** after the current due date, otherwise `delay_date`. "Delay to tomorrow" is left out of the menu for a task due tomorrow or later, and the calendar disables the days that are not allowed.
- The **start date** moves by the same number of days. A task without a due date gets one and keeps its start date; a start after the new day is `date_order`.
- A **repeating task**: only this occurrence moves. The rule and its anchor are unchanged (unlike editing the date in the detail view, which starts the rule afresh), so after the next check it goes on as planned.
- A reminder fires again on the new day. Tags, event phases and subtasks are not changed. A checked task is `delay_done`.
- Afterwards a banner says "Delayed to <date>." for 10 seconds with "Open task", because the task often leaves the view. There is no Undo.

## Completion

`completed_at` is null for an active task and the moment of checking for a completed one. Checking sets it to the time of the server; checking an already completed task keeps the original value. Unchecking sets it back to null. The rules for the checkbox are in [TK003](../user-stories/TK003-Check-Tasks.md); which completed tasks are shown is in [views.md](views.md). A parent with open subtasks is checked only after "Are all subtasks done?" (TK009, [subtasks.md](subtasks.md) "Checking"; otherwise `subtask_open`).

## Limits (per instance)

- At most **500 active tasks** (`completed_at is null`). Creating the 501st active task, or unchecking a task when 500 are active, fails with `task_limit`. Nothing is written and no task is removed.
- At most **2000 tasks in total**, active and completed. Creating beyond it fails with `task_total`. This bounds storage because completed tasks stay stored after they leave the completed area, until they are removed after a month (TK016). Deleting tasks (TK007) frees room.
- Checks run in this order inside the `instance` lock (conventions): `task_total`, then `task_limit`, then `task_rate`.

## Identifying a task from the browser

See "Identifying a record from the browser" in [conventions.md](conventions.md). The task's handle is `public_id`.

## Storage

Table `tasks(id bigint identity pk, title text not null check (char_length(title) between 1 and 200), description text check (char_length(description) <= 2000), created_at timestamptz not null default now(), updated_at timestamptz not null default now(), public_id uuid not null default gen_random_uuid(), due_date date, start_date date, completed_at timestamptz)`.

- `UNIQUE INDEX tasks_public_id_idx ON tasks (public_id)`.
- Checks: `due_date between '2000-01-01' and '2100-12-31'`, the same for `start_date`, and `start_date <= due_date` when both are set (second layer behind the application rules).
- Index `(created_at desc, id desc)` serves every list query (at most 2000 rows).
- `parent_id bigint null references tasks(id) on delete cascade` (TK009): the parent of a subtask, with an index; the rules (one level, not its own parent, 50 per parent, no repeat rule on a subtask) are in [subtasks.md](subtasks.md), with a check constraint and triggers as the second layer.
- There is no owner column and no owner filter; the tag and view tables are in [tags.md](tags.md) and [views.md](views.md).

## Old completed tasks (TK016)

Owner decisions (2026-12-20): completed tasks are kept **one month** and then removed,
that is everything the list of completed tasks doesn't show; the setting is **One
month** (default) or **Never remove**; the list is reached from the settings. Chosen by
the team:

- "A month" is the calendar month before now (`interval '1 month'`), on the server's
  clock. The list in the settings ("Completed tasks" section) shows exactly the tasks
  that are not removed yet, newest first, at most 500, with the day of checking; with
  Never it shows all. Each row has **Uncheck** (the checkbox rules, `reopen_task`) and
  **Delete** (TK007 with Undo). Opening the detail dialog from there is not offered.
- Removal has no undo. A task goes with its subtasks. It stays while any subtask is
  open or checked within the month, and while its repeat rule is active; a subtask
  stays with its parent. Tags left unused are removed (tags.md).
- It runs on server start and then hourly, in batches of 200 under the instance lock.
- After the upgrade to 0.4.0 the first removal waits 24 hours (`instance.cleanup_after`),
  and so does switching from Never back to One month, so the owner can download a
  backup or change the setting. A new instance has nothing old.
- The setting is in the settings record (`Settings::keep_completed`) and not in the backup: a restore keeps
  the setting of the instance it is restored into, and old completed tasks in the file
  are removed at the first run a day later. The wait (since 0.5.0) is there because
  everyone moves from 0.4.0 with a backup, and the new instance doesn't know about a
  "Never remove" of the old one.
- The list follows the rule, not what is stored: during the 24-hour wait, tasks older
  than a month are still stored but not listed, and old completed subtasks kept by
  their parent are not listed either. The month is counted in UTC; the day shown
  is the owner's.
- Server functions: `list_completed` (read-only), `set_keep_completed` (`keep_invalid`),
  `reopen_task`; Origin guard and session as usual.

## Order

The owner can change the order of the tasks (TK017). Chosen by the team:

- **One order for all lists.** A task has one place, not one per view: moved up in Today, it is also further up in All.
- **`position`** is a place on the scale of the times of creation and counts instead of `created_at`. A task that was never moved has none. So new tasks still come on top.
- `move_task(task, other, newer)` puts a task right next to another one, halfway to the next. Where there is no room, the tasks after it move by a millisecond each. A task moved to the top gets the time of the move.
- **Views** show the highest place first, the subtasks of a parent the lowest first. So the page translates "above" to newer or older. A subtask has one place for both.
- Only within one list: the rows of a view, one phase section of an event, or the subtasks of one parent.
- Not affected: completed tasks, which are sorted by when they were checked, and the lists of tasks to choose from in dialogs.
- **Sync:** the place is a field of its own, `place`. A move next to a task that was deleted meanwhile is dropped without a message.
- Saving an event as a template takes the order of the view.
