# Deleting Tasks and Views

Delete for tasks (TK007) and for custom views and events (VL003), and the
right-click menu they share.

Owner decisions: a right-click menu on a view or a task with "Delete"; tasks
also have a Delete button in the detail view; a deleted task can be undone
for a short time (no confirmation dialog); custom views and events can be
deleted (with a confirmation dialog); the three default views cannot.

## Context menu

- `contextmenu` (right-click, or long-press on touch) on a custom view or
  event link in the pane, or on a task row, opens a small menu at the
  pointer instead of the browser's menu. The same menu opens with the
  keyboard: the `ContextMenu` key or `Shift+F10` on the focused link or the
  row's title button.
- The menu (`role="menu"`, items `role="menuitem"`) has "Delete" last (for a tag it opens the dialog of [tags.md](tags.md) "Renaming and deleting", with "Rename" before it). Before it,
  an active task has "Delay to tomorrow" and "Delay to…" (TK011,
  [task-model.md](task-model.md)), a task "Make subtask of…" and a subtask
  "Make independent" (TK010), a custom view "Edit" (VL005), an event "Edit" (EV003), and an event "Save
  as template" (EV002).
  Focus moves into it; Up/Down, Enter, Escape (closes and returns focus) and
  a click outside work. Only one menu is open at a time.
- No menu on the default views, tags, or anything else: the browser's own
  menu appears there.

## Deleting a task (TK007)

- From the menu or the detail view's "Delete" button (which closes the
  dialog). Server function `delete_task(task)` (Origin guard, session,
  instance lock). Unknown or malformed handle: `task_gone`, nothing written.
- The task is removed for real, with its tag links, recurrence, event
  pauses and event phases (all cascade), and its subtasks (TK009,
  [subtasks.md](subtasks.md)). Orphan tags are cleaned up as usual (tags.md). This
  frees room under the task limits. A recurring task is
  deleted with its whole series.
- **Undo:** before deleting, the task is copied into `deleted_tasks(token
  uuid pk, data jsonb, deleted_at)` as one task record of the backup format
  (backup-format.md, version 1), plus the names and ids of its tags, the
  ids of the events that paused it and its phases in events (EV001 phases:
  event id and phase), and the subtasks deleted with it (TK009: each a task
  record with `parent`, and its phases; their tags are in the tag list). The
  page shows a banner "Task deleted.
  Undo" for 10 seconds; "Undo" calls `undo_delete_task(token)` (Origin guard,
  session, instance lock), which re-creates the task with the same handle,
  links its tags (re-creating a tag that was cleaned up, with its old id),
  and restores pauses and phases of events that still exist. A parent comes
  back with all its subtasks; a subtask deleted alone becomes a subtask of its
  parent again when the parent still exists and the subtask rules allow it,
  otherwise a task of its own. The usual limits apply, counting every task that
  comes back (`task_limit`, `task_total`, `tag_limit`); an unknown or expired
  token is `undo_gone`.
- An undo token works for 60 seconds (the banner shows 10; the margin covers
  slow networks). The background work removes older ones. The token is a random
  UUID, only in the page's memory (never in a URL or log).
- Undo does not put the task back in the pause lists of event templates (accepted):
  add it again in the template's dialog.
- A deleted task's reminder does not fire (the row is gone).

## Deleting a view or an event (VL003)

- From the menu: a confirmation dialog "Delete view <name>?" (name as text)
  with Delete and Cancel. Server functions `delete_view(view)` and
  `delete_event(event)` (Origin guard, session, instance lock). Unknown
  handle: `view_gone`.
- Deleting removes the view (or event) and its tag links (and pauses and
  task phases).
  Future occurrences are no longer skipped, and tasks the event had moved go
  back ([events.md](events.md) "Pausing"); other tasks are not changed. Tags that are now unused
  are cleaned up as usual.
- All events hidden from the pane can be removed at once in the settings (EV005,
  [settings.md](settings.md) "Old events").
- This frees room under the limit of 20 views or 100 events.
- If the deleted view is the one shown, the page goes to Today.

## Details

- A long press is 600 ms. The undo banner is a toast at the bottom.
- Undo checks its snapshot with the backup checker and inserts with the restore's code. If a tag of the same name exists by then, that one is used; if the old task handle is taken, it is `undo_gone`. A failed undo changes nothing, and the token stays valid until it expires.
- A restored backup clears `deleted_tasks`.
