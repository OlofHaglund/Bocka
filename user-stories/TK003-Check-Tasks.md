# Check Tasks

## User Story
As the owner I want to be able to check tasks as completed. The completed tasks should show up in an area below the active tasks. Only the tasks completed today should show up.

### Decisions (the developer follows these)
Shared rules are in [task-model.md](../design/task-model.md) (completion, limits, storage), [views.md](../design/views.md) (the completed area, the view and redirect) and [conventions.md](../design/conventions.md) (single owner, session, Origin check, handles, repeatable changes, time zone). Only what is specific to checking a task is listed here.

- **Server function:** `set_task_completed(task: String, completed: bool, view: String)` in `src/tasks/api.rs` (plain `#[server]`, POST form-encoded, like `create_task`). `task` is the handle (`TaskView.id`), `completed` is the target state (`true` checks, `false` unchecks), `view` is used only for the redirect.
- **Order inside:** `guard()` (Origin), session via `session::authenticate` (none: write nothing, redirect `/login`), then the service.
- **Check:** one `UPDATE tasks SET completed_at = COALESCE(completed_at, clock_timestamp()) WHERE public_id = $1`. A task that is already completed keeps its original time, so a repeat or replay changes nothing and cannot move an old completion into today.
- **Uncheck:** an unchecked task can be checked again and a checked one can be unchecked, so a misclick is not permanent. Uncheck runs in the instance-locked transaction (as in TK001): if there are already 500 active tasks and the task is completed, it fails with `task_limit`; otherwise `SET completed_at = NULL`.
- **No rows updated** (malformed handle or unknown handle): the same result in both cases, error `task_gone`, nothing written. A malformed `completed` value (not `true` or `false`) is rejected by the framework before the function runs: no write.
- **UI:** each row's checkbox is a small form with the hidden `task` and `completed` (the opposite of the row's state) fields that submits when the checkbox changes. The completed area shows tasks completed today (views.md); after checking, the task moves from the active list to that area.
- **Result:** success redirects to `/?view=<view>`; failure to `/?view=<view>&error=<code>` (codes: `task_gone`, `task_limit`, `origin`, `server`).
- **Not limited by a rate limit** (GAP-40): the operation changes one row and is idempotent.

- **Recurring tasks** ([recurrence.md](../design/recurrence.md)): checking moves the task to its next due date instead of completing it, and the check carries the due date the row showed (compare-and-set), so a replay moves it at most once. Unchecking its completed-today row restores the previous dates. When the next date would be after the rule's last day, the check completes the task for good; unchecking it brings it back with its rule.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK003-A1 Naming a record the server never issued (guessed or database-id handles)
- **Actor:** Anyone with a session (the owner, or someone with a stolen session).
- **Target asset:** Task state, and the handle scheme that hides database ids.
- **Goal:** Change or probe tasks by inventing names instead of using the handles the server issued, or by treating the handle as a database id.
- **Abuse path:** 1) Invent or guess a handle (UUIDs, sequential numbers such as `1`, `2`, or a database id), with extra fields such as `user_id=1`. 2) Call `set_task_completed` with it. 3) If a number or malformed value is accepted as an id, or the answer differs between kinds of miss, tasks change or the existence of rows leaks.
- **Impact:** M. **Likelihood:** L.

### TK003-A2 CSRF: a malicious site checks or unchecks tasks as the owner
- **Actor:** Malicious website.
- **Target asset:** The owner's task state.
- **Goal:** Mark tasks done or reopen them, or hit the cap through uncheck.
- **Abuse path:** 1) The owner, logged in, visits an attacker page. 2) The page auto-submits a cross-site POST to `set_task_completed`. 3) The browser attaches the cookie (SameSite=Lax blocks most cross-site POSTs, but not same-site attackers, AS-3). The attacker must also know a valid handle, which makes it much harder.
- **Impact:** M. **Likelihood:** L.

