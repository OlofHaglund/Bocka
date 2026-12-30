# Settings

The settings page (APP001–APP007, APP009). It replaces the inactive settings icon.

## Page

- The gear icon at the bottom of the left pane becomes a link to
  `/settings` (accessible name "Settings"), marked `aria-current="page"` there.
- `/settings` shows the left pane and, in the right pane, these sections in
  this order. It needs a session like `/` (`page_redirect`: logged out →
  `/login`, not set up → `/setup`); it is `private, no-store`.
- `/password` (AU007) redirects to `/settings`. The change-password form
  moves into the settings page; its server function, rules and abuse cases
  (AU007) are unchanged, but success and failure redirect to `/settings`
  (`?notice=password_changed` / `?error=<code>`).

| Section | Content |
|---|---|
| Where your tasks are (APP010) | That the server and every device have them, the last sync, and how many changes wait ([sync.md](sync.md)). |
| Backup (APP001) | Text "Download all tasks, tags, views and events as a JSON file." and a "Download backup" button. Made on the device, so it also has the changes that wait. |
| Restore (APP002) | A file field (`.json`), the current password, the warning "Restoring replaces all tasks, tags, views and events with the ones in the file. This cannot be undone.", and a "Restore" button. |
| Change password (APP003) | The AU007 form (current, new, repeat). |
| Notifications (APP005, APP006) | "Notifications on this device" with a switch (On/Off) and a status line. |
| Appearance (APP007) | "Theme" with three choices: System (default), Light, Dark. |
| Old events (EV005) | The events hidden from the pane, and "Remove hidden events". |
| Log out (APP004) | Text "Log out on this device.", that it deletes the tasks there, and a "Log out" button (the existing `logout` server function); under it "Log out on all other devices". |
| About (APP009) | "Bocka version 0.3.0" (the running version) and a link to its documentation (DOC001). |

Banners at the top of the right pane, as on `/`: `?notice=` (password
changed, backup restored with counts) and `?error=` codes.

## Backup (APP001)

- `GET /settings/backup.json` (an axum route, not a server function): session
  required (401 without), `Content-Type: application/json`,
  `Content-Disposition: attachment; filename="bocka-backup-YYYY-MM-DD.json"`
  (date in the owner's zone; the name is built from the date only),
  `Cache-Control: private, no-store`, `X-Content-Type-Options: nosniff`.
- The content is the format in [backup-format.md](backup-format.md), read in
  one go, so it is consistent.
- It never contains the password hash, sessions, login attempts, push
  subscriptions or VAPID keys.

## Restore (APP002)

- `POST /settings/restore` (an axum route with its own body limit of
  **8 MiB**, `multipart/form-data` with the fields `file` and `password`).
  The rest of the app keeps the 128 KB limit.
- Order: Origin check, session, then the throttle and the current password
  (a wrong password counts as a login failure, like AU007), then parsing and
  validation of the whole file, then one change:
  delete all tasks, tags, views and events (with their links, recurrence,
  pauses), insert everything from the file. All or nothing.
- Validation: the rules in [backup-format.md](backup-format.md). Any error
  writes nothing and redirects to `/settings?error=<code>`.
- Kept: the password, sessions, push subscriptions, VAPID keys, the stored
  time zone. Reminders whose fire time has already passed are marked as sent
  (`reminded_for = due_date`), so a restore never sends a burst of
  notifications.
- No copy of the replaced data is kept, and a restore can't be undone (owner
  decision, 2026-12-20): the page warns, asks for the password, and has the
  download right above the form.
- Success redirects to `/settings?notice=restored`, with a banner such as
  "Backup restored: 120 tasks, 14 tags, 3 views, 1 event." (counts only).

## Log out (APP004)

With sync, logging out also deletes the device's copy, and asks first when changes can't be
sent ([sync.md](sync.md) "Logging out"). The rest is as before:

