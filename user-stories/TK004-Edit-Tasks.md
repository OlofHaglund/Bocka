# Edit Tasks

## User Story
As the owner I want to be able to edit my tasks. When I click on a task it should open a detail view of the task where I can change all relevant fields to the task.


### Owner decisions
- Clicking a task opens a detail view where all relevant fields can be changed. It is a pop-up dialog.
- Changes in the detail view save automatically (each field when you leave it or pick a value), with no Save or Cancel buttons.

### Decisions (the developer follows these)
Shared rules are in [task-model.md](../design/task-model.md) ("Editing a task": which functions, order, dates together, last write wins), [conventions.md](../design/conventions.md) ("Dialogs and auto-save", text rendering, handles, Origin check), [views.md](../design/views.md) (the row: the title button and the checkbox) and [tags.md](../design/tags.md) (tags in the title and the detail view). Only what is specific to this story is listed here.

- **Opening:** the title of a row is a `<button type="button">`, outside the checkbox's label. Clicking it opens the dialog for that task (active and completed rows alike). Only the checkbox ticks a task (AS-24). The dialog loads the task with `get_task_detail(task: String)` (read-only, checks the request's `Option<Authenticated>` like `list_tasks`: none is status 401 and no rows; a malformed or unknown handle is `task_gone`, the same in both cases).
- **Fields (AS-25):** title, description (TK005), due date, start date (both with the app's calendar, `src/pages/date_picker.rs`, shown as in task-model.md), tags (TA001), and a completion checkbox that calls the existing `set_task_completed`. Nothing else is editable.
- **Server functions** (plain `#[server]`, in `src/tasks/api.rs`): `update_task_title(task, title)` and `update_task_dates(task, due_date, start_date)`, with the order and rules in task-model.md. The title function applies the tag split of tags.md: `#word` tokens in the saved title become tags **added** to the task (existing ones are kept) and are removed from the saved title; the dialog then shows the cleaned title and the new chip (AS-28). A title that has only tags is `title_empty`.
- **Result:** `TaskDetail { id, title, description, due_date, start_date, tags, completed }` or an error code (codes: `title_*`, `tag_*`, `date_*`, `task_gone`, `origin`, `unauthenticated`, `server`). `TaskView` (list row) gains `tags`; the description is only in `TaskDetail`.
- **Row markup:** the checkbox gets its name through `aria-labelledby` pointing to the title button's id (built from the handle).
- **Not limited by a rate limit**.

- **Recurrence** is edited in the date picker of the detail view and saved together with the dates by `update_task_dates` ([recurrence.md](../design/recurrence.md)); the same validation and abuse cases as TK001-A11 and TK001-A12 apply.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK004-A1 Naming a record the server never issued (guessed or database-id handles)
- **Actor:** Anyone with a session (the owner, or someone with a stolen session).
- **Target asset:** Titles, descriptions, dates and tags, and the handle scheme that hides database ids.
- **Goal:** Read or change tasks through `get_task_detail`, `update_task_title` or `update_task_dates` by inventing names instead of using issued handles, or learn which handles exist.
- **Abuse path:** 1) Invent or guess a handle (UUID, sequential number, database id), adding fields such as `user_id=1`. 2) Call the three functions with it. 3) If a number or malformed value is accepted as an id, or the answer differs between kinds of miss, data is returned or changed, or the existence of rows leaks.
- **Impact:** M. **Likelihood:** L.

### TK004-A2 CSRF: a malicious site edits tasks as the owner
- **Actor:** Malicious website.
- **Target asset:** The owner's task titles and dates.
- **Goal:** Rename, redate or empty tasks.
- **Abuse path:** 1) The owner, logged in, visits an attacker page. 2) The page auto-submits a cross-site POST to `update_task_title` or `update_task_dates`. 3) The browser attaches the cookie (SameSite=Lax blocks most such POSTs, but not same-site attackers, AS-3). The attacker also needs a valid handle.
- **Impact:** M. **Likelihood:** L.

