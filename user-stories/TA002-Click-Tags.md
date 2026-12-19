# Click Tags
## User Story
As the owner, when I click on a tag I want to be taken to the view for that tag.

Example of clickable tags.
- List of tags in the left plane.
- Tags in the task list.

### Decisions (the developer follows these)
The tag view, its URL, the pane list and the tags in rows are in [views.md](../design/views.md) ("Tag views", "What a row shows", "Which view, and the URL", "The left pane"); tags, handles and links in [tags.md](../design/tags.md) and [conventions.md](../design/conventions.md). Only what is specific to this story is listed here.

- **No new server function.** The tag view is `list_tasks(view)` with `view = "tag:<uuid>"` (TK002, `View::Tag`). `list_tasks` returns, in addition, the pane data (views, all tags).
- **Links:** every tag in the pane and in a task row is a normal link `<a href="/?view=tag:<uuid>">#name</a>` built from the tag handle. The link in a task row does not open the detail view (it is not inside the title button).
- **Unknown or malformed handle:** the page shows Today, with no error and no difference between the cases (AS-35).
- **Tag with no active task:** its view works (empty list, and tasks completed today) and the tag is in the pane like every other tag (AS-29). A tag with no task and no custom view does not exist (orphan cleanup, tags.md).
- **Forms in a tag view** (create, check) redirect to `/?view=tag:<canonical uuid>`; the create form is prefilled with the tag (views.md).

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TA002-A1 Guessing tag handles to probe or trigger errors
- **Actor:** Anyone with a session (the owner, or someone with a stolen session).
- **Target asset:** Tag views, and the handle scheme that hides database ids.
- **Goal:** Learn which tag handles exist from different responses, or get a 500 or odd data through a handle the server never issued.
- **Abuse path:** 1) Call `/?view=tag:<uuid>` or `list_tasks` with a guessed handle, `tag:1`, `tag:<database id>`, `tag:<uuid>&user_id=1`, or repeated `view` parameters. 2) If a number is accepted as an id, or the answer differs between unknown and malformed values, existence leaks. 3) Compare responses, status and timing against each other.
- **Impact:** L. **Likelihood:** L.

### TA002-A2 Injection or reflection through the tag view parameter
- **Actor:** Anonymous client or anyone with a session, or an attacker who links the owner to a crafted URL.
- **Target asset:** Database, page integrity, redirects.
- **Goal:** SQL injection, reflected script, open redirect, or a 500 through `view=tag:...`.
- **Abuse path:** 1) Send `tag:<script>`, `tag:'; DROP TABLE tags;--`, `tag:` + 1 MB, `TAG:<uuid>`, `tag:<uuid>/../..`, `tag:{uuid}`, `tag:` + NUL, `https://evil`, or `view[]=`. 2) If the raw value is echoed, placed in a redirect, a link or SQL text, the attack runs.
- **Impact:** M. **Likelihood:** L.

### TA002-A3 Tag handle leaking through the URL
- **Actor:** Third-party site, someone looking over the history, a log reader.
- **Target asset:** Tag handles (names for the owner's tags).
- **Goal:** Collect valid tag handles for later abuse or to tell which tag the owner views.
- **Abuse path:** 1) The owner follows a link from the app to another site: the `Referer` carries `/?view=tag:<uuid>`. 2) Handles are read from history, a shared screenshot, an access log or an analytics tool. 3) The attacker tries them with a stolen session or reports them elsewhere.
- **Impact:** L. **Likelihood:** M.

### TA002-A4 Calling without a valid session
- **Actor:** Anonymous client, or one with an expired cookie.
- **Target asset:** Tag views and task lists.
- **Goal:** See a tag view without login.
- **Abuse path:** 1) Request `/?view=tag:<uuid>` or call `list_tasks` with no or a garbage cookie, or after logout. 2) See whether tasks, tag names or a 500 come back.
- **Impact:** M. **Likelihood:** M.

### TA002-A5 Stored XSS through the clickable tag
- **Actor:** Anyone with a session (writes the tag), or a CSRF attacker.
- **Target asset:** Page integrity.
- **Goal:** Run script when a tag is rendered as a link in the pane or in a row.
- **Abuse path:** 1) A tag name with markup or a `javascript:` string (should be refused by the tag syntax, TA001). 2) The link's `href`, `title`, `aria-label` or `id` is built from the name, or the text is put in `inner_html`. 3) Script runs on render or click.
- **Impact:** H. **Likelihood:** L.

### TA002-A6 Redirects and links that carry a view
- **Actor:** Attacker who links the owner to a crafted URL, or a CSRF page.
- **Target asset:** Redirect integrity.
- **Goal:** Redirect to another site through the `view` field of `create_task` or `set_task_completed`.
- **Abuse path:** 1) Submit `view=https://evil/`, `view=tag:<unknown uuid>` or `view=//evil` as the form's `view` field. 2) If the field is placed into the redirect as typed, the victim leaves the site.
- **Impact:** M. **Likelihood:** L.

