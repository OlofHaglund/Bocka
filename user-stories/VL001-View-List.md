# View List

## User Story
As the owner I want to see all my views in a pane on the left side. I want there to be three views on by default.

- Today
- Tomorrow
- All 

### Decisions (the developer follows these)
The views, the URL, the completed area and the pane are in [views.md](../design/views.md); the pane layout in [Left-Pane.md](../design/Left-Pane.md). Time zone and "today" are in [conventions.md](../design/conventions.md). Nothing else is specific to this story: there is **no server function for the pane**: the three views are fixed in code, and the tags and custom views come with `list_tasks` (TA002, VL002). The tasks of a view come from `list_tasks(view)` (TK002).

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### VL001-A1 Widening or changing a view through the view parameter
- **Actor:** Anyone with a session (the owner, or someone with a stolen session).
- **Target asset:** The correctness of what a view shows, and the database.
- **Goal:** Make a view return rows it should not (for example every task, or other tables) or run SQL.
- **Abuse path:** 1) Call `/?view=` or `list_tasks` with `view=all&user_id=1`, `view=user:5`, `view=all OR 1=1`, `view=../..`, or repeated `view` parameters. 2) If the view value reaches SQL or an extra field changes the query, rows or errors come back that the named view would not give.
- **Impact:** M. **Likelihood:** L.

### VL001-A2 Injection or reflection through the view parameter
- **Actor:** Anonymous client or anyone with a session, or an attacker who links the owner to a crafted URL.
- **Target asset:** Database, page integrity, redirects.
- **Goal:** SQL injection, reflected script, an open redirect, or a 500 through `?view=`.
- **Abuse path:** 1) Send `?view=<script>`, `?view='; DROP TABLE tasks;--`, `?view=%00`, `?view[]=today`, a 1 MB value, or a URL as `view`. 2) If the raw value is echoed in the page, placed in a redirect, a link or SQL text, the attack runs.
- **Impact:** M. **Likelihood:** L.

### VL001-A3 Time zone input abuse
- **Actor:** Any client able to set cookies (also script on a same-site subdomain, AS-3).
- **Target asset:** Correctness of "today", database stability, completed area window.
- **Goal:** Inject SQL through the zone, trigger a 500 or slow query, or shift the day so that other tasks than intended are shown (for example yesterday's completed tasks).
- **Abuse path:** 1) Send the `tz` cookie as `'; DROP TABLE tasks;--`, `Europe/Nowhere`, a 4 KB string, a POSIX zone string (`EST5EDT,M3.2.0,M11.1.0`), an interval such as `+99:00`, repeated or duplicate cookies, or valid but distant zones (`Pacific/Kiritimati`, `Etc/GMT+12`). 2) If the value reaches `AT TIME ZONE` unchecked, it errors (500 on every page load) or is injected; a valid distant zone shifts the day by up to 26 hours.
- **Impact:** L. **Likelihood:** M.

### VL001-A4 Inactive pane controls exposing an endpoint (none left)
- **Actor:** Any client; a future developer.
- **Target asset:** Server attack surface, data integrity.
- **Goal:** Use a not-yet-built control (Create new View, Tags and Pinned Views became active in VL002, TA002 and VL004) as an unprotected write path.
- **Abuse path:** 1) Click or script the disabled "Create new View" button, submit a form it might sit in, or call a server function named like `create_view`, `pin_view`, `list_tags`. 2) If a placeholder handler, route or server function was left behind without session, Origin check, validation or abuse cases, it can be called directly.
- **Impact:** M. **Likelihood:** L.

### VL001-A5 Exposure through caching and the back button
- **Actor:** The next person on a shared browser or device, or a shared cache.
- **Target asset:** Rendered task lists of any view.
- **Goal:** See the owner's view after logout or without logging in, because `/?view=today` and `/` look cacheable and the time zone cookie varies the content.
- **Abuse path:** 1) The owner opens `/?view=all` and logs out. 2) The back button or a cache serves the page. 3) A cache keyed on the URL serves the page to anyone.
- **Impact:** M. **Likelihood:** L.

