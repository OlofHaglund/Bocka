# List Tasks

## User Story
As the owner I want to see my tasks on the home page (`/`), newest first, below the create form (TK001). For tasks that are overdue, the date should be in red color.

### Decisions (the developer follows these)
Shared rules are in [task-model.md](../design/task-model.md) (title, dates, limits, storage), [views.md](../design/views.md) (which tasks each view shows, the completed area, the URL), and [conventions.md](../design/conventions.md) (single owner, errors, showing text, handles, time zone, caching). The row layout is in [TK002-task.md](../design/TK002-task.md). Only what is specific to listing tasks is listed here.

- **Where:** the home page `/` renders the left pane (VL001), the create form, and the list of the current view, with no header ([Home-Screen.md](../design/Home-Screen.md)). Logged-out `GET /` already redirects to `/login` (`middleware::page_redirect`).
- **Server function:** `list_tasks(view: String) -> Result<TaskList, ServerFnError>` in `src/tasks/api.rs`, with `TaskList { today: String, active: Vec<TaskView>, completed: Vec<TaskView> }`. It is read-only. `view` is parsed with the whitelist in [views.md](../design/views.md) (unknown: Today); the time zone comes from the `tz` cookie (conventions).
- **Queries:** two fixed queries, with no owner filter (one owner, conventions), with the view's date predicate from [views.md](../design/views.md) written out in SQL, using today/tomorrow computed as `(now() AT TIME ZONE $tz)::date`. Active: `completed_at IS NULL`, `ORDER BY created_at DESC, id DESC LIMIT 500`. Completed: `completed_at` on today's date in the zone, `ORDER BY completed_at DESC, id DESC LIMIT 500`. The SQL `LIMIT 500` equals the active cap and is kept as an independent safety bound.
- **Ordering:** newest first (`created_at DESC`, tie-break `id DESC`).
- **No pagination and no search:** the only filtering is the view's rule. At most 500 active and 500 completed tasks are returned and rendered in one page. Worst case size is 1000 x 200 characters, about 200 to 800 KB of HTML (accepted, GAP-36).
- **View model:** `TaskView { id, title, due_date, start_date }`, dates as `YYYY-MM-DD` or none. `id` is the task's **handle** (`public_id`, see conventions), needed by the checkbox (TK003). The internal database `id` is never sent, and there are no task URLs. `created_at` is no longer sent (the row design does not show it).
- **Rendering:** an ordered list of `<li>`, each a row as in [TK002-task.md](../design/TK002-task.md) and "What a row shows" in [views.md](../design/views.md). The handle is only in the checkbox form's hidden field, not in any URL or visible text. The title is the text of a `<button>` that opens the detail view (TK004), outside the checkbox's label; the checkbox is named by `aria-labelledby` pointing to that button's id (no `aria-label` or `title` attribute with the title). Tags are shown in the row as links ([tags.md](../design/tags.md)). Titles are shown in a single line with CSS wrapping (`overflow-wrap: anywhere`), so a 200-character word without spaces does not break the layout.
- **Empty list:** a short "No tasks yet" text, no error.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK002-A1 Reading the list without being the owner (client-chosen scope)
- **Actor:** Anyone with a session, or an anonymous client.
- **Target asset:** Task titles (private data).
- **Goal:** Get task rows or tag and view names by passing arguments instead of logging in, or learn which handles exist.
- **Abuse path:** 1) Call `list_tasks` with extra arguments such as `user_id=1`, `all=true` or a tampered id, or choose odd `view` values. 2) If the handler lets a client value replace the session check, or the answer differs for unknown handles, data or information comes back. 3) Also try guessing task handles (random UUIDs, see TK003-A6).
- **Impact:** H. **Likelihood:** L.

### TK002-A2 Stored XSS when the title is rendered
- **Actor:** Anyone with a session (writes the title via TK001), or an attacker whose task was created by CSRF.
- **Target asset:** The owner's session and page integrity.
- **Goal:** Run script in the viewer's browser when the list is shown.
- **Abuse path:** 1) A title with markup or `javascript:` text is stored (TK001-A1). 2) The list renders it with `inner_html`, in an attribute, or as an `href`. 3) The script runs on `/` with the owner's privileges. Hydration must not re-render the title differently from SSR.
- **Impact:** H. **Likelihood:** M.

### TK002-A3 Reading tasks without a session
- **Actor:** Anonymous remote client, or a client with an expired or logged-out cookie.
- **Target asset:** The task list.
- **Goal:** Get task data with no valid login.
- **Abuse path:** 1) Call the `list_tasks` server function URL directly (the page redirect protects only `GET /`). 2) Use no cookie, a garbage cookie, or a cookie replayed after logout. 3) Check whether rows or a 500 are returned.
- **Impact:** H. **Likelihood:** L.

### TK002-A4 Unbounded or slow list response
- **Actor:** The owner with many tasks, or a script that created many (TK001-A7).
- **Target asset:** Server memory, CPU and DB; availability of `/`.
- **Goal:** Make `/` huge or slow, so the owner (or the server) is effectively denied service.
- **Abuse path:** 1) Fill the list up to the cap (500 tasks of 200 characters). 2) Reload `/` repeatedly, in parallel. 3) If the query has no limit or no usable index, each load reads and renders everything.
- **Impact:** M. **Likelihood:** M.

### TK002-A5 Exposure through caches, back button or shared devices
- **Actor:** The next person on a shared browser or device, a shared proxy, or an attacker with access to a CDN/ingress cache.
- **Target asset:** A rendered list of tasks.
- **Goal:** See the owner's list after logout, or without logging in.
- **Abuse path:** 1) The owner views `/` and logs out. 2) A cacheable response, or the browser history/back button, shows the list to the next person. 3) Or a shared cache serves the owner's page to anyone, because the URL `/` is the same.
- **Impact:** M. **Likelihood:** L.

