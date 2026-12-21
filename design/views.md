# Views

What a view is and which tasks it shows. Applies to every story that shows tasks.
The pane layout is in [Left-Pane.md](Left-Pane.md), the row in [TK002-task.md](TK002-task.md), task rules in [task-model.md](task-model.md), tag rules in [tags.md](tags.md), time zone and "today" in [conventions.md](conventions.md).

## The views

There are four kinds. The three default ones are fixed in code and not stored; tag views and custom views are the owner's own.

```
View = Today | Tomorrow | All | Tag(handle) | Custom(handle)
```

Dates below are days in the time zone of the `tz` cookie. Order inside every view: newest first (`created_at desc, id desc`), at most 500 rows. Every view is a **fixed SQL text** chosen by the enum variant; handles, dates, numbers and flags reach SQL only as bound parameters (conventions).

| View | URL value | Active tasks shown |
|---|---|---|
| Today | `today` | due date is today or earlier (overdue) and start date is today or earlier or not set |
| Tomorrow | `tomorrow` | due date is tomorrow and start date is tomorrow or earlier or not set |
| All | `all` | every active task, also with a future start date and also with no dates |
| Tag | `tag:<uuid>` | every active task that has this tag or one of its sub tags (all dates, no start-date rule; TA003, tags.md) |
| Custom | `custom:<uuid>` | every active task that matches the view's conditions (below) |

There are no pages: up to 500 active and 500 completed tasks (about 800 KB at most) come in one response. Accepted; add "load more" if the limit is ever raised.

A task with no due date is shown only in All, in tag views, and in custom views whose conditions it meets.

## Tag views (TA002)

The view of one tag, named by its handle (see [tags.md](tags.md)). The handle is looked up with `public_id = $1`; a tag that does not exist behaves exactly like an unknown view value: the page shows Today.

## Custom views (VL002)

### Definition

A custom view has a **name** and up to four kinds of **condition**; at least one condition is required.

| Condition | Stored as | Matches a task when |
|---|---|---|
| Tags | 1 to 10 tags, **each tag is one condition** | the task has that tag |
| Start date | range: `start_from`, `start_to` (each optional) | the task's start date is **in the range** (inclusive) |
| Due date | range: `due_from`, `due_to` (each optional) | the task's due date is **in the range** (inclusive) |
| Date into the future | basis `due` or `start`, and a number of days N (1 to 365) | the task's due date (basis `due`) or start date (basis `start`) is between today and today + N days, both inclusive. A rolling window: it moves with "today". Overdue tasks and tasks without that date do not match |

The start date and the due date conditions are **ranges**: each has an optional *from* date and an optional *to* date, both inclusive. Only *from* means on or after that day, only *to* means on or before it, and both the same day means exactly that day. A range is a condition when at least one of its two dates is set, and a task without that date never matches it. Within one range *from* must not be after *to* (`date_order`). Dates follow the date rules of the task model (format, range 2000-01-01 to 2100-12-31). The rolling window ("Date into the future") stays a separate condition.

A view also has **one combination setting**: `all` (match all conditions, AND) or `any` (match any condition, OR). It applies to the conditions that are present: with `all` the task must meet every present condition (so every selected tag); with `any` it must meet at least one (so any selected tag). The setting is stored, with `all` the default in the form. The two date ranges are checked each on its own, not against each other.

A custom view adds **no implicit rules**: no hiding of tasks with a future start date, no overdue rule. What is not a condition does not filter.

### Storage

Schema:

- `views(id bigint identity pk, public_id uuid not null default gen_random_uuid(), name text not null check (char_length(name) between 1 and 50), name_key text not null, match_mode text not null check (match_mode in ('all','any')), start_from date, start_to date, due_from date, due_to date, window_basis text check (window_basis in ('due','start')), window_days int check (window_days between 1 and 365), created_at timestamptz not null default now())` with checks that `window_basis` and `window_days` are both set or both null, the date range (as for tasks) on each of the four dates, `start_from <= start_to` and `due_from <= due_to` when both of a pair are set; `UNIQUE (public_id)` and `UNIQUE (name_key)`.
- `view_tags(view_id bigint not null, tag_id bigint not null, primary key (view_id, tag_id))` with foreign keys `view_id -> views(id) ON DELETE CASCADE` and `tag_id -> tags(id)`, and an index on `tag_id`. The foreign key to `tags` has no cascade and is `DEFERRABLE INITIALLY DEFERRED` (a tag that a view uses cannot be deleted; unlike `RESTRICT` the check runs at commit, so a transaction that removes a view and its tag together works).
- Conditions are **typed columns**, never query text, never JSON that the server interprets as SQL.

