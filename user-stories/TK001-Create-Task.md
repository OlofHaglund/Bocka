# Create Task

## User Story
As the owner I want to add a task.

As the owner I want on all views be able to create new tasks. In the tasks I should be able to specify the title of tasks. I should be able to click on a calendar icon to specify due date and start date. Both of the dates should be optional to specify.

Where I specify the due date and date I want to be able to specify reoccursion.
I should be able to specify by:
- Due specific days. (Weekly, Monthly, Yearly)
	- Weekly - Specific week days.
		- A button Daily that selects all days.
		- A button Workdays that selects Monday to Friday.
	- Monthly - Specific date, with buttons for the first / last day of month. This so the user doesn't need to handle 30 / 31 days months.
	- Yearly - Specific date.
- Every X days, weeks, months after original due date.
- Due X days, weeks, months after former completion.

### Use Cases

#### Due on specific days.
When weekly is selecte the user might want to have one or multiple weekdays that it repeats.



### Decisions (the developer follows these)
Shared rules are in [task-model.md](../design/task-model.md) (title, dates, limits, storage), [views.md](../design/views.md) (views, prefilled due date, redirect back to the view) and [conventions.md](../design/conventions.md) (single owner, session, Origin check, errors, logging, SQL). Only what is specific to creating a task is listed here.

- **Server function:** `create_task(title: String, due_date: String, start_date: String, view: String)` in `src/tasks/api.rs` (plain `#[server]`, POST form-encoded). The dates are the text of `<input type="date">` (empty means none) and are validated by [task-model.md](../design/task-model.md). `view` is used only for the redirect. The calendar icon opens the date picker for the two date fields; the form layout is in [TK001-create-task.md](../design/TK001-create-task.md).
- **Rate limit (per instance):** at most **20 creations per rolling 60 seconds**, counted from `tasks.created_at` (no extra table). Over the limit: `task_rate`, nothing is written.
- **Atomicity:** total-limit check, active-limit check, rate check and insert run in one transaction that first takes `SELECT 1 FROM instance WHERE id = 1 FOR UPDATE`, so concurrent requests cannot exceed either limit.
- **Result:** success redirects to `/?view=<view>`; failure redirects to `/?view=<view>&error=<code>` (codes: `title_empty`, `title_long`, `title_chars`, `date_invalid`, `date_range`, `date_order`, `task_limit`, `task_total`, `task_rate`, `origin`, `server`). The row is inserted with `completed_at` null.

- **Recurrence** (rules, next-date arithmetic, check behaviour, storage, display): [recurrence.md](../design/recurrence.md). Owner decisions: a checked recurring task moves on to its next due date (no new task); missed occurrences are skipped (the next due date is in the future). A rule repeats "Forever" or "Until" a last day (owner decision).

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK001-A1 Stored XSS through the title
- **Actor:** Anyone with a session (the owner, or someone with a stolen session), or an attacker via CSRF (A4), writing markup into a title.
- **Target asset:** The owner's session (cookie is HttpOnly, but the page can still act as the owner) and the page integrity.
- **Goal:** Run script when the title is rendered (on the list, TK002).
- **Abuse path:** 1) Submit `<script>...</script>`, `<img src=x onerror=...>` or `javascript:` text as the title. 2) The title is stored. 3) It is rendered unescaped (e.g. `inner_html`, an attribute, or a URL) and executes.
- **Impact:** H. **Likelihood:** M.

### TK001-A2 Extra or forged fields in the create call
- **Actor:** Anyone with a session (the owner, or someone with a stolen session).
- **Target asset:** Integrity of the task row (`completed_at`, `public_id`, `id`).
- **Goal:** Set values the form does not offer: a task that is created already completed, a chosen handle or id, or a hidden owner field.
- **Abuse path:** 1) Add extra form fields such as `completed_at=...`, `public_id=...`, `id=1` or `user_id=1`, or call the server function with extra arguments. 2) If the handler binds client fields it does not need, the row is stored with them.
- **Impact:** M. **Likelihood:** L.