### TK002-A6 Information leaks through errors, logs and identifiers
- **Actor:** Anyone with a session, or someone reading logs.
- **Target asset:** Task content and DB internals.
- **Goal:** Learn task content, ids or counts from places that should not show them.
- **Abuse path:** 1) Trigger errors and read the response for SQL text or row data. 2) Read the server log for titles. 3) Use sequential ids to infer how many tasks exist.
- **Impact:** L. **Likelihood:** L.

### TK002-A7 Misleading overdue marker
- **Actor:** The app (design bug), or a script on a sibling subdomain that sets the `tz` cookie (AS-3).
- **Target asset:** The owner's trust in which tasks are late; accessibility.
- **Goal:** (Accidental or forced) tasks shown as overdue when they are not, or the reverse; the marker unreadable or only conveyed by colour.
- **Abuse path:** 1) Set a far-off `tz` zone so "today" moves a day. 2) Or a completed task, a task due today or a start date gets the red style. 3) A screen reader user gets no hint at all.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Access depends only on `Option<Authenticated>` in the request extensions (conventions); `list_tasks` takes only `view`, and extra arguments are ignored; no request field can widen the result; the browser sees only the random handle, never the database id. | Test with extra arguments (below); log a warning when `list_tasks` is called without a session. |
| A2 | Title only as a Leptos text node, never `inner_html`/attributes/URLs; control and format characters rejected on input (TK001); CSP (`design/conventions.md`, "Security headers"). | Test that hostile titles appear escaped in the SSR HTML; code review check: no `inner_html` in `src/pages.rs` or the tasks module, and no title in an attribute. |
| A3 | `list_tasks` returns an error when there is no `Authenticated`; session validation (AU003) applies; a lookup failure counts as logged out. | Log the count of unauthenticated calls per IP; no 500 for malformed cookies. |
| A4 | SQL `LIMIT 500` on each of the two queries; index on `(created_at DESC, id DESC)`; caps of 500 active and 2000 total per instance (TK001), so the completed query scans at most 2000 rows; body is only an ordered text list (no per-row queries). The page is behind login, and the session cost is one lookup (GAP-21). | Log slow list queries (over 200 ms); metric on task count and `/` latency. |
| A5 | `Cache-Control: private, no-store` on `/` and on the server function responses; logout clears the cookie and deletes the session; no task data in URLs (the `view` value is one of three words). | Test the header on the authenticated response; check it is also present after login/logout redirects. |
| A7 | "Overdue" is computed on the server with the same `today` as the views (the `tz` cookie checked against `pg_timezone_names`, VL001-A3); only active rows with a due date before today get the class; a visually hidden " (overdue)" text goes with the colour; the colour is the `--error` token in both themes. | Rendering tests for each case below. |
| A6 | Generic error text for all failures (`server`); the SQL error stays in the log; titles and handles are not logged (TK001); no database ids in the HTML. | Review log output for titles; test that error responses contain no SQL text. |

### Validation checks (tests)
Database tests (in `src/tasks/tests.rs`):
- With three tasks in the database the list contains exactly those three.
- `list_tasks` called with an extra argument or form field (`user_id=1`, `all=true`) returns the same as without it.
- An instance with no tasks gets an empty list (not an error).
- Order is newest first; two tasks with the same `created_at` are ordered by `id` descending.
- With 500 active tasks all 500 are returned; with 501 rows inserted directly into the DB, only 500 are returned (the SQL `LIMIT`), and these are the newest. Completed tasks are not in the active list.
- The view rules are tested in VL001 (which tasks each view returns); the list has `today` equal to the date in the `tz` zone.
- `EXPLAIN` of the list query uses the `(created_at, id)` index (or a test with 500 rows finishes well under a second).
- No cookie, malformed cookie, unknown token, token replayed after logout, and an expired session: the server function returns an error, no rows, and no 500.
- Logged-out `GET /` still redirects to `/login` (`page_redirect` unit test remains).

Rendering tests (SSR HTML):
- A title `<script>alert(1)</script>` is in the HTML as `&lt;script&gt;...`; `"><img src=x onerror=1>` is escaped and creates no element.
- The HTML for the list contains no database `id`: the only identifiers are the UUID handles, each task handle in exactly one hidden field, and no task handle appears in a URL, `href`, `aria-label` or visible text. Tag handles appear only in tag links and custom-view handles only in pane links (`/?view=tag:<uuid>`, `/?view=custom:<uuid>`).
- A hostile title is not in any attribute value (button text node only).
- Each row shows the due date as `YYYY-MM-DD` when set, and no time (the story has dates only); tags are shown as links when the task has any (TA002).
- The authenticated `/` response has `Cache-Control: private, no-store`.
- `GET /` (no `view`) shows Today; `GET /?view=zzz` and `?view[]=x` show Today and the page does not contain `zzz`; `GET /` shows the pane (with the inactive settings icon at its bottom), the form and the list, and no header, "Change password" link or "Log out" button; a 200-character title without spaces is in the page and the CSS wrapping rule is present.
- Overdue (views.md): with today = D in the `tz` zone, an active task due D-1 has its date in the overdue style with the hidden text " (overdue)"; tasks due D or D+1, tasks without a due date, a task that only has a past start date, and a task completed today that was due D-1 are not marked. Two `tz` zones on either side of midnight give different results for a task due on the day in between.
- An error from a failed create (`/?error=title_empty` etc.) shows the message and still shows the list; an unknown `error` code shows the generic text.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
