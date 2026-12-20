# Task timer

TK013, with the actions of TK014. Actions and triggers in general are in
[actions.md](actions.md). Unless it says owner, the team chose it.

## Using it

- The detail dialog has a section "Timer": hours and minutes, **Start**, and while it
  runs the time left and **Stop**. The length is kept for the next time.
- 1 minute to 24 hours. At most one timer per task; many tasks can have one running.
- A task row shows the time left of a running timer. It is counted down in the browser
  from the end time, with the server's clock as the reference, so a wrong clock on the
  device doesn't matter.
- `start_timer` on a running timer starts it over (in the dialog: Stop, then Start).
  A checked task's timer can't be started (`timer_checked`). Stopping runs no actions.
- Checking or deleting the task stops its timer. Unchecking and Undo don't start it
  again. A subtask can have a timer, too.

## When the time is up

- The server notices it within 5 seconds, also when no device is open (owner). If the
  server was off, it happens when it is on again, once.
- The trigger `timer_ended` runs the task's actions for it, in order, in one
  transaction that also marks the timer as ended, so it can't run twice.
- An open page shows "Time is up: <title>" in the popup of the reminders, also when the
  task has no actions.
- If the actions can't run because of a limit, none of them is saved, the timer still
  ends, and the popup says why. "Notify my devices" is sent anyway, with that text: the
  owner waits for it. Trying again every few seconds would surprise more.
- What the timer's actions did isn't undone by unchecking the task.

## Actions (TK014)

`change_title`
- The title rules. `#word` would become a tag, so it is refused (`action_tag`).
- On a repeating task, and on a subtask of one, the first title it replaced comes back
  when the task moves on to its next occurrence (owner), before the actions of that
  check run. With the last occurrence the title stays.
- A title the owner types wins: then nothing comes back. The same when the repeat rule is
  removed.
- Unchecking puts back the titles that check changed, unless they were changed again.

`notify`
- Sends the title the task has after its other actions, with "Time is up" or "Checked"
  under it, to every device with notifications on. Several `notify` count as one.
- The row in `action_notifications` is saved with the other changes. A loop of its own
  sends it within 5 seconds and takes it out of the queue first: at most once. After 24
  hours it is dropped. One per task waits at most, so checking again and again
  doesn't flood the devices.
- Choosing it turns on notifications in this browser, like choosing a reminder time.

- Unchecking within 5 seconds drops a notification of that check that still waits.

Chosen by the team, following "unchecking puts back what that check changed":
- A subtask checked alone keeps its own changed title when its repeating parent is
  checked and unchecked later; that is a check of its own.
- Undo of a deletion doesn't bring back what the last check would undo, as for the tasks
  that check created.
- A task made independent keeps the title that would come back, so dragging it out and
  back with Undo loses nothing; it is used only if it gets a repeat rule of its own.
- Saving a title the task already has (adding a `#tag`) keeps the one that comes back.
- Title saves take the instance lock, so a save and an action never cross.

Both can be used when checking a task, too.

## Storage

- `task_timers(task_id pk, minutes 1–1440, ends_at null, ended_at null, failed null)`:
  `ends_at` is set while it runs; `ended_at` and the error code feed the popup for 12
  hours. Stopping or checking clears all three.
- `task_titles(task_id pk, original, …)`: the title that comes back, and what undoes the
  latest check.
- `action_notifications(task_id pk, title, body, created_at)`.

## Backup

A task's optional `timer_minutes` (the length), `title_before` (the title that comes
back) and `timer_ended` actions. `notify` has no `text`. A running timer is not in the backup; after a restore it is stopped.

## Server functions

- `start_timer(task, minutes)`, `stop_timer(task)`: dialog functions (Origin guard,
  session).
- `list_timers()`: read-only, session. The server's clock, the running timers and those
  that ended in the last 12 hours. The page reads it with every list, once a minute,
  when a timer should have ended and when the device's clock jumps. It fetches the list
  again after a timer ended.

The end time is worked out by the server. A length outside 1–1440 is `timer_invalid`.