### TK001-A3 Creating tasks without a valid session
- **Actor:** Anonymous remote client, or a client with an expired or logged-out cookie.
- **Target asset:** The `tasks` table.
- **Goal:** Create tasks without logging in, or after logout.
- **Abuse path:** 1) POST to the `create_task` URL directly (the page redirect only covers `GET /`). 2) Send no cookie, a garbage cookie or a replayed cookie from a logged-out session. 3) Check whether a row is written or a 500 is returned.
- **Impact:** M. **Likelihood:** M.

### TK001-A4 CSRF: a malicious site creates tasks as the owner
- **Actor:** Malicious website.
- **Target asset:** The owner's list and cap.
- **Goal:** Add attacker-chosen tasks (or fill the cap) in the owner's list.
- **Abuse path:** 1) The owner, logged in, visits an attacker page. 2) The page auto-submits a cross-site form POST to `create_task`. 3) The browser attaches the session cookie (SameSite=Lax blocks most cross-site POSTs, but not same-site attackers, AS-3).
- **Impact:** M. **Likelihood:** M.

### TK001-A5 SQL injection through the title
- **Actor:** Anyone with a session.
- **Target asset:** The whole database (including the password hash in `instance`).
- **Goal:** Read or change data beyond what the form allows, or read the password hash.
- **Abuse path:** 1) Submit `'); DROP TABLE tasks; --` or similar as the title. 2) If the title is concatenated into SQL it executes.
- **Impact:** H. **Likelihood:** L.

### TK001-A6 Oversized, empty, whitespace-only or control-character titles
- **Actor:** Anyone with a session, or a script.
- **Target asset:** Storage, page layout, downstream rendering, integrity of the data.
- **Goal:** Store megabytes of text, store "invisible" tasks (only whitespace or zero-width characters), break the layout with newlines, spoof text direction with bidi overrides, or trigger a 500 with NUL (Postgres rejects `\0` in text).
- **Abuse path:** 1) Submit a 1 MB title, `"   "`, `"\n\n"`, `"\u{200B}"`, `"\u{202E}evil"` or a title with a NUL byte. 2) If unchecked the row is stored (or the insert fails with a 500).
- **Impact:** M. **Likelihood:** M.

### TK001-A7 Task flooding to exhaust storage (no cap)
- **Actor:** Anyone with a session, or a script.
- **Target asset:** `tasks` table size and the size of the list page (TK002-A4).
- **Goal:** Store millions of rows, or make the list page huge.
- **Abuse path:** 1) Log in (or use a stolen session). 2) Loop `create_task` slowly enough to pass the rate limit, for days. 3) Rows accumulate without bound.
- **Impact:** M. **Likelihood:** M.

### TK001-A8 Rapid-fire creation (write load, double submit)
- **Actor:** Script with a valid session, or the owner double-clicking.
- **Target asset:** Database write capacity and the list quality.
- **Goal:** Burst of inserts to degrade the service, or duplicate rows.
- **Abuse path:** 1) Send hundreds of POSTs per second with a valid cookie, concurrently, hoping the check-then-insert race lets them past the limits. 2) Or submit the same form twice.
- **Impact:** L. **Likelihood:** H.

### TK001-A9 Malformed or hostile date input
- **Actor:** Anyone with a session, or a script (or an attacker via CSRF/A4).
- **Target asset:** Database integrity, page integrity, availability of the create form.
- **Goal:** Trigger a 500, store a nonsense date, inject SQL or markup through a date field, or send a huge value.
- **Abuse path:** 1) Post `due_date` or `start_date` as `2026-02-30`, `2026-13-01`, `2026-1-5`, `٢٠٢٦-٠١-٠١` (non-ASCII digits), `0000-01-01`, `99999-01-01`, `+2026-01-01`, `2026-01-01 25:00`, `'; DROP TABLE tasks;--`, `<script>`, a NUL byte, a 1 MB string, or repeated fields (`due_date=a&due_date=b`). 2) If parsing is lenient or the value is echoed or concatenated, a row with a wrong date is stored, an error page leaks, or script runs.
- **Impact:** M. **Likelihood:** M.