### VL001-A6 Repeated view loads (cost)
- **Actor:** Script with a valid session.
- **Target asset:** Database and server CPU.
- **Goal:** Slow the service by switching views quickly.
- **Abuse path:** 1) Request `/?view=all` thousands of times in parallel. 2) Each load costs a session lookup and two list queries with up to 500 rows each.
- **Impact:** L. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | `view` is parsed into the enum `View` (`today`, `tomorrow`, `all`, exact lowercase match); the enum selects one of fixed SQL texts; access depends only on the session; extra arguments are ignored; custom and tag views are named by strictly parsed handles (TA002-A1, VL002-A1). | Tests with each view and extra arguments (below). |
| A2 | Unknown and malformed values fall back to Today without error; a repeated field or a body over the limit sent to `list_tasks` is a 400 with a fixed text ([conventions.md](../design/conventions.md)); the raw value is never echoed, logged in full, put in SQL, a redirect target or a link; redirects are always `/?view=<canonical>`; pane links are built from the enum. | Rendering test that the hostile value is not in the response; no 500. |
| A3 | Zone allow-list loaded from `pg_timezone_names`; length at most 64; anything else (including POSIX strings, offsets and abbreviations not in the list) is `UTC`; the zone is a bound parameter only; dates are computed in one statement together with the list. Changing the cookie only changes the owner's own view of "today" (GAP-41). | Test of every hostile value (below); count of fallbacks to UTC is logged at debug level without the value. |
| A4 | No inactive control is left: each became active with its own story, which adds its function with session, `guard()`, validation and its own abuse cases. | Test that the server-function registry and routes contain only the known names; test the SSR HTML of the pane. |
| A5 | `Cache-Control: private, no-store` on `/` with any query and on the server functions (conventions); the view is not a cache key for shared data because the page depends on the session and the `tz` cookie. | Header test on `/?view=today`, `?view=all` and `?view=zzz`. |
| A6 | Two queries bounded by `LIMIT 500` and the `tasks(created_at, id)` index; instance caps (TK001); rate limiting at the ingress (optional, [deployment.md](../design/deployment.md)). | Slow-query log over 200 ms (TK002). |

### Validation checks (tests)
Database tests (in `src/tasks/tests.rs`; time is set by `now` or backdated columns, dates relative to today in the zone used):
- **Today:** with today = D, tasks due D-3, D-1 and D are returned; due D+1, no due date, and a task with due D-1 that is completed are not in `active`.
- **Tomorrow:** only tasks due D+1 (and not completed) are returned; due D and D+2 are not.
- **All:** every active task is returned: with and without dates, past, today, and with a start date after D.
- **Start date:** a task with start D+5 and no due date is in All only. A task with start D+1 and due D+1 is in Tomorrow, not in Today. (A start date after the due date cannot exist, TK001, so in these two views the start-date rule never hides a task that the due-date rule shows.)
- **Completed area:** a task completed now with due D-1 is in `completed` for Today and All, not Tomorrow; one with due D+1 is in `completed` for Tomorrow and All, not Today; one with no due date is only in All; one completed yesterday (backdated) is in none; one with a future start date and completed today is shown by the due rule only.
- **Zone:** the same stored instant near midnight gives "today" in `Pacific/Auckland` and "yesterday" in `America/Los_Angeles`; a task due on the local today of the zone is in Today for that zone; a missing, empty, unknown (`Europe/Nowhere`), 4 KB, SQL-looking, POSIX (`EST5EDT,M3.2.0,M11.1.0`), offset (`+99:00`) or lowercase-variant cookie falls back to UTC without error; two `tz` cookies in one request give no 500.
- **Boundary:** DST change days and the leap day (2028-02-29) compute today and tomorrow without error.
- Tasks in all three views: each view returns exactly the tasks of its rule, also when an extra argument or field (`user_id=1`, `all=true`) is sent.
- `view` values `today`, `tomorrow`, `all` work (tag and custom values: TA002, VL002); `Today`, `ALL`, ` all`, `all OR 1=1`, `user:5`, `../..`, `%00`, `<script>` and empty all behave as Today and return no 500. A 1 MB or repeated `view=` sent to `list_tasks` gives 400 and no rows.
- `today` in the response equals the date in the `tz` zone.
- Without a session the server function returns 401 and no rows.

Rendering tests (SSR HTML):
- The pane lists Today, Tomorrow, All as links to `/?view=today`, `/?view=tomorrow`, `/?view=all`; the current view has `aria-current="page"`; `/` shows Today first.
- The pane has the headings Views, Tags and a "Create new View" button (active since VL002), and first Pinned Views when something is pinned (VL004).
- `GET /?view=<script>alert(1)</script>` does not contain `<script>alert` and shows Today.
- Each of `/`, `/?view=today|tomorrow|all` authenticated has `Cache-Control: private, no-store`.
- Redirects after create or check always go to `/?view=<today|tomorrow|all>`, also for hostile `view` input.
- The server exposes no server function or route for pinning (test of the registered function list). The functions for views and tags are those of TA001, TA002 and VL002 only.

Mobile (Home-Screen.md "Mobile"):
- `/` has the hamburger button (`aria-label="Menu"`, `aria-expanded="false"`, `aria-controls` naming the left pane) and the left pane keeps all its links; the stylesheet hides the pane at a width of at most 700px unless the menu is open and shows the button only at that width; the no-script link to `#left-pane` is present.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
