# Task timer

TK013 is built; the actions of TK014 are planned. Actions and triggers in general are in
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
  ends, and the popup says why. Trying again every few seconds would surprise more.
- What the timer's actions did isn't undone by unchecking the task.

## Actions (TK014)

- `change_title`: the title rules; `#word` is refused as a tag here (`action_invalid`)
  so the text can't silently become a tag. On a repeating task the old title comes back
  at the next check that moves it on (owner). A title the owner types meanwhile wins
  and is kept.
- `notify`: sends the title the task has after the trigger's other actions to every
  device with notifications on, as for reminders: at most once, after the changes are
  saved, and not when it is more than 24 hours late.
- Both can be used when checking a task, too.

## Storage

- `task_timers(task_id pk, minutes 1–1440, ends_at null, ended_at null, failed null)`:
  `ends_at` is set while it runs; `ended_at` and the error code feed the popup for 12
  hours. Stopping or checking clears all three.
- TK014: `tasks.title_before`: the title before an action changed it, for repeating tasks.

## Backup

A task's optional `timer_minutes` (the length) and `timer_ended` actions; with TK014
also `title_before`. A running timer is not in the backup; after a restore it is stopped.

## Server functions

- `start_timer(task, minutes)`, `stop_timer(task)`: dialog functions (Origin guard,
  session).
- `list_timers()`: read-only, session. The server's clock, the running timers and those
  that ended in the last 12 hours. The page reads it with every list, once a minute,
  when a timer should have ended and when the device's clock jumps. It fetches the list
  again after a timer ended.

The end time is worked out by the server. A length outside 1–1440 is `timer_invalid`.