### TK001-A10 Dates that break or hide tasks (range and order abuse)
- **Actor:** Anyone with a session, or a script.
- **Target asset:** Correct views (VL001) and date arithmetic (`due_date + 1`, "overdue").
- **Goal:** Make date calculations overflow or fail, or make a task impossible to see through contradictory dates.
- **Abuse path:** 1) Submit a due date of year 5874897 (Postgres maximum) or a BC date, or a start date after the due date, or a start date in year 2100 with no due date. 2) If accepted, comparisons overflow or error in the list query (every page load then returns `server`), or the task is stored in a state the views cannot explain.
- **Impact:** M. **Likelihood:** L.

### TK001-A11 Hostile recurrence input
- **Actor:** Anyone with a session, or a CSRF attacker (A4).
- **Target asset:** Server stability and the task list.
- **Goal:** Make the next-date calculation loop, overflow or panic, or store a rule the code cannot evaluate, so every page load fails.
- **Abuse path:** 1) Post `recur=interval&recur_n=0`, `recur_n=-1`, `recur_n=99999999999`, `recur_n=٣`, `recur_weekday=8`, a weekday list that is unsorted, repeated or huge (`31`, `11`, `1,3`), `recur_day=32`, `recur=yearly&recur_month=2&recur_day=30`, an unknown kind, parameters of another kind, or a rule without a due date. 2) If accepted, a zero interval never advances, a huge one overflows, and a rule the code cannot read breaks the list.
- **Impact:** M. **Likelihood:** L.

### TK001-A12 Runaway or far-future recurrence
- **Actor:** Anyone with a session.
- **Target asset:** Date range invariants (TK001-A10) and CPU.
- **Goal:** Push a due date past 2100-12-31 or make the "first occurrence after today" search walk millions of steps (anchor in 2000, `interval` of 1 day, checked in 2100).
- **Abuse path:** 1) Create a daily rule anchored at 2000-01-01. 2) Check it. 3) A naive loop steps one day at a time; a rule near the range end produces a date the `CHECK` rejects (500).
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Leptos text-node escaping is the only output path for titles: never `inner_html`, never in an attribute, URL or `href`, never in a script or style. Control and format characters are rejected on input (defence in depth). Restrictive Content-Security-Policy (`design/conventions.md`, "Security headers"). | Test that a hostile title renders as escaped text; log rejected titles by length only. |
| A2 | `create_task` has only the parameters listed above; every other column (`completed_at`, `public_id`, `id`, `created_at`) is set by the server or the database default; extra fields are ignored by the framework. | Test that extra form fields are ignored and the row has `completed_at` null and a generated `public_id`. |
| A3 | Resolve the session in the function itself (not only in page middleware); no valid session means redirect to `/login` and no write. Any DB or lookup error is treated as logged out. | Log the count of rejected unauthenticated calls per IP; no 500 for malformed cookies. |
| A4 | `guard()` runs first (`check_origin`); POST only; SameSite=Lax cookie. | Origin rejections already logged with the received Origin; alert on spikes. |
| A5 | Bound parameters only (`sqlx::query(..).bind(..)`), no string-built SQL; DB role without DDL rights in production. | Review check: no `format!` in task SQL; DB error logs. |
| A6 | Validation rules above (trim, non-empty, at most 200 characters, no Cc/Cf characters; joining characters only between two visible characters outside ASCII, [task-model.md](../design/task-model.md)); the DB `CHECK (char_length(title) between 1 and 200)` as second layer; the axum body limit (`main.rs`) rejects huge bodies before parsing. | Log the validation error code; metric on `title_*` errors. |
| A7 | Cap of 500 active and 2000 total tasks per instance, enforced inside the locked transaction; at a cap the request fails with `task_limit` or `task_total` and nothing is changed. | Metric on task count and `tasks` table size; alert on thresholds and on `task_limit` events. |
| A8 | At most 20 creations per rolling 60 s (`task_rate`); the `FOR UPDATE` lock on the `instance` row serialises the requests, so the limits are exact (unlike the login throttle). Submit button is not made unique: a double click creates two tasks. | Log `task_rate` rejections; alert when it is hit repeatedly. |
| A9 | Strict parser: trimmed ASCII text matching `YYYY-MM-DD` with ASCII digits, then a real-date check, then the range check; the dates are bound as parameters (`$n::date` from an already parsed value, never from text); the typed text is never stored, echoed or logged (the page shows the stored date re-formatted); only the first value of a repeated field is used by the framework, and an extra or missing field gives no write or a normal error code; the axum body limit bounds the size. DB `CHECK`s repeat the range. | Log the error code (`date_*`) and length only; metric on `date_*` errors. |
| A10 | Range 2000-01-01 to 2100-12-31 (far from the Postgres `date` limits, so `+ 1 day` and comparisons cannot overflow), start not after due (`date_order`), DB `CHECK`s as second layer. A start date with no due date is valid and shown in All only (views.md). | Same as A9; a test that the list query succeeds for tasks at both range ends. |
| A11 | Strict parser per [recurrence.md](../design/recurrence.md): fixed kind names, ASCII-digit numbers in range, unused parameters must be empty, `recur_needs_due` without a due date; error `recur_invalid` writes nothing; DB `CHECK`s per kind as second layer; the next-date function is total (never panics) and is unit-tested at all boundaries. | Log `recur_*` error codes only; property-style unit tests over many rules and dates. |
| A12 | The next occurrence is computed arithmetically (jump to the right period, then at most a few steps), never by stepping day by day; a result after 2100-12-31 ends the rule (the task is completed normally), so no stored date leaves the range. | Unit tests with an anchor in 2000 and today in 2100; a test that no check produces a 500. |