### Evaluating

One fixed SQL text per list query (active and completed), joined to the view row `WHERE v.public_id = $handle`, so the conditions are read by the database from the stored row and the tag links; the application builds no SQL from them. Today comes from the same statement as in the default views. Cost is bounded: at most 2000 tasks, 10 tags per view, `LIMIT 500`, an index on `task_tags(tag_id)`.

### Name, limits, creation

- Name: trimmed, 1 to 50 characters, no control (Cc) or format (Cf) characters except [joining characters](task-model.md#joining-characters); unique ignoring case (`name_key` = Unicode lowercase). Errors: `view_name_empty`, `view_name_long`, `view_name_chars`, `view_name_taken`.
- At most **20 custom views** per instance (`view_limit`) and at most **5 created per rolling minute** (`view_rate`). Events have a limit of their own ([events.md](events.md)), but count towards the rate. Deleting a view (VL003) frees room; editing one (VL005) does not count towards either limit.
- Other errors: `view_empty` (no condition), `view_mode` (not `all` or `any`), `view_window` (basis not `due`/`start`, days not an integer 1 to 365, or one of the two missing), `view_tags` (more than 10 tags), `tag_gone` (a tag handle that is malformed or unknown: the whole call fails and nothing is written), plus `date_invalid`, `date_range`, `date_order`.
- Creation runs in the `instance`-locked transaction (conventions): limit, rate, insert view, insert links. The unique index on `name_key` decides a name race: the loser gets `view_name_taken`.
- Server function `create_view`, see [VL002](../user-stories/VL002-Create-View.md).

## Completed area

- Every view shows an area **below** the active tasks with the tasks completed **today** (`completed_at` falls on today's date in the `tz` zone).
- Today, Tomorrow and All use the view's **due-date rule only** (not the start-date rule): Today: due date today or earlier; Tomorrow: due tomorrow; All: all. A tag view shows the tasks completed today that have the tag. A custom view uses **all of its conditions**, exactly as stored.
- Tasks completed on an earlier day are not shown anywhere. Order: most recently completed first, at most 500 rows. Its rows look like the others, with the checkbox checked.
- When there are none, the area is not rendered.

## What a row shows

Applies to the active and completed areas. From the row design in [TK002-task.md](TK002-task.md): the checkbox, the title, on the right the tags of the task and the due date as `YYYY-MM-DD` if set. There is no due time (tasks have dates only). If the start date is after today, the row also shows "starts YYYY-MM-DD" in muted text. An **overdue** active task (due date before today in the owner's time zone)
shows its due date in red (the existing `--error` colour token, contrast at least 4.5:1
in both themes) followed by a visually hidden " (overdue)" for screen readers
(owner decision for the colour, TK002). Completed rows, start dates and tasks
without a due date are never red. A task due today is not overdue.

- The **checkbox** is the only control that ticks the task. Its accessible name is the title through `aria-labelledby` (conventions).
- The **title** is a `<button type="button">` outside the checkbox's label. Clicking it opens the task's detail view (TK004). The task handle is in the row's form field only.
- Each **tag** is a link `<a href="/?view=tag:<uuid>">` whose text node is the tag's name, without `#` ([tags.md](tags.md)). Tags are sorted by name ignoring case.

## Which view, and the URL

- The current view is the query parameter `view` on `/`: `/?view=today`, `/?view=tomorrow`, `/?view=all`, `/?view=tag:<uuid>`, `/?view=custom:<uuid>`.
- Parsing: exact lowercase match of the three names, or the exact prefix `tag:` or `custom:` followed by a UUID in `8-4-4-4-12` hex form (case-insensitive). The parsed UUID is written out again in lowercase canonical form; the raw text is never kept. Everything else (missing, unknown, malformed, repeated, oversized) is Today.
- A `tag:` or `custom:` handle that is well-formed but does not exist is also Today. The page looks the handle up when it loads the view; the response for an unknown handle and for a malformed one is identical.
- Today is the view shown first after login. The server renders the canonical value; the raw value is never echoed.
- Creating or checking a task redirects back to `/?view=<canonical>` (with `&error=<code>` on failure). The form actions take a `view` text field only for this redirect, parsed as above. A tag or view handle in the redirect is the re-formatted parsed value, and the page looks it up again.
- The server function that lists tasks takes `view` and returns the active tasks, the completed-today tasks, today's date as `YYYY-MM-DD`, and the data for the pane: the custom views (name and handle) and all tags (name and handle). The session and time zone come from the request (conventions), not from arguments.
- Opening the detail view or the create-view dialog does not change the URL.

## Creating a task in a view

The create form (TK001) is on every view. A task created in a view should stay visible there; the form therefore prefills, using the date returned with the list. The prefill is a UI convenience: the server checks everything by the normal rules and never reads the view to decide a date or a tag. The owner can change or clear every prefilled value.

| View | Prefill |
|---|---|
| Today | due date today |
| Tomorrow | due date tomorrow |
| All | nothing |
| Tag | that tag (shown as a removable chip with its name in the form) |
| Custom with `all` | its tags, its start date and its due date, each only when that condition is a single exact day (*from* equals *to*). Open or longer ranges and the date window are not prefilled |
| Custom with `any` | nothing |

Prefilled tags are sent as tag handles in the extra field `tags` of `create_task` ([tags.md](tags.md)).

## The left pane

- **Views** lists the three default views and then the custom views (oldest first), as links to `/?view=<value>`; the current one is marked (`aria-current="page"`). View names are text nodes.
- **Tags** lists one link per tag (`/?view=tag:<uuid>`), also tags with no active task, sorted by name ignoring case; the current tag view is marked. Unused tags do not exist: the orphan cleanup removes them ([tags.md](tags.md)).
- **Create new View** is a button that opens the create-view dialog (VL002). It is the only active control that creates something.
- **Pinned Views** comes first and lists what the owner pinned. The heading is left out when nothing is pinned.

## Editing a custom view

VL005. "Edit" in the context menu of a custom view in the pane ([deleting.md](deleting.md)) opens the create dialog with the heading "Edit View", the stored values and a Save button. No auto-save: a view is changed as a whole, and saving part of it could leave it without a condition.

- `get_view(view)` (read-only) returns the name, the conditions as field values and the tags with their names. Save is disabled until they have loaded. Each opening reads the stored view again.
- `update_view(view, …)` takes the fields of `create_view` and has the same rules and error codes, except the limits on creating (`view_limit`, `view_rate`). It replaces the name, all conditions and the tags in one transaction under the instance lock; the last save wins as a whole. The view's own name is not "taken", also in another case.
- The handle, creation time and pin stay, so links, the pin and the place in the pane do too. Tags that nothing uses any more are deleted ([tags.md](tags.md)).
- After saving, the dialog closes and the page stays where it is and fetches again.

## Pinning

VL004. Owner decisions: a pinned entry **moves** to Pinned Views (it is listed only there until it is unpinned), and sub tags can be pinned too.

- Custom views, events, main tags and sub tags can be pinned; the default views cannot (they always come first under Views).
- "Pin" or "Unpin" is the first entry of the context menu ([deleting.md](deleting.md)) on the entries of the pane and on the links of the "Sub tags" line of a tag view. A tag's menu has nothing else. No confirmation and no success banner: the entry moves. A failure shows a banner.
- Stored as `pinned_at` on `views`, `events` and `tags` (NULL: not pinned). Order: first pinned first; pinning again keeps the place, unpinning and pinning puts it last.
- The pin goes with its row. A tag is deleted when nothing uses it ([tags.md](tags.md)), pinned or not; undoing the deletion of its last task brings back the pin.
- `set_pinned(view, pinned)` takes a view value. There is no limit of its own: views, events and tags are limited already.
- The server sends `pinned` next to the full lists; the pane leaves pinned entries out of their own list.
- Backup: the optional field `pinned_at` ([backup-format.md](backup-format.md)).