### TK003-A3 Calling without a valid session
- **Actor:** Anonymous remote client, or a client with an expired or logged-out cookie.
- **Target asset:** The `tasks` table.
- **Goal:** Change task state with no login or after logout.
- **Abuse path:** 1) POST to the function URL directly (the page redirect only covers `GET /`). 2) Send no cookie, a garbage cookie or a cookie replayed after logout. 3) Check whether a row is changed or a 500 is returned.
- **Impact:** M. **Likelihood:** M.

### TK003-A4 Replay, double submit and races
- **Actor:** Impatient owner, script, or someone replaying a captured request.
- **Target asset:** `completed_at` (which decides what is "completed today"), and data consistency.
- **Goal:** Make an old completion show up as completed today, or get an inconsistent state with concurrent check and uncheck.
- **Abuse path:** 1) Replay yesterday's "check" request, or submit the same check twice quickly. 2) If `completed_at` is overwritten each time, the task jumps into today's area. 3) Send check and uncheck concurrently for the same task and see whether the final state is undefined.
- **Impact:** L. **Likelihood:** H.

### TK003-A5 Exceeding the active-task cap through uncheck
- **Actor:** Anyone with a session, or a script.
- **Target asset:** Storage and list size (TK002-A4).
- **Goal:** Have more than 500 active tasks: create 500, complete them, create 500 more, then uncheck the first 500.
- **Abuse path:** 1) Fill the cap, complete all tasks. 2) Create more active tasks. 3) Uncheck completed tasks (also concurrently) to push the active count past 500, so the list query hits its safety `LIMIT` and hides tasks.
- **Impact:** M. **Likelihood:** M.

### TK003-A6 Malformed or guessed handles, and a handle oracle
- **Actor:** Anyone with a session, or a script.
- **Target asset:** Server stability, the handle scheme.
- **Goal:** Learn from different responses which kind of miss occurred, trigger a 500, or inject SQL through the handle.
- **Abuse path:** 1) Send `task=` with an empty string, a 1 MB string, `'; DROP TABLE tasks;--`, an uppercase or brace-wrapped UUID, a numeric id, or a random valid UUID. 2) Compare responses and timing with those for a UUID that was never issued. 3) Also send `completed=maybe`.
- **Impact:** M. **Likelihood:** L.

### TK003-A7 Task text leaking through the checkbox control
- **Actor:** Anyone with a session (writes the title via TK001) or CSRF attacker.
- **Target asset:** Page integrity, the owner's session.
- **Goal:** Run script through the title when it is used as the checkbox name.
- **Abuse path:** 1) Store a title such as `" onfocus=alert(1) autofocus x="`. 2) The row puts it in an attribute (`aria-label`, `title`, `value`). 3) The attribute breaks out, or Leptos hydration treats it differently from SSR.
- **Impact:** H. **Likelihood:** L.

