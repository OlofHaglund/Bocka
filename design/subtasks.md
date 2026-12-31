# Subtasks

Subtasks (TK009) and connecting a task to another by dragging (TK010).
Owner decisions: **one level** (a subtask has no subtasks of its own);
subtasks are shown **indented under their parent** when the parent is in the
view, and as a normal row with a note **"in: <parent>"** when it is not;
they are **added from the parent's detail dialog**; a parent **cannot be
checked while it has open subtasks**: checking it asks "Are all subtasks
done?", and Yes completes the parent and its open subtasks; a task becomes a
subtask by **dragging it onto another task**. Everything else here was chosen
by the team.

Related: [task-model.md](task-model.md), [views.md](views.md),
[recurrence.md](recurrence.md), [deleting.md](deleting.md),
[backup-format.md](backup-format.md), [templates.md](templates.md),
[conventions.md](conventions.md).

## Model

- `tasks.parent_id bigint null references tasks(id) on delete cascade`
  (new migration), with an index on `parent_id`. A task with a parent is a
  **subtask**; a task with subtasks is a **parent**.
- Rules (checked in the `instance`-locked transaction, second layer a trigger
  or the transaction's own checks): the parent is not itself a subtask
  (`subtask_depth`); a task that has subtasks cannot become a subtask
  (`subtask_depth`); a task is not its own parent (`subtask_self`); at most
  **50 subtasks** per parent (`subtask_limit`); a subtask has **no repeat
  rule**, and a recurring task cannot become a subtask (`subtask_recur`; the
  Repeat section is hidden in a subtask's dialog and `update_task_dates` with
  a rule on a subtask is `subtask_recur`).
- The triggers are only the second layer and not complete on their own:
  `tasks_subtask_level` sees only committed rows, so two transactions at the same
  time could make two tasks each other's subtask, and
  `task_recurrence_not_subtask` runs on INSERT, not when a rule is moved. So
  **every path that sets `parent_id` or moves a rule takes the `instance` lock.**
- A subtask is a full task otherwise: title, tags, description, dates,
  reminder. It inherits nothing from its parent. Subtasks count against every
  task limit (`task_total`, `task_limit`, `task_rate`).
- A subtask is part of events, views and tag views by its own tags and
  dates only.

## Creating a subtask (TK009)

- The task detail dialog of a task that is not a subtask gets a **Subtasks**
  section below the description: the list of its subtasks (oldest first:
  checkbox, title as a button), and an **"Add subtask"** text field (with
  `#tag` autocomplete like the create form). Enter creates the subtask and
  clears the field; the field keeps focus for the next one.
- `create_subtask(parent, title)` (dialog function, Origin guard, session):
  the title is split into title and tags with the create rules; no dates; the
  parent's handle must name an existing task that is not a subtask
  (`task_gone`, `subtask_depth`). Returns the new subtask (handle, title,
  tags) or an error code.
- Clicking a subtask's title in the parent's dialog opens the subtask's
  details **in the same dialog** with a **"Back to <parent>"** button at the
  top (the parent title as a text node). A subtask's dialog always shows
  "Subtask of <parent>" with that button.

- **From the context menu:** "Create subtask" on an active task that is not a subtask opens a small dialog with a title field, which calls `create_subtask` and closes. An error is shown in it.

## Showing subtasks in lists

- When a parent is in a view, its **active** subtasks are listed directly
  below it, indented (a nested list, `aria-level`-free: a `<ul>` inside the
  parent's `<li>`), oldest first, **whether or not they match the view**.
- A subtask that matches the view while its parent is **not** in the view is
  shown as a normal row with a small note **"in: <parent title>"** (text
  node; a button that opens the parent's detail dialog).
- A subtask is never listed twice.
- A parent row shows a count of its subtasks, "2/5" (completed/all), with an
  accessible name "2 of 5 subtasks done".
- The 500-row cap counts every row shown, subtasks included. The list has
  the view's own rows, plus the subtasks of the parents in it.
- Completed-today area: completed subtasks are shown under their parent if the
  parent is there, otherwise as rows with the "in:" note.

## Checking

- Checking a **subtask**: as any task (TK003).
- Checking a **parent with open subtasks** (from a row or a dialog): the
  browser asks in a confirmation dialog: **"Are all subtasks done?"** with
  **"Yes, complete all"** and **"No"**. No changes nothing (the box stays
  unchecked). Yes calls `set_task_completed(task, true, complete_subtasks =
  true)`, which completes the parent and every open subtask in one
  transaction (all with the same `completed_at`).
- `set_task_completed(task, true)` without `complete_subtasks` on a parent
  with open subtasks writes nothing and returns `subtask_open` (so a stale
  page or a script cannot skip the question). A parent whose subtasks are all
  completed (or that has none) is checked directly.
- **Recurring parent:** Yes completes the open subtasks, then the parent moves
  on to its next occurrence (TK003) and **all its subtasks become active
  again**, so they are a checklist for each occurrence. Undoing the parent's
  check restores the parent only.
- Unchecking a parent restores only the parent. Unchecking a subtask of a
  completed parent is allowed; the parent stays completed.

## Deleting

- Deleting a parent (TK007) deletes its subtasks too; the undo snapshot
  holds them, and undo restores the parent and its subtasks. Deleting a
  subtask deletes only it.

## Connecting by dragging (TK010)

- A task row is **draggable** (desktop: HTML drag and drop on the row's drag
  handle, a grip icon at the left of the row with `aria-hidden` and no tab
  stop; touch: a long press of 500 ms on the handle starts the drag, with
  pointer events, `touch-action: none` on the handle only so the list still
  scrolls). While dragging, a row that is a valid target gets a highlight
  (class `drop-target`); invalid targets (itself, a subtask, a task whose
  subtask limit is reached; a dragged parent or recurring task has no valid
  target) show no highlight.
- **Near the edges** (the upper and lower 30 % of a row's own line) a drop changes the order instead (TK017, [task-model.md](task-model.md) "Order"), when both rows are in the same list; a line shows where. A task that can't become a subtask uses half the row each. Over the subtasks of a row it goes below all of them. In the context menu: "Move up" and "Move down".
- **Dropping on a task** (the middle of its row) makes the dragged task its subtask:
  `set_task_parent(task, parent)` (dialog-style function, Origin guard,
  session; `parent` empty = make independent). On success the list reloads
  and the notice banner says "Moved to subtasks of <parent>." (text node) with
  an **Undo** button that restores the previous parent. Dropping a subtask on
  another parent moves it.
- **Making a subtask independent:** dragging a subtask onto the list's
  **"Drop here to make it a task of its own"** zone, which appears at the top
  of the list only while a subtask is dragged.
- **Keyboard and screen readers** (drag needs an alternative): the task's
  context menu (`context_menu.rs`) gets **"Make subtask of…"**, which opens a
  dialog with a filter field and the list of valid parents (active tasks that
  are not subtasks, titles as text nodes, at most 50 shown, filtered as typed
  in the browser), and **"Make independent"** on subtasks. Both call
  `set_task_parent`.
- Errors: `task_gone` (either handle), `subtask_self`, `subtask_depth`,
  `subtask_limit`, `subtask_recur`, shown in the error banner.
- Rows still open the detail dialog on a click of the title; a drag never
  starts from the checkbox, the title button or a tag link.
- Implementation details (team decisions): only the rows of the active
  list have a handle and can be targets (not the completed-today area). No new
  attribute carries the handle (TK002-A6): a touch drop reads it from the id of
  the row's title button. The task's current parent is not a target
  either (the drop would change nothing). The banner after making a subtask
  independent says "Now a task of its own." with Undo; banners go after 10
  seconds, like the undo banner of deleting. The target under the pointer
  also gets the class `drop-hover`, `drop-above` or `drop-below`.
- The dialog's list comes from the read-only `list_parent_candidates(task)`
  (session, 401 otherwise): active tasks that are not subtasks, not the task,
  not its current parent and below the subtask limit, newest first. For a task
  that cannot become a subtask it answers `subtask_depth` (it has subtasks) or
  `subtask_recur` (it repeats), shown in the dialog.

## Backup and templates

- **Backup** (format version 1, optional field): a task gets an optional
  `parent` (the parent's task uuid in the file, `backup_refs` otherwise;
  depth, self, limit and recurrence rules checked by the same rule functions,
  error with position). Missing means no parent.
- **Templates:** a template does not include subtasks yet; TK015 adds them
  ([templates.md](templates.md) "Subtasks in templates").

## Details

- Reopening the subtasks of a recurring parent respects the limit of active tasks (`task_limit`, nothing written).
- `subtask_open` also applies to a completed parent whose subtask was unchecked.
- A subtask under its parent in an event view is in the parent's phase section, without a marker.
- A touch drag is cancelled when the finger moves more than 8 px during the long press.