### TK004-A3 Calling without a valid session
- **Actor:** Anonymous client, or one with an expired or logged-out cookie.
- **Target asset:** The `tasks` table and task details.
- **Goal:** Read or change a task with no login, or after logout.
- **Abuse path:** 1) POST to the function URL (or GET `get_task_detail`) directly, with no cookie, a garbage cookie, or one replayed after logout. 2) See whether data is returned, a row changed, or a 500 comes back.
- **Impact:** M. **Likelihood:** M.

### TK004-A4 Stored XSS through the title (row, dialog, title input)
- **Actor:** Anyone with a session (writes the title), or CSRF attacker.
- **Target asset:** Page integrity, the owner's session.
- **Goal:** Run script through a title placed in markup: the row's title button, the checkbox name, the dialog's title field, the status line or an error text.
- **Abuse path:** 1) Save a title such as `" onfocus=alert(1) autofocus x="` or `<img src=x onerror=...>` through the dialog. 2) A new place (title button, `value` attribute of the dialog input, `aria-label`, `title`, the hidden-label for the checkbox) puts it in an attribute or `inner_html`, or hydration treats it differently from SSR. 3) The script runs when the row or dialog renders.
- **Impact:** H. **Likelihood:** L.

### TK004-A5 Invalid values saved through auto-save
- **Actor:** Anyone with a session, or a script.
- **Target asset:** Data integrity (titles, dates), page stability.
- **Goal:** Store an empty title, a title over 200 characters or with control/bidi characters, a malformed or out-of-range date, or a start date after the due date, in particular by saving the two dates in two separate calls that each look valid against the old stored value.
- **Abuse path:** 1) Call `update_task_title` with `""`, `"   "`, 1 MB, `"a\nb"`, a NUL or U+202E. 2) Call `update_task_dates` with `2026-02-30`, `0001-01-01`, `２０２６-११-०८`, or due before start. 3) Check the stored values and look for a 500.
- **Impact:** M. **Likelihood:** M.

### TK004-A6 Races and lost updates in auto-save
- **Actor:** Impatient owner, two browser tabs, script.
- **Target asset:** Consistency of a task's fields and its completion state.
- **Goal:** Make an older save overwrite a newer one, get a mixed state (half of a date change), or have an edit change completion (move a task into "completed today" or out of it).
- **Abuse path:** 1) Save the same field twice quickly, or from two tabs, with answers arriving out of order. 2) Edit a task while another request checks or unchecks it. 3) Look at the final title, dates and `completed_at`.
- **Impact:** L. **Likelihood:** H.

### TK004-A7 Flooding the edit functions
- **Actor:** Script with a valid session.
- **Target asset:** Database and server CPU.
- **Goal:** Slow the service by saving in a loop (also with the largest allowed values).
- **Abuse path:** 1) Call `update_task_title` or `update_task_dates` thousands of times in parallel, alone or against one task. 2) Each call costs a session lookup and one row update (a title edit with tags also takes the `instance` lock).
- **Impact:** L. **Likelihood:** M.

