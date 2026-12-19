# Create View
## User Story
As the owner I want to be able to create a view based on the following things.
- Tags
- Start date
- Due date
- Date into the future


### Owner decisions
- "Date into the future" is a rolling window: when creating the view the owner chooses due date or start date, plus a number of days.
- The owner specifies whether the view's conditions combine with AND or OR.

### Decisions (the developer follows these)
What a custom view is (conditions, the combination setting, storage, evaluation, name rules, limits, errors) is in [views.md](../design/views.md) ("Custom views"); tags in [tags.md](../design/tags.md); the dialog in [conventions.md](../design/conventions.md) ("Dialogs and auto-save"); the pane and prefill in views.md. Only what is specific to this story is listed here.

- **Server function:** `create_view(name, match_mode, tags, start_from, start_to, due_from, due_to, window_basis, window_days)` in `src/tasks/api.rs` (plain `#[server]`, all parameters `String`, so that parsing and every error code stay under our control: `match_mode` is `all` or `any`; `tags` is up to 10 tag handles separated by spaces; the four dates are the date field texts, empty is none (the range conditions, views.md); `window_basis` is `due`, `start` or empty; `window_days` is the text of an integer or empty). It returns the new view's `{ id, name }` or an error code, with no redirect; the dialog then goes to `/?view=custom:<id>`.
- **Order inside:** `guard()`, session via `session::authenticate`, then validation (name, mode, window, dates and their order, tags: format, count, duplicates collapsed), at least one condition, then the `instance`-locked transaction: tag handles resolved with `public_id = $1` (any miss is `tag_gone` for the whole call), `view_limit`, `view_rate`, insert view, insert links. Nothing is written on any error.
- **Dialog (AS-39):** "Create new View" in the pane opens a dialog with: a name, a tag select (the same select list and "+" behaviour as in the detail view, but only choosing existing tags: no tag is created here), a start date range and a due date range, each with a from and a to date (the app's calendar, both optional), "date into the future" (a choice of due date or start date and a number of days), and a choice "Match all" or "Match any" (default all), with a Create button. The dialog shows an error text next to the form and keeps the input.
- **A view cannot be edited or deleted** (no story); see GAP-53.
- **List and pane:** `list_tasks` returns the custom views (name and handle) for the pane.
- **Not created here:** no view uses a tag by name, no condition is free text, and no condition type exists beyond the four above.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### VL002-A1 Naming a view or tag the server never issued
- **Actor:** Anyone with a session (the owner, or someone with a stolen session).
- **Target asset:** Custom views and tags, and the handle scheme that hides database ids.
- **Goal:** Probe which handles exist, or get a 500 or a bad link, by sending names the server never issued.
- **Abuse path:** 1) Guess a view handle or tag handle, or send a number, a database id or a malformed value. 2) Request `view=custom:<handle>`, or send the tag handle in `create_view`'s `tags`. 3) If a number is accepted as an id, a lookup miss gives a different answer by kind, or the new view is stored with a missing tag, existence leaks or the data is wrong.
- **Impact:** L. **Likelihood:** L.

### VL002-A2 CSRF: a malicious site creates views as the owner
- **Actor:** Malicious website.
- **Target asset:** The owner's view list and its 20-view limit (views cannot be deleted).
- **Goal:** Fill the owner's views so they cannot create their own, or add misleading names.
- **Abuse path:** 1) The owner, logged in, visits an attacker page. 2) The page auto-submits cross-site POSTs to `create_view` with no tags (no handle is needed). 3) The cookie is attached unless SameSite=Lax blocks it (not against same-site attackers, AS-3).
- **Impact:** M. **Likelihood:** L.

### VL002-A3 Calling without a valid session
- **Actor:** Anonymous client, or one with an expired or logged-out cookie.
- **Target asset:** The `views` table and view contents.
- **Goal:** Create a view, or open one, with no login.
- **Abuse path:** 1) POST to `create_view` directly or request `/?view=custom:<uuid>` with no, garbage or replayed cookie. 2) See whether a row is written or data is returned.
- **Impact:** M. **Likelihood:** M.

