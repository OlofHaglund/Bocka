# Reminders

Reminders for due tasks (TK006): a browser push notification and an in-app
popup.

Owner decisions: real Web Push (arrives with no tab open); the time is set per
task and fires on the task's due date; the notification shows the task title.

## Setting a reminder

- In the date popover of the create form and in the detail view, under
  Repeat: **Remind me** with "No reminder" (default) or a time: an hour list
  (`00`–`23`) and a minute list (`00`, `05`, …, `55`), 24-hour, no locale
  formatting.
- Sent as the field `remind_at` (`HH:MM` or empty) with `create_task` and
  `update_task_dates`. Strict parse: two ASCII digits, `:`, two ASCII digits,
  hour 0–23, minute a multiple of 5; otherwise `remind_invalid`. A reminder
  needs a due date (`remind_needs_due`). Nothing is written on an error.
- It fires at the due date + `remind_at` in the owner's time zone. For a
  recurring task it fires again for every new due date.
- A row with a reminder shows a bell and the time next to the due date.

## Owner's time zone

The scheduler runs without a request, so the zone is stored:
`instance.time_zone` (default `UTC`), set from the validated `tz` cookie
(timezone.rs) when an authenticated page or `list_tasks` call sees a
different valid value. The cookie rules are unchanged.

## Scheduler

- A background task in the server, every 30 seconds.
- It selects active tasks (`completed_at IS NULL`) with a reminder whose fire
  time has passed and whose `reminded_for` is not the current due date, with
  `FOR UPDATE SKIP LOCKED`, at most 50 per run.
- A fire time more than 24 hours old is only marked (`reminded_for = due_date`),
  not sent (server was down; no burst of stale notifications).
- **Mark first, then send.** The selected tasks get `reminded_for = due_date` in
  the same short transaction. Sending happens after it, without any lock, so
  editing or checking a task never waits for a push service.
- Right before a reminder is sent, the task is read again. Completed, deleted or
  given another date or time meanwhile: nothing is sent. Otherwise one push goes
  to every subscription that exists at that moment.
- So a reminder is sent at most once per due date. If the server stops between
  marking and sending, the push is lost; the in-app popup still shows it.
- Changing the due date, the reminder time, or a recurring task moving on,
  makes it due again (because `reminded_for` no longer equals the due date).

## Web Push

- **Keys:** a VAPID key pair (P-256) is generated on first start and stored in
  `instance` (`vapid_private`, `vapid_public`). The private key never leaves
  the server and is never logged; `Debug` redacts it. The public key is given
  to the page.
- **Subscribing:** when the owner first sets a reminder in a browser that has
  no subscription, the page asks for notification permission, registers the
  service worker `/sw.js` (scope `/`) and subscribes with the public key, then
  calls `save_push_subscription(endpoint, p256dh, auth)` (Origin guard,
  session). Denied permission: the reminder is still saved and the in-app
  popup still works; a short note says notifications are blocked.
- **Endpoint rules (SSRF):** `https://` only, at most 1024 characters, no
  userinfo, no IP-literal host, no port other than 443, and the host must
  match the allow-list of browser push services: `fcm.googleapis.com`,
  `updates.push.services.mozilla.com`, `*.push.apple.com`,
  `*.notify.windows.com`. Otherwise `push_endpoint`. `p256dh` and `auth` are
  base64url of the right decoded lengths (65 and 16 bytes); otherwise
  `push_keys`.
- **Storage:** `push_subscriptions(id, endpoint text unique, p256dh, auth,
  created_at, last_success_at)`. At most 10; a new one deletes the oldest.
  A push answered with 404 or 410 deletes that subscription.
- **Sending:** encrypted (`aes128gcm`) with VAPID, TTL 24 hours, timeout 10
  seconds per request, using a maintained Rust crate. Payload JSON:
  `{"title": "Due: <task title>", "time": "HH:MM"}` (owner decision: the title
  is shown). No handle, no other task data. The action "Notify
  my devices" ([timer.md](timer.md)) sends `{"title", "body"}` with a fixed text.
- **Password change (AU007) and CLI reset (AU008) delete all push
  subscriptions**, like sessions, so a device that was logged in with the old
  password stops receiving titles.
- **Service worker** (`public/sw.js`, plain JavaScript): on `push`, shows a
  notification with the title as text (`showNotification(title, {body})`, no
  HTML, no actions, no remote icons) and posts the same data to open pages; on
  `notificationclick`, focuses or opens `/`. The same file serves the offline
  page ([pwa.md](pwa.md)); it stores no reminder or task text.

## In-app popup

- The open page calls the read-only `due_reminders()` every 60 seconds and on
  load. It returns the active tasks whose reminder fired in the last 12 hours
  (title, handle, time).
- They are shown in a popup at the top of the right pane (`role="alert"`, one
  line per task, titles as text nodes), each with "Open" (opens the detail
  view) and a close button. Closing hides that reminder in this browser
  (`localStorage`, key = handle + due date); it does not change the task.
- Checking the task removes it from the popup (it is no longer active, or its
  due date moved on).

## Server functions

- `create_task`, `update_task_dates`: new field `remind_at`.
- `save_push_subscription(endpoint, p256dh, auth)`: dialog-style (status +
  code), Origin guard, session.
- `push_public_key()`: read only, session.
- `due_reminders()`: read only, session.

## Details

- The VAPID token and the push live 23 hours, because push services refuse tokens of 24 hours or more. The endpoint is checked again before every send.
- With no subscribed device a reminder is still marked as sent. The popup lists reminders by their fire time, whether or not the scheduler has sent them.
- The owner's zone is stored only from `list_tasks` with a valid `tz` cookie.