### TA002-A7 Cost: tag-view loads
- **Actor:** Script with a valid session.
- **Target asset:** Database and CPU.
- **Goal:** Slow the service by loading tag views repeatedly, or a tag with many tasks.
- **Abuse path:** 1) Request `/?view=tag:<uuid>` thousands of times in parallel, for the tag of 500 active tasks. 2) Each load costs a session lookup, a tag lookup and two list queries over the link table.
- **Impact:** L. **Likelihood:** M.

### TA002-A8 Cached tag view shown after logout
- **Actor:** The next person on a shared browser or device, or a shared cache.
- **Target asset:** A tag view page.
- **Goal:** See the owner's tag view after logout.
- **Abuse path:** 1) The owner opens `/?view=tag:<uuid>` and logs out. 2) Back button or a cache keyed on the URL serves the page.
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | `view` is parsed into `View::Tag(uuid)` only for the exact prefix `tag:` and a UUID; the tag is loaded with `public_id = $1`; the task query joins `task_tags` on that tag id; an unknown or malformed handle is Today, byte for byte the same response; a number or database id is never accepted; extra fields ignored. | Tests below; no differences in status or body. |
| A2 | Strict parsing (exact lowercase prefix, hyphenated 36-character UUID, nothing else); everything else is Today; the raw value is never echoed, logged in full, put in SQL, a redirect or a link; the parsed UUID is re-formatted; fixed SQL with bound parameters. | Rendering test that hostile values are absent from the response; no 500. |
| A3 | Handle is random and only a name (a leaked handle gives no access without a session); `Referrer-Policy: same-origin`; handles are never logged; GET only, read only (GAP-58). | Header test; log check by code review. |
| A4 | Page redirect to `/login`; `list_tasks` checks `Option<Authenticated>`, none is 401 with no rows and no tag lookup. | Test of 401 and no data. |
| A5 | Link `href` is built from the handle (`tag:` + UUID) only; the name is a text node; no name in any attribute; names follow TA001 syntax. | Rendering tests in pane and row (below). |
| A6 | Redirects are rebuilt from the parsed `View` (canonical text), never from the raw field; an unknown handle ends on the page as Today (nothing is disclosed by the redirect). | Redirect tests with hostile `view` values. |
| A7 | Fixed queries, `LIMIT 500`, index on `task_tags(tag_id)` and `tasks(created_at, id)`; at most 2000 tasks; ingress rate limit (optional, [deployment.md](../design/deployment.md)). | Slow-query log over 200 ms (TK002). |
| A8 | `Cache-Control: private, no-store` on `/` with any query and on the server functions. | Header test on `/?view=tag:<uuid>`. |

### Validation checks (tests)
Database tests (in `src/tasks/tests/tag_view.rs`):
- A tag view returns the active tasks that have the tag, with any dates (past, today, future, none, future start date), newest first; tasks without the tag are not returned; a completed task with the tag completed today is in `completed`, one completed yesterday is in neither.
- Case insensitivity: a task tagged `#work` is in the view of the tag created as `Work`.
- **Unknown handle:** `tag:<valid UUID that no tag has>` gives the same result as `view=zzz` (Today), also with an extra argument `user_id=1`. `tag:1`, `tag:<db id of an existing tag>`, `TAG:<uuid>`, `tag:{uuid}`, `tag:<uuid> `, a 1 MB value, `'; DROP TABLE tags;--`, `tag:` + NUL and repeated `view=` in the page URL behave as Today with no 500 (sent to `list_tasks`, a 1 MB or repeated `view=` gives 400).
- A tag with no active task (for example one that only has a completed task): its view loads (empty or with the completed-today task) and the pane list contains it, like every tag.
- Unauthenticated: `list_tasks` is 401 and returns no rows; the page redirects to `/login`.
- Redirects after create or check from a tag view go to `/?view=tag:<canonical uuid>`; with `view=https://evil/`, `view=//evil` or an unknown handle the redirect is `/?view=today` or the canonical re-formatted handle, never the raw text.
- The response of `/?view=tag:<uuid>` has `Cache-Control: private, no-store`.

Rendering tests (SSR HTML):
- The pane's Tags list has one link per tag (with or without active tasks), `href="/?view=tag:<uuid>"`, text `#name`, `aria-current="page"` on the current one; tag links in rows have the same form; the tag link in a row is not inside the title button.
- A hostile tag name (inserted in the table for the test) is escaped text, in no attribute; hostile `view` values are not in the response.
- No tag name appears in any URL.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
