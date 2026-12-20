# Reminders

## User Story

As the owner I want to be able to select if and when the app should send me a notification as a reminder.

The reminder should:
1. Be push a notification to the web browser that a task is due.
2. There should be a pop in app that a task is due.

As the owner I want to be able to specify at what hour / minute it should send the notification.

### Decisions
Design in [reminders.md](../design/reminders.md). Owner decisions: real Web Push (notifications arrive with no tab open), the time is set per task and fires on the due date, and the notification shows the task title.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK006-A1 Server-side request forgery through the push endpoint
- **Actor:** Anyone with a session, or a CSRF attacker.
- **Target asset:** The server's network position (cloud metadata service, internal services, the pod's own Postgres).
- **Goal:** Make the server send requests to an address of the attacker's choice.
- **Abuse path:** 1) Call `save_push_subscription` with `endpoint=http://169.254.169.254/latest/meta-data/`, `https://127.0.0.1:5432/`, `https://internal.svc/`, a URL with userinfo or an odd port. 2) Set a reminder. 3) The scheduler POSTs to it on every reminder.
- **Impact:** H. **Likelihood:** M.

### TK006-A2 Leaking task titles to a device the owner no longer controls
- **Actor:** Someone who had a session (stolen cookie, old device, unattended browser).
- **Target asset:** Task titles.
- **Goal:** Keep receiving titles through push after losing access.
- **Abuse path:** 1) With a session, subscribe the attacker's browser (a real push service endpoint). 2) The owner changes the password or resets it. 3) Notifications with titles keep arriving at the attacker's browser.
- **Impact:** M. **Likelihood:** L.

### TK006-A3 VAPID private key disclosure
- **Actor:** Anyone with log, backup or database access.
- **Target asset:** The VAPID private key.
- **Goal:** Send notifications that look like they come from the instance (to subscriptions the attacker can read from the database).
- **Abuse path:** 1) Read the key from logs, an error, a debug dump or a page. 2) Push fake "Due" notifications.
- **Impact:** M. **Likelihood:** L.

### TK006-A4 Notification spam or duplicate sends
- **Actor:** A bug or crash loop; anyone with a session.
- **Target asset:** The owner's attention and the push services' goodwill (rate limits).
- **Goal:** Make the scheduler send the same reminder repeatedly, or hundreds at once.
- **Abuse path:** 1) Many tasks with reminders at the same minute, or the scheduler failing to record a sent reminder. 2) Each 30-second run sends again. 3) A server down for days sends all stale reminders on start.
- **Impact:** M. **Likelihood:** M.

### TK006-A5 Hostile reminder and subscription input
- **Actor:** Anyone with a session, or a CSRF attacker.
- **Target asset:** Server stability, stored data.
- **Goal:** Store values the scheduler cannot handle, or flood the subscription table.
- **Abuse path:** 1) Post `remind_at=24:00`, `25:61`, `9:5`, `١٢:٠٠`, `12:03`, `12:00:00`, 1 MB of text; a reminder without a due date. 2) Call `save_push_subscription` in a loop with new endpoints, or with malformed keys.
- **Impact:** M. **Likelihood:** L.

### TK006-A6 Script injection through notification and popup text
- **Actor:** Anyone who can write a title (owner, CSRF attacker).
- **Target asset:** The page and the service worker.
- **Goal:** Run script through a title shown in the popup or the notification.
- **Abuse path:** 1) Create a task titled `<img src=x onerror=alert(1)>` with a reminder. 2) The popup inserts it as HTML, or the service worker builds markup or a URL from it.
- **Impact:** H. **Likelihood:** L.

### TK006-A7 Calling without a session or cross-site
- **Actor:** Anonymous client; malicious website.
- **Target asset:** Reminders, subscriptions, the public key, due tasks.
- **Goal:** Read due task titles through `due_reminders`, or subscribe an endpoint.
- **Abuse path:** 1) Call the functions without a cookie, or post cross-site with the owner's cookie.
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Endpoint rules in [reminders.md](../design/reminders.md): `https` only, port 443, no userinfo, no IP literal, host on the push-service allow-list, at most 1024 characters; the push client follows no redirects and has a 10-second timeout. | Refused endpoints are logged (host only); failed sends are logged with status. |
| A2 | A password change (AU007) and the CLI reset (AU008) delete all push subscriptions; at most 10 subscriptions, oldest removed first; 404/410 answers remove a subscription. | Log subscription creation and deletion counts. |
| A3 | The private key is stored only in `instance`, never sent to the browser, never logged, redacted in `Debug`; only the public key has a server function. | Code review; a test that no response contains the private key. |
| A4 | `reminded_for` records the due date a reminder was sent for, committed before anything is sent, and the task is read again right before sending; at most 50 tasks per run; reminders older than 24 hours are marked, not sent; one notification per task per due date. | Log the number sent per run; alert on unusually high counts. |
| A5 | Strict `HH:MM` parser (two ASCII digits each, hour 0–23, minute multiple of 5), `remind_needs_due`, DB `CHECK`s; subscription keys checked as base64url of exact lengths; body size limit; at most 10 subscriptions. | Log `remind_*` and `push_*` error codes only. |
| A6 | Titles only as text nodes in the popup (conventions); the service worker passes the text to `showNotification` as title/body strings (no HTML is rendered there) and builds no URLs from it; it opens only `/`. | Test with a hostile title in the popup markup; review of `sw.js`. |
| A7 | Origin guard on `save_push_subscription`; session required for all four functions (401 without); `due_reminders` and `push_public_key` are read only with `private, no-store`. | Origin rejections and unauthenticated calls logged. |

### Validation checks (tests)
- `remind_at` accepts `00:00`, `07:05`, `23:55` and rejects every value in A5 with `remind_invalid` (or `remind_needs_due` without a due date); nothing is written.
- The scheduler run (called directly with an injected "now" and zone): a task due today with a reminder at a passed time is sent once to every subscription and gets `reminded_for`; a second run sends nothing; a completed task, a task without a reminder, or a future time sends nothing; a reminder over 24 hours old is marked and not sent; after a recurring task moves on, the reminder fires again for the new due date; more than 50 due reminders are spread over runs.
- While a push is being sent, the task can be edited and checked without waiting. A task that is completed, deleted or given another date or time before its turn is not sent; a device that logged out meanwhile gets none of the next reminders; a push that fails or a run that is cut off is not repeated.
- The owner's zone: with `tz=Europe/Stockholm` stored, a 09:00 reminder fires at 08:00 UTC (winter time).
- Endpoint validation: each A1 value is refused with `push_endpoint`; an allow-listed `https` endpoint is stored; malformed keys are `push_keys`; the 11th subscription removes the oldest; a 410 answer from a (fake) push service deletes the subscription.
- A password change and the CLI reset delete all subscriptions.
- No response, page or log line contains the VAPID private key; `push_public_key` returns the public key only with a session.
- `due_reminders` returns only active tasks whose reminder fired in the last 12 hours; a hostile title appears only escaped in the popup markup.
- Without a session all four functions return 401 or redirect and write nothing; `save_push_subscription` with a foreign, `null` or missing `Origin` writes nothing.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