### TK003-A8 Advancing a recurring task many times
- **Actor:** Impatient owner, script, or replayed request.
- **Target asset:** The recurring task's schedule.
- **Goal:** Push the due date far into the future (or past the range) by repeating the check.
- **Abuse path:** 1) Submit the check of a recurring task several times, or replay it. 2) If each call advances the task, it skips real occurrences.
- **Impact:** L. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Handle is a random UUID (122 bits) and only a name: the `UPDATE` filters on `public_id = $1`, parsed strictly as a UUID; a number or database id is never accepted; the function takes no other argument and ignores extra fields; no database id reaches the browser; handles are never in URLs or logs; `private, no-store` caching. Malformed and unknown give the same `task_gone`. | Tests below; log a warning when `task_gone` occurs (count); alert on many `task_gone`. |
| A2 | `guard()` runs first (`check_origin`); POST only; SameSite=Lax cookie; attacker also needs a valid handle. | Origin rejections already logged with the received Origin; alert on spikes. |
| A3 | Session resolved in the function itself with `session::authenticate`; no valid session redirects to `/login` and writes nothing; lookup errors count as logged out. | Log unauthenticated calls per IP; no 500 for malformed cookies. |
| A4 | Target state, not toggle; `COALESCE(completed_at, clock_timestamp())` keeps the first completion time; one `UPDATE` statement is atomic per task, so concurrent check and uncheck end in one of the two states, never a mix. | Test of double submit and replay (below). A replay by the logged-in owner is the owner's own action (GAP-45). |
| A5 | Uncheck runs in the transaction that locks the `instance` row and counts active tasks; at 500 it returns `task_limit`; the 2000 total limit (TK001) bounds storage anyway; the list keeps its SQL `LIMIT 500`. | Log `task_limit` on uncheck; metric on active tasks. |
| A6 | The handle is parsed as a UUID first (format `8-4-4-4-12` hex, case-insensitive, nothing else); anything else gives `task_gone` without a query; the parsed value is bound, never concatenated; no response, status or log difference between the kinds of miss; framework rejects a non-boolean `completed`; body limit bounds sizes. | Test that responses are identical; no `format!` in task SQL (code review); no 500 on malformed input. |
| A7 | Title only as a text node in the title button (conventions), the checkbox named by `aria-labelledby` pointing to that button's id (built from the handle); no `aria-label`, `title` or `value` from text; the handle (not the title) is in the form field. | Rendering test with hostile titles (below); code review check: no title in an attribute. |
| A8 | The check carries the due date shown in the row; the task only moves on when the stored due date equals it (one statement inside the instance lock); otherwise nothing changes. A wrong or missing `due_date` field on a recurring task changes nothing. | Test: two identical checks move the task once; a replay after it moved changes nothing. |

### Validation checks (tests)
Database tests (in `src/tasks/tests.rs`):
- Checking an own task sets `completed_at` (not null); unchecking sets it null; the task's other fields are unchanged.
- **Unknown handle:** `set_task_completed` with a valid UUID that no task has: result `task_gone`, nothing changes; also with an extra field `user_id=1`; also for uncheck. The response and log line are the same as for a malformed handle.
- A handle is not accepted as a database id and vice versa: `task=1`, `task=<db id of an existing task>` give `task_gone` and change nothing.
- Malformed handles (`""`, `"x"`, 1 MB, `'; DROP TABLE tasks;--`, braces, a handle with trailing NUL): `task_gone`, no 500, no write, and `tasks` still exists. The uppercase form of an existing task's valid UUID is accepted (parsing is case-insensitive). `completed=maybe` and a missing `completed` do not change any row.
- No cookie, malformed cookie, unknown token, token replayed after logout, expired session: redirect to `/login`, no row changed.
- Foreign, `null` or missing `Origin`: `?error=origin`, no row changed.
- Double check: the second check leaves `completed_at` equal to the first. Replay of a check for a task completed yesterday (backdated `completed_at`) does not move it to today. Check, uncheck, check moves it to the new time.
- 20 concurrent check and uncheck requests on one task end in a consistent state (`completed_at` null or not null) with no error and no 500.
- With 500 active and some completed tasks: unchecking returns `task_limit` and the task stays completed; after completing one active task, uncheck works. 30 concurrent unchecks at 490 active end with exactly 500 active.
- A task completed today is in `completed`, one completed yesterday (backdated, in the `tz` zone) is not, and a completed task is not in `active`. The same task near local midnight is decided by the `tz` zone (VL001 tests).
- Completing a task does not count against, or free, the creation rate limit; a completed task stops counting against the 500 active limit (TK001 test).
- Redirect on failure carries only the error code and the canonical view; no handle in the URL or log line.

Rendering tests (SSR HTML):
- Each row has one hidden handle field, the title as button text and a checkbox whose `aria-labelledby` is that button's id; a hostile title (`" onfocus=alert(1) x="`, `<script>`) is escaped and appears in no attribute.
- The completed area is below the active list, has its tasks with checked checkboxes, and is absent when empty.

- Recurring task: a check with the shown due date moves it to the next occurrence (in the future), keeps `completed_at` null, records the previous dates and `last_completed_at`; the same request again changes nothing; it appears in the completed-today area with the old due date; unchecking that row restores the previous due and start dates.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