### VL002-A4 SQL injection through view conditions
- **Actor:** Anyone with a session, or a script.
- **Target asset:** The database.
- **Goal:** Run SQL through any condition: the name, tags, dates, basis, days, mode, or the stored values read back later when the view is evaluated.
- **Abuse path:** 1) Send `window_basis='due; DROP TABLE tasks'`, `window_days='1; select pg_sleep(60)'`, `match_mode='all OR 1=1'`, a date `2026-01-01'; --`, tag handles with quotes, a name with `'; DROP TABLE views;--`. 2) Open the view afterwards. 3) If the stored value is pasted into a SQL text at evaluation (the second-order case), or validation is skipped, SQL runs.
- **Impact:** H. **Likelihood:** L.

### VL002-A5 Stored XSS through the view name
- **Actor:** Anyone with a session (writes the name), or a CSRF attacker.
- **Target asset:** Page integrity.
- **Goal:** Run script through the name in the pane (every page), the dialog, or an error text.
- **Abuse path:** 1) Create a view named `<script>alert(1)</script>`, `<img src=x onerror=...>` or `" onmouseover=...`. 2) The name is put in `inner_html`, an attribute (`title`, `aria-label`, `href`, `id`), or the page title. 3) Script runs on every page load, since the pane is on every page.
- **Impact:** H. **Likelihood:** L.

### VL002-A6 View name or tag name reflected into a URL
- **Actor:** Anyone with a session, or an attacker who crafts a link.
- **Target asset:** Redirect and URL integrity, logs.
- **Goal:** Get the name into a URL, a redirect target, or a log line, or make a name act as the identifier.
- **Abuse path:** 1) Create a view named `javascript:alert(1)` or `../../login`. 2) A link `?view=<name>` or a redirect after creation uses it, or the name is logged. 3) The name is followed as a URL or leaks in the log or the `Referer`.
- **Impact:** M. **Likelihood:** L.

### VL002-A7 Flooding views, and name races
- **Actor:** Script with a valid session.
- **Target asset:** Storage, pane size, the owner's ability to create views.
- **Goal:** Create thousands of views, or duplicates with the same name (also in different case), or crash with a unique-violation 500.
- **Abuse path:** 1) Call `create_view` in a loop, with 30 concurrent calls and the same name in different case (`Work`, `work`, `WORK`, `İstanbul`/`istanbul`). 2) Count views, check for duplicates and 500 responses. 3) Note that nothing can delete them (GAP-53).
- **Impact:** M. **Likelihood:** M.

### VL002-A8 Expensive view queries
- **Actor:** Script with a valid session.
- **Target asset:** Database and CPU.
- **Goal:** Slow the service with a view whose evaluation is costly or whose page is loaded in a loop.
- **Abuse path:** 1) Create a view with 10 tags, both dates and a window of 365 (or `2147483647`) days, in `any` or `all` mode. 2) Load it thousands of times in parallel. 3) If days drive a series, a join explodes or no limit applies, the database is slow.
- **Impact:** L. **Likelihood:** M.

### VL002-A9 Invalid, malformed or empty conditions
- **Actor:** Anyone with a session, or a script.
- **Target asset:** Data integrity and the correctness of what a view shows.
- **Goal:** Store a view with no condition (shows everything and hides the intent), a window with no basis, days of 0, a negative, a huge or non-numeric number, a range whose from date is after its to date, an out-of-range date, an unknown mode, more than 10 tags or the same tag twice.
- **Abuse path:** 1) Send each of these. 2) Look at what is stored and what the view shows, and at 500 responses.
- **Impact:** M. **Likelihood:** M.

