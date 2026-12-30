# Sync

How an instance with sync keeps the devices and the server alike (APP010). The owner's decisions are in [local-first.md](local-first.md), "Decided for sync". Everything else here was chosen by the team (2026-12-30).

## The idea

The browser always works from its own copy (IndexedDB). A change is made there at once, by the same rules as on the server, and the *call* that made it is put in a queue in the same transaction. The device sends the queue, and the server makes the same calls on its own copy. Then it answers with the records that changed since the device last asked.

Calls are sent, never records. So the server accepts nothing that the rules would refuse (APP010-A4), and conflicts between records are settled by the rules: a second tag with the same name is not created, for example.

## The queue

- `Op` (`src/sync/op.rs`) is any state-changing call of the task functions. A waiting change is an `Op` with a number, a time, the time zone and a random seed.
- **Stored in devices for a long time:** a newer app must read the queue of an older one. Only add optional arguments to a call, and never rename one.
- **Same handles on both sides:** while a call runs with a seed, the handle of a new record is a SHA-256 of the seed, the kind of record and its name. So the task a device created has the same handle on the server, also when the server had the tag already.
- **Once:** the server stores the number of the last change of each device, in the same transaction as the change. One that is sent again is skipped.

## Which change wins

- The server keeps a time per record and field (`field_times`), written for every change, also its own (timers, reminders). Fields that are edited together count as one: due date, start date, reminder and repeat rule; each tag of a task and its phase in each event are fields of their own; a view, an event or a template is one field, and its pin another.
- A call that sets a field which has a later change is skipped. Nobody is told: the later change won.
- **Deleting wins** over a change to what was deleted. The device is told that the change could not be kept.
- **Checking** a repeating task counts only if it still has the date that was checked.
- **A is a subtask of B, and B of A:** the later one is undone, whichever arrives first.
- **Limits** are doubled for changes that arrive this way, and the limits per minute don't count. New additions on a device are refused as usual. A backup may hold as many.
- **The same name for two views or events:** the one that arrives last gets " (2)".
- **Restoring a backup** replaces everything: a waiting change from before it is refused.

## Clocks

The request has the device's time. The server moves the times of the changes by the difference to its own clock, if that is more than 5 seconds. A time is never later than now, earlier than a year ago or before the device's previous change. A correction of more than a minute is logged.

## Getting changes

- Every transaction on the server that changes a synced record gets the next number, stored per record (`versions`), also for a removed one. A device asks with the last number it has and gets the records with a higher one.
- It gets **everything** the first time, after a restart of the server (the file may be an older copy), and after more than 90 days, when removed records are forgotten.
- Not synced: waiting notifications, sessions, the password, push subscriptions and keys.
- **On the device**, the original of each record that a waiting change touched is kept (`base`). When an answer arrives, the originals are put back, the server's records are written, the changes the server has made are removed from the queue, and the rest are made again on top. That is one transaction. An answer to a question that is no longer current (another tab was faster) is dropped.
- **Another data file:** the file has a random id. If the server has another one than the device knows, or the device has tasks from a time without a server, nothing is sent or replaced. The owner is asked, and can download a backup first (APP010-A2).

## `POST /sync`

JSON, at most 1 MiB and 100 changes. The Origin check comes first, then the session.

| Answer | Meaning |
|---|---|
| 200 | The changes, the number of the last one that was handled, and the refused ones with their code |
| 401 `{"ended": false}` | No session or an expired one. The data stays and the app asks for a login |
| 401 `{"ended": true}` | The session was ended elsewhere: "Log out on all other devices", a new password or `reset-password`. The device deletes its data |
| 403, 400 | Foreign origin, invalid |
| 409 | The app on the device is another version than the server, or the request isn't readable, which another version could cause. Its changes wait until the page is loaded again |

A change that can't be read is refused by itself and never holds up the queue. Refusals are logged with their code.

## When a device syncs

At the start, right after a change, when the window gets focus or the connection comes back, every 30 seconds while it is visible, and every 5 seconds while a timer is overdue. The lists wait for the first sync of a new device.

**Timers** end on the server only. A device without a connection shows 0:00 until then. The same goes for the removal of old completed tasks.

## Pages

- `/login` and `/setup` are made by the server. All other pages are one empty page with `<html data-sync>`, and the browser makes the content.
- The task functions under `/api/` remain for pages that are still open from an earlier version. They write to the same copy and field times. The tests also use them, with a router that renders the pages, to check the markup.
- **Service worker:** `sw.js` has the notifications and takes the storing of the app's files from `sw-local.js`. An answer that was redirected is never stored: `/` leads to the login page without a session.
- **What the owner sees:** nothing while all is well. A line at the top when the server can't be reached and changes are waiting, when a login or a new version is needed, or when a change could not be kept. The settings say where the tasks are, when they were last synced and how many changes wait. There is no list of devices (owner decision, [settings.md](settings.md)).
- **Backup** is made on the device, so it also has the changes that wait. Restore stays on the server and needs the password.

## Logging out

"Log out" first sends what is waiting. If that fails, it asks before anything is lost. Then the session ends, and the device's data and queue are deleted. If the page is closed in between, the login page finishes it. Without a connection it isn't possible to log out: the session could not be ended.

Accepted: a lost device keeps its copy until it next reaches the server, and a copy of the browser's files can't be reached at all (`SECURITY.md`).

## Speed

With 1,900 tasks, 450 of them open, in Firefox on a fast computer (release build, 2026-12-30):
a new device shows its list 1.3 s after the password was typed, including the first copy. Bocka
opens in 0.3 s after that, a new task is in the list after 0.2 s, and on another device 0.2 s
after that one asks. Not measured on a phone.