### Validation checks (tests)
Unit tests (`tasks::validation`):
- `"  buy milk  "` is stored as `"buy milk"`; inner double spaces are kept.
- `""`, `"   "`, `"\t\n"`, `"\u{00A0}"` give `title_empty`.
- 200 characters are accepted; 201 give `title_long`; 200 multi-byte characters (e.g. `"å"` or an emoji, more than 200 bytes) are accepted, so the limit counts characters not bytes.
- `"a\nb"`, `"a\tb"`, `"a\0b"`, `"a\u{7F}b"`, `"\u{200B}"`, `"\u{202E}evil"`, `"\u{2066}x"` give `title_chars`.
- `<script>alert(1)</script>`, `'); DROP TABLE tasks; --` and `"><img src=x onerror=1>` are valid titles and are stored byte-for-byte.
- Dates: `""` and `"  "` mean no date; `2026-11-08` and ` 2026-11-08 ` are accepted; `2000-01-01` and `2100-12-31` are accepted; `1999-12-31` and `2101-01-01` give `date_range`.
- `2026-02-30`, `2026-13-01`, `2026-1-5`, `26-01-01`, `2026/01/01`, `٢٠٢٦-٠١-٠١`, `+2026-01-01`, `2026-01-01T00:00`, `2026-01-01\0`, `<script>`, `'; DROP TABLE tasks;--` give `date_invalid`; a 1 MB string gives `date_invalid` (or is refused by the body limit), never a panic.
- start after due gives `date_order`; start equal to due is accepted; start only or due only is accepted.
- The first failing rule is reported: invalid due date together with a bad start date reports the due date error.