### TK004-A8 Malformed handles and a handle oracle
- **Actor:** Anyone with a session, or a script.
- **Target asset:** Server stability, the handle scheme.
- **Goal:** Learn from different responses which kind of miss occurred, trigger a 500, or inject SQL through the handle.
- **Abuse path:** 1) Send `task=` with `""`, 1 MB, `'; DROP TABLE tasks;--`, an uppercase or brace-wrapped UUID, a number, or a random valid UUID, to each function. 2) Compare responses, status and timing with those for each other.
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Handle is a random UUID and only a name: every read and write filters on `public_id = $1`, parsed strictly as a UUID; a number or database id is never accepted; no function takes another identity argument, extra fields are ignored; no database id reaches the browser; `get_task_detail` answers `private, no-store`. Malformed and unknown give the same `task_gone`. | Tests below; warning on `task_gone`; alert on many. |
| A2 | `guard()` first in every `update_*` function (`check_origin`); POST only; SameSite=Lax; the attacker also needs a valid handle. | Origin rejections logged; alert on spikes. |
| A3 | Writes: `session::authenticate`, no valid session writes nothing and returns `unauthenticated` (`/login` for the page). `get_task_detail` checks `Option<Authenticated>`: `None` is 401 and no data. Lookup errors count as logged out. | Log unauthenticated calls per IP; no 500 for malformed cookies. |
| A4 | Title only as a text node (button text; checkbox named by `aria-labelledby` to an id built from the handle); dialog input filled through the element's property, not an attribute string; no title in `aria-label`, `title`, `value` attributes, URL or `inner_html`; the status line shows only texts from the messages module. | Rendering tests with hostile titles in row and dialog (below); code review: no title in an attribute. |
| A5 | Same validation functions as create (task-model.md); dates validated together from the request values, never against stored ones; database `CHECK`s as second layer (length, range, `start_date <= due_date`); an error writes nothing and returns the code. | Unit and database tests of every hostile value (below); no 500. |
| A6 | Each function is one atomic statement or transaction; no edit function touches `completed_at` or `created_at`; the browser sends one save per field at a time, in order; last write wins is accepted (owner decision, [task-model.md](../design/task-model.md)). | Concurrency tests (below). |
| A7 | Body size limit; one own row per call; title tags take the `instance` lock, so tag limits hold; ingress rate limit (optional, [deployment.md](../design/deployment.md)); accepted without a limit in the app. | Slow-query log over 200 ms; count of edit calls in the log (no text). |
| A8 | The handle is parsed as a UUID first (`8-4-4-4-12`, case-insensitive); anything else is `task_gone` with no query; the value is bound, never concatenated; same response and log line for every kind of miss; body limit bounds sizes. | Response-equality tests; no `format!` in task SQL (code review). |

### Validation checks (tests)
Database tests (in `src/tasks/tests/edit.rs`):
- Update title, then dates: the stored fields change, `completed_at`, `created_at`, `public_id` and the other fields do not; `updated_at` moves.
- **Unknown handle:** `get_task_detail`, `update_task_title` and `update_task_dates` with a valid UUID that no task has (also with an extra `user_id=1` field): result `task_gone`, nothing returned or changed; the response and log line equal those for a malformed handle. `task=1` and `task=<db id of an existing task>` give `task_gone`.
- Malformed handles (`""`, `"x"`, 1 MB, `'; DROP TABLE tasks;--`, braces, trailing NUL) on every function: `task_gone`, no 500, no write, `tasks` still exists. The uppercase form of an existing task's valid UUID is accepted.
- No cookie, garbage cookie, replayed after logout, expired: nothing changed and nothing returned (status 401 for `get_task_detail`, `unauthenticated` for writes). Foreign, `null` or missing `Origin`: error `origin`, nothing changed.
- Title: `""`, whitespace only, 201 characters, newline, NUL, U+202E, U+200B give `title_empty`, `title_long` or `title_chars` and leave the title unchanged; 200 characters and surrounding whitespace (trimmed) are accepted.
- Dates: `2026-02-30`, `1999-12-31`, `2101-01-01`, fullwidth and Devanagari digits, `2026-1-5`, due before start each fail with `date_invalid`, `date_range` or `date_order` and change nothing. Saving due earlier than the stored start (while sending the start the same) is `date_order`; sending an empty start with that due is accepted; clearing both clears both.
- A completed task can be edited; its `completed_at` is unchanged. A task completed yesterday does not move to today by an edit. An edit during 20 concurrent check/uncheck calls ends consistent (title and dates are the last written; `completed_at` null or not null) with no 500.
- 20 concurrent `update_task_title` calls with different titles leave exactly one of them, never a mix; a later sequential call wins.
- Typing `#word` in a saved title: the tag is added and the title is stored without it (tags tests in TA001).

Rendering tests (SSR HTML and component tests):
- Each row has the title as a button text node, a checkbox with `aria-labelledby` equal to that button's id and no title in any attribute; hostile titles (`" onfocus=alert(1) x="`, `<script>`, `<img onerror=...>`) are escaped in the row and in the dialog (field content and status line), and appear in no attribute.
- The title button is not inside the checkbox's `<label>`; clicking the checkbox ticks and does not open the dialog; clicking the title opens the dialog and does not tick (browser test, `scripts/browser-test.py`).
- The dialog has no Save or Cancel button; no task handle appears in the URL while it is open.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