The existing `logout` function (Origin check, deletes this session and this
browser's push subscription, clears the cookie) behind a button; it ends only this device's session (owner: "log
out from my client"). Then `/login`.
The browser keeps its own side of the subscription, so after the next login the
home page stores it on the server again when the notification switch was on
(also after a password change on another device).

**"Log out on all other devices"** (`logout_others`, Origin check, session)
under it is for a lost device: it ends every other session and deletes every
push subscription except this browser's, and returns to the
settings page with "Logged out on all other devices." The page sends this
browser's push address in a hidden field; without one no subscription is kept.
No password and no confirmation: the other devices only have to log in again. They delete
their copy at the next contact; only changes they have not sent are lost. There is no list of devices (owner decision). A login otherwise
lasts 90 days after its last use and at most a year; that is accepted.

## Notifications on this device (APP005, APP006)

Owner decision: the switch affects **this device only**; other devices keep
their subscriptions. The in-app popup is not affected.

- The state is read in the browser: On when this browser has a push
  subscription that the server knows; Off otherwise. If the browser has
  blocked notifications, the switch is disabled with the note "Notifications
  are blocked in this browser's site settings."
- **Off:** the page calls `remove_push_subscription(endpoint)` (Origin guard,
  session; deletes the row with exactly that endpoint; an unknown endpoint is
  not an error) and then unsubscribes in the browser. The server cannot be
  asked to delete any other subscription by this function except by its
  exact endpoint.
- **On:** the page asks for permission (if not granted), subscribes and calls
  `save_push_subscription` (TK006), as when a reminder is first set.
- Setting a reminder later does **not** turn notifications back on for a
  device that was switched off (the browser remembers "off" in
  `localStorage`); only the switch does.

## Theme (APP007)

- Three choices; System follows the operating system
  (`prefers-color-scheme`) and is the default (owner).
- Stored per browser in a cookie `theme=system|light|dark` (`Path=/;
  Max-Age=31536000; SameSite=Lax; Secure`, not HttpOnly; not a credential).
  The server reads it (any other value means `system`) and renders
  `data-theme` on `<html>`, so the first paint has the right colours. The
  login and setup pages use it too.
- Colours are CSS custom properties; the dark set keeps WCAG AA contrast
  (4.5:1 for text) like the light one ([visual-design.md](visual-design.md)).
- Choosing a value sets the cookie and switches `data-theme` at once, without
  a reload. No server function: it is a browser preference.

## Old events (EV005)

Owner: a button in the settings that removes all old events that are hidden, to free
up space. Which events are hidden is described in [events.md](events.md) "Old
events". The rest was chosen by the team.

- The section lists the hidden events, oldest first, each as a link to its view with
  its dates, so they can still be reached. Without any: "No old events are hidden."
  and no button.
- **"Remove hidden events"** asks first, in a dialog: "Remove 3 old events?", "Their
  tasks are kept. This cannot be undone." with Remove and Cancel. As for a single event
  (VL003) there is no Undo.
- `list_old_events()` (read-only, session) returns the events;
  `delete_old_events(events)` (Origin guard, session, one change)
  takes the handles that the page showed, separated by spaces. It deletes the ones that
  are still hidden, in the same way as `delete_event`, skips the others and returns how
  many it deleted. A malformed handle or more than 100 is `view_gone`, nothing written.
- Completed tasks are removed after a month unless the setting says never (TK016,
  [task-model.md](task-model.md) "Old completed tasks").
- A hidden event keeps its name and counts towards the limit, so the messages for a
  taken name and a full list point to the settings.

## About (APP009)

- The last section: the link "Documentation for this version" to `/doc`
  ([documentation.md](documentation.md)) and the text "Bocka version " and the version in `Cargo.toml`,
  put in at build time, the same number as `app_version` in a backup.
- An image built from `main` between two releases shows the number of the last
  release (chosen by the team; the number changes in the release commit).
- Only here, behind the login: not in headers, on the login or setup page or in
  `/healthz`. Accepted: the program files under `/pkg/` are public and contain the
  number. They differ between versions anyway and the source is open, so hiding the
  number there would not hide the version.

## Details

- That notifications are switched off on a device is kept in the browser (`localStorage`, `push_off`), so setting a reminder does not switch them on again. When they are on, the page saves the subscription again each time it opens.
- The notice after a restore carries its counts as digits in the URL, at most six each.