Database tests (like `src/auth/tests.rs`, in `src/tasks/tests.rs`):
- A created task has the trimmed title, a `created_at` and a server-generated `public_id`.
- Extra form fields (`user_id=1`, `id=1`, `completed_at=...`) are ignored: the row has `completed_at` null and its own id.
- No cookie, a malformed cookie, an unknown token, and a token replayed after logout: no row is written and the response redirects to `/login` (no 500).
- Foreign, `null` or missing `Origin`: rejected with `?error=origin`, no row written.
- The 500th active task is created; the 501st returns `task_limit`, the count stays 500. Completed tasks do not count against the 500: with 500 completed tasks a new task is created. With 2000 rows (any state) creating returns `task_total`.
- The 21st creation within 60 s returns `task_rate`; with an injectable clock (or backdated `created_at`) creation works again after 60 s.
- 30 concurrent creations at 490 active tasks end with exactly 500 active rows (the `instance` lock works); 30 concurrent creations on an empty instance end with exactly 20 rows.
- A title containing a NUL byte or 201 characters sent directly to the DB layer is rejected by the `CHECK`/validation and returns `server`/`title_*`, never a panic.
- Redirect on failure carries only the error code: the title is not in the URL, and the log line contains no title text.
- A plain `application/x-www-form-urlencoded` POST (with correct `Origin`) creates the task and redirects to `/?view=<view>`; a failure redirects to `/?view=<view>&error=<code>`; an unknown `view` value redirects to `view=today` and is not echoed.
- Dates are stored: a task created with both dates has them in the DB; with neither, both are null; `completed_at` is null.
- Hostile `due_date`/`start_date` values (list above) sent as form posts: no row written, redirect with the `date_*` code, no 500, and the value is neither in the URL nor in the log line.
- Repeated form fields (`due_date=2026-01-01&due_date=2026-12-31`) and an extra `completed_at=...` or `public_id=...` field: no 500, and `completed_at` stays null and `public_id` is server-generated.
- The create form in the SSR HTML of `/?view=today` has the due date prefilled with today (the `tz` zone), in `tomorrow` with tomorrow, in `all` with no value; a post with the prefilled value is accepted by the normal rules.

- Recurrence: every kind is stored with a valid due date and anchor; the hostile values of A11 each give `recur_invalid` or `recur_needs_due` and write nothing; a rule with parameters of another kind is refused; a daily rule anchored in 2000 checked with "today" in 2100 returns quickly and ends the rule instead of a date after 2100-12-31.
- Weekdays: `135` is stored and moves to the nearest of its days; `1234567` is every day and `12345` skips the weekend; `0`, `8`, `31`, `11`, `1,3`, `1 3`, non-ASCII digits and a 1 MB string give `recur_invalid` and write nothing; a rule on several weekdays survives backup and restore, and delete and undo; a backup with a bad `weekdays` list is refused.
- Last day (`recur_until`, [recurrence.md](../design/recurrence.md) "Forever or until"; A11, A12): stored, shown in the detail view and the row text, changed and removed; changing only it keeps the anchor, the undo dates and the completed-today state; a malformed or out-of-range date, or one without a kind, is `recur_invalid` and writes nothing; a check whose next date is the last day moves on, one day later completes the task; every kind; with a pause, a delay, the undo of a deleted task, templates (none) and backup and restore.
- The Repeat and Remind me lists are not restored by the browser (`autocomplete="off"`).
- Unit tests of the next-date function: weekly, monthly day 31 in February/April, first/last of month, yearly 29 February in non-leap years, interval months from 31 January (no drift), after completion, skipping missed occurrences, completing early (before the due date).

Browser behaviour (rendering tests where the server HTML decides it; otherwise a review check):
- Escape closes an open month calendar only, in the create form and in a dialog, whose input stays; the next Escape closes what is around it. A click on the label of a date field opens its calendar, the next one closes it (browser test).
- When the list is loaded again, the open date popover and month calendar stay open; they are closed after a create and in another view (browser test).
- The date popover is closed by a press outside it and by Escape, keeps the chosen dates, repeat and reminder, and submits nothing; a press inside an open month calendar does not close it (TK001-create-task.md).
- Mobile (at most 700px): the page has the "+" button (`aria-label="Create new task"`, `aria-expanded="false"`) and the stylesheet hides the create form at that width until it is opened; above 700px the form is shown and the button hidden; without JavaScript the form is shown.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