### VL002-A10 Window and dates shifted by the time zone cookie
- **Actor:** The owner, or script on a same-site subdomain (AS-3).
- **Target asset:** Correctness of "today" inside a window view.
- **Goal:** Shift the rolling window by up to 26 hours, or trigger a 500 through the zone.
- **Abuse path:** 1) Send the `tz` cookie with a hostile or distant zone. 2) Open a window view. 3) See which tasks appear.
- **Impact:** L. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | View handle: random UUID, parsed strictly; every lookup is `public_id = $1`; a number or database id is never accepted; unknown and malformed give Today with the same response; `create_view` resolves every tag handle and fails as a whole (`tag_gone`) on a miss; the foreign keys `view_tags(view_id) -> views(id)` and `view_tags(tag_id) -> tags(id)` are the second layer. | Tests below; warning on `tag_gone`/unknown view handle. |
| A2 | `guard()` first; POST only; SameSite=Lax; the 20-view and 5-per-minute limits bound the harm; no delete exists (GAP-53). | Origin rejections logged; log `view_limit`/`view_rate`. |
| A3 | `session::authenticate`: none writes nothing and returns `unauthenticated`; `list_tasks` is 401 without a session; the page redirects to `/login`. | Log unauthenticated calls per IP; no 500. |
| A4 | Conditions are typed columns (enums, `date`, `int`, UUID links), validated before the insert and constrained by `CHECK`s; the evaluation SQL is **fixed text** that reads the stored columns itself; no `format!` or string concatenation in view code; every request value is a bound parameter; `match_mode` and `window_basis` are parsed into enums and stored through bound text, not interpolated; the name is only data. | Code review: no `format!`/`concat!` of request or stored values into SQL except fixed literals; tests below. |
| A5 | The name is a text node in the pane, the dialog and messages; no name in `href`, `title`, `aria-label`, `id`, `inner_html` or the document title; name has no control or format characters. | Rendering tests with hostile names in the pane and the dialog (below). |
| A6 | The URL identifies a view by its handle only; names are never in a URL, redirect or log (logs hold ids and lengths); the creation result carries the handle and the dialog navigates to `/?view=custom:<uuid>`. | Test that no response, URL or redirect contains a name. |
| A7 | 20 views and 5 per minute, checked under the `instance` lock; `UNIQUE (name_key)` decides name races and a violation is mapped to `view_name_taken`; 10 tags per view. | Log `view_limit`, `view_rate`, `view_name_taken`; metric on view count. |
| A8 | Window of at most 365 days, used only in `BETWEEN today AND today + N`, never as a series; 10 tags; fixed queries with `LIMIT 500`; at most 2000 tasks; indexes on `task_tags(tag_id)` and `view_tags(view_id)`; ingress rate limit (optional, [deployment.md](../design/deployment.md)). | Slow-query log over 200 ms (TK002). |
| A9 | One validator (`tasks::custom_views::validate_view`) for all parameters: strict parsing (`window_days` is 1 to 5 ASCII digits, value 1 to 365; `match_mode`/`window_basis` exact lowercase), at least one condition (`view_empty`), basis and days both or neither (`view_window`), date rules of the task model and from not after to in each range (`date_order`), 10 distinct tags (`view_tags`), name rules; database `CHECK`s repeat the ranges. | Unit and database tests of every value (below). |
| A10 | Zone allow-list and `UTC` fallback (conventions); the zone is a bound parameter; the cookie only shifts the owner's own view (GAP-41). | Zone tests (VL001). |

### Validation checks (tests)
Unit tests (`tasks::custom_views`):
- Names: `""`, whitespace only, 51 characters, newline, NUL, U+202E, U+200B are `view_name_empty`, `view_name_long` or `view_name_chars`; 50 characters and padded names (trimmed) are accepted.
- `window_days`: `""` with a basis, `0`, `-1`, `366`, `1e3`, `１０` (fullwidth), `7 `, `2147483647`, `99999999999`, `'; select pg_sleep(60)` are `view_window`; `1`, `7`, `365` are accepted; a basis without days, or days without a basis, is `view_window`; basis `Due`, `x`, `due; --` is `view_window`; `match_mode` `ALL`, `xor`, `all OR 1=1`, empty is `view_mode`.
- No condition at all is `view_empty`; 10 tags are accepted, 11 are `view_tags`; the same handle twice counts once; a range with from after to is `date_order` (start and due ranges each); `2026-02-30`, `1999-12-31`, `2101-01-01` are `date_invalid` or `date_range`.

Database tests (in `src/tasks/tests/views.rs`; time and zone as in the VL001 tests):
- **Semantics with `all`:** a task with tags A and B, due D, start D-1: a view of tags A and B and due date D matches it; adding the condition start range D to D (the task starts D-1) no longer matches it; a task with A only does not match the A+B view. **With `any`:** the same tag A+B view matches a task with A only; the due-date condition alone matches only tasks due that day; mixing a tag and a date matches a task that meets either.
- **Window:** with today = D: basis `due`, 7 days matches tasks due D, D+3 and D+7, and does not match D-1 (overdue), D+8, or a task without a due date; basis `start` does the same on start dates; N = 365 works; the window moves when today moves (two zones near midnight). A task completed today with the same conditions is in `completed`; one completed yesterday is in neither; a completed task is not in `active`.
- **Ranges:** a due range with only `from` D matches tasks due on or after D (and none without a due date); only `to` D matches on or before D; from D to D matches exactly D; the same for the start range; the bounds are inclusive; a task without that date never matches the range.
- **No implicit rules:** a view with only a tag shows a task with a future start date and a task with no dates.
- Handle: `custom:<own handle>` shows the view's tasks; `list_tasks` returns the view's name for the pane; a view with 500 matching tasks returns 500 rows.
- **Unknown handle:** `custom:<valid UUID that no view has>` gives the same result as `view=zzz` (Today); `custom:1`, `custom:<db id of an existing view>`, `custom:{uuid}`, `CUSTOM:<uuid>`, a 1 MB value, `custom:'; DROP TABLE views;--`, repeated `view=` in the page URL behave as Today with no 500 (sent to `list_tasks`, a 1 MB or repeated `view=` gives 400). `create_view` with a valid UUID that no tag has: `tag_gone`, no row written (also when the other tags exist). A direct insert into `view_tags` with a view id or tag id that does not exist is rejected by the foreign key.
- **Injection:** the hostile values in the unit tests above, sent to `create_view`, are rejected with their codes and write nothing; a name `'; DROP TABLE views;--` is stored as text, the view lists and evaluates normally, and `views`, `tasks`, `tags` exist after opening it.
- **Limits:** the 21st view is `view_limit`; the 6th view in a minute is `view_rate`; 30 concurrent creates at 19 views end with exactly 20; 30 concurrent creates of `Work`/`work`/`WORK` end with one view, the rest `view_name_taken`, and no 500.
- **Atomic:** a failing create (bad tag handle, `view_limit`, a bad date) leaves no view and no link.
- A view that uses a tag keeps the tag when the last task link of that tag is removed (TA001).
- No cookie, garbage cookie, replayed after logout, expired: `create_view` writes nothing and `list_tasks` is 401. Foreign, `null` or missing `Origin`: `origin`, nothing written.
- Redirects after create or check in a custom view go to `/?view=custom:<canonical uuid>`, hostile `view` input never reaches the redirect.
- The prefill of a create from a view (views.md) is checked by the normal rules: a tampered date or an unknown tag handle is rejected by `create_task` (`date_*`, `tag_gone`).
- `Cache-Control: private, no-store` on `/?view=custom:<uuid>`.

Rendering tests (SSR HTML and component tests):
- The pane lists the three default views and then the custom views, each as `<a href="/?view=custom:<uuid>">` with the name as a text node and `aria-current="page"` on the current one. The "Create new View" button is enabled, opens the dialog, and sits in no `<form>` that submits elsewhere; Pinned Views stays an empty list.
- A hostile name (`<script>alert(1)</script>`, `" onmouseover=x x="`, `javascript:alert(1)`) is escaped text in the pane, the dialog and messages, in no attribute, `href`, `id` or the page title, and in no URL.
- The create-view dialog form has a Create button, a name, tag select, two date fields, window basis and days, and Match all/any (server-rendered markup). `scripts/browser-test.py` creates a view with a name and a tag in a browser; the dates, the window and Match any are not tested automatically in a browser.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
