# Add Tags

## User Story
As the owner I want to be able to add tags to my tasks. If I write #word i want that word to be converted from the title to a tag.

During writing #word a selection for autocomplete for the tag. If no tag exists for the autocomplation it should say "Create new tag <tag>"

In a detail view it should be a "+" button in the select list.


### Decisions (the developer follows these)
Nearly everything is shared and lives in [tags.md](../design/tags.md): the tag syntax, what is left of the title, case, storage, limits, resolving and creating, removal, autocomplete and keyboard, how tags are shown. Task editing is in [task-model.md](../design/task-model.md), the pane and prefill in [views.md](../design/views.md), shared rules (single owner, handles, Origin check, text rendering) in [conventions.md](../design/conventions.md). Only what is specific to this story is listed here.

- **Server functions** (in `src/tasks/api.rs`, plain `#[server]`):
  - `create_task` (TK001) gets the extra field `tags` (optional, tag handles separated by spaces, at most 10, for the tag prefilled in a view) and converts `#word` tokens in `title` as in tags.md. It keeps its redirect behaviour and error codes; the tag codes are added.
  - `add_task_tag(task: String, name: String)`: adds a tag to a task from the detail view. `name` is a tag name as typed (without `#`, at most 30 characters, allowed characters of tags.md; invalid is `tag_long` or a `tag_name` error); it is resolved or created ([tags.md](../design/tags.md)). Adding a tag the task already has changes nothing and is not an error.
  - `remove_task_tag(task: String, tag: String)`: both are handles. A tag the task does not have changes nothing (not an error).
  - `search_tags(prefix: String)`: read-only autocomplete; returns `Vec<TagView { id, name }>`, at most 8. Checks `Option<Authenticated>`: none is status 401.
  - The three writing functions return the task's tags (as `TagView`s) or an error code and do not redirect.
- **Order inside the writing functions:** `guard()`, session, validation, then the `instance`-locked transaction.
- **Where autocomplete appears:** the create field and the title field of the detail view, while a tag-token prefix is under the caret; and the select list opened by "+" in the detail view. Entries are text nodes.
- **`#` is typed but not yet converted:** nothing is written until the task is created or the title is saved; autocomplete only completes text. Conversion happens on the server, in one transaction with the task write (AS-26 to AS-30).

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TA001-A1 Stored XSS through a tag name
- **Actor:** Anyone with a session (writes the tag), or a CSRF attacker.
- **Target asset:** Page integrity, the owner's session.
- **Goal:** Run script through a tag name in one of its places: the pane, the row, the autocomplete list, the `Create new tag <name>` line, the detail view's chips, the "+" select list, or an error text.
- **Abuse path:** 1) Try to create a tag through the title, `add_task_tag` or the autocomplete with `<script>`, `<img onerror=...>`, `" onmouseover=...`, `javascript:alert(1)` or `';alert(1);'`. 2) The syntax rules should refuse it; if one place uses the raw typed text (the create entry shows what the owner typed before validation), or puts a name in `href`, `id`, `title` or `inner_html`, it runs.
- **Impact:** H. **Likelihood:** L.

### TA001-A2 Tag text reflected into a URL or a redirect
- **Actor:** Anyone with a session, or an attacker who crafts a link.
- **Target asset:** Redirect integrity, page integrity, logs.
- **Goal:** Get a tag name or typed prefix into a URL, a redirect target or a log line.
- **Abuse path:** 1) Create a tag, `#evil`, or search for `javascript:`, a URL, or a 1 MB prefix. 2) A tag link built as `?tag=<name>`, an error redirect carrying the name, or a log of the search prefix reflects or stores it.
- **Impact:** M. **Likelihood:** L.

### TA001-A3 Naming a tag the server never issued
- **Actor:** Anyone with a session (the owner, or someone with a stolen session).
- **Target asset:** Tags (names, links to tasks), and the handle scheme that hides database ids.
- **Goal:** Attach or detach a tag, or probe which handles exist, by inventing a name instead of using an issued handle.
- **Abuse path:** 1) Guess a tag handle (UUID, number, database id) or send a malformed one. 2) Send it as `tags` to `create_task` (or a tampered prefill), as `tag` to `remove_task_tag`. 3) If a number or malformed value is accepted as an id, or responses differ between kinds of miss, a link is made or the existence of rows leaks.
- **Impact:** M. **Likelihood:** L.

### TA001-A4 Tags on a task the server never issued
- **Actor:** Anyone with a session.
- **Target asset:** The task and tag link table (labels shown in the list, the 10-tag limit).
- **Goal:** Add or remove tags on a task by inventing a task name, or learn from errors whether a task exists.
- **Abuse path:** 1) Invent a task handle (UUID, number, database id) or send a malformed one. 2) Call `add_task_tag` or `remove_task_tag` with it. 3) If the lookup accepts a number as an id, or the answer differs between kinds of miss, a link is written or existence leaks.
- **Impact:** M. **Likelihood:** L.

### TA001-A5 Duplicate tags differing in case (race)
- **Actor:** The owner, a script, or two tabs.
- **Target asset:** Tag consistency and the 100-tag limit.
- **Goal:** Create `Work`, `work` and `WORK` as separate tags, or crash with a unique-violation 500.
- **Abuse path:** 1) Send 30 concurrent requests that create `#Work`, `#work`, `#WORK`, `#wörk` and `#İstanbul`/`#istanbul` (Unicode lowercase is not one-to-one) through the title and `add_task_tag`. 2) If the check is read-then-insert without a unique index, duplicates appear; if the conflict is not handled, a 500.
- **Impact:** M. **Likelihood:** M.

### TA001-A6 Flooding tags
- **Actor:** Script with a valid session.
- **Target asset:** Storage, pane size, page weight.
- **Goal:** Create thousands of tags, or put many in one title, so the pane and autocomplete grow without bound.
- **Abuse path:** 1) Send a 200-character title with 60 `#aN` tokens, or create tasks in a loop each with new tags, or call `add_task_tag` with new names. 2) Count tags per task, per instance, and per minute. 3) Also: create tags and remove them in a loop to churn rows.
- **Impact:** M. **Likelihood:** M.

### TA001-A7 CSRF on tag writes
- **Actor:** Malicious website.
- **Target asset:** The owner's tags and task labels.
- **Goal:** Create tags, attach them, or detach them as the owner.
- **Abuse path:** 1) The owner, logged in, visits an attacker page. 2) The page auto-submits a cross-site POST to `create_task` (with `#tags`), `add_task_tag` or `remove_task_tag`. 3) The cookie is attached unless SameSite=Lax blocks it (same-site attackers, AS-3). A valid handle is needed for the last two.
- **Impact:** M. **Likelihood:** L.

### TA001-A8 Calling without a valid session, and `search_tags` as a data source
- **Actor:** Anonymous client, or one with an expired cookie.
- **Target asset:** The tag names (the autocomplete list).
- **Goal:** List tag names without a login.
- **Abuse path:** 1) Call `search_tags` with no cookie, a garbage cookie, or an empty prefix; or with extra arguments such as `user_id=1`. 2) Call the writing functions without a session. 3) If the session is not checked in the function itself, names are returned or rows written.
- **Impact:** M. **Likelihood:** M.

### TA001-A9 Hostile tag syntax and character tricks
- **Actor:** Anyone with a session, or a script.
- **Target asset:** Tag integrity, stability, look-alike confusion.
- **Goal:** Trigger a 500, overflow a column, create invisible or confusing tags, or smuggle characters past the rules.
- **Abuse path:** 1) Send titles with `#` and a 31-character name, `#a​b` (zero-width), `#a‮b`, `#` + NUL, `##x`, `C#`, `a#b`, `#`, `# x`, `#🙂`, fullwidth `#ＷＯＲＫ`, Cyrillic `#wоrk` (look-alike o), `#ß` and `#İ` (lowercase length changes), only tags, or a lone `#` at the end. 2) Check which become tags, errors, and whether the title keeps the right text.
- **Impact:** M. **Likelihood:** M.

### TA001-A10 Autocomplete abuse: wildcard, flooding, leakage
- **Actor:** Script with a valid session, or the owner typing fast.
- **Target asset:** Database load, the tag list.
- **Goal:** Use `%` or `_` in the prefix as a `LIKE` wildcard to list every tag, or flood the endpoint with a request per keystroke.
- **Abuse path:** 1) Send `prefix=%`, `_`, `\`, `'; DROP TABLE tags;--`, 1 MB, an empty prefix, a prefix with a newline. 2) Send thousands of requests in parallel. 3) Check that `%` and `_` match nothing special.
- **Impact:** L. **Likelihood:** M.

### TA001-A11 Partial writes from a failed title
- **Actor:** The owner or a script.
- **Target asset:** Tag table consistency (orphan tags use up the 100-tag limit).
- **Goal:** Create tags without a task, for instance with a title that fails afterwards.
- **Abuse path:** 1) Send `#a1 #a2 ... #a10` as the whole title (empty after removing tags), or with an invalid date or at the task rate or total limit. 2) If tags are written before the task is validated or limited, the tags exist but no task.
- **Impact:** L. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Names pass the syntax rules (letters, digits, `_`, `-`) so markup characters never reach storage; names are rendered only as text nodes; the `Create new tag <name>` line is a text node built from the validated token, not from raw text; links use handles only; `id`s and `aria-*` use handles. Defence in depth: output escaping applies even though the syntax forbids markup. | Rendering tests in every place (below); code review: no tag name in an attribute or `inner_html`. |
| A2 | Tag links are `/?view=tag:<uuid>`; names are never in a URL; errors are codes; the search prefix is neither echoed, logged, nor put in a URL; a prefix over 30 characters returns `[]` without a query. | Test that responses and redirects contain no name; log review (ids and lengths only). |
| A3 | Every tag lookup uses `public_id = $1`, the handle parsed strictly as a UUID; a number or database id is never accepted; a malformed or unknown handle is `tag_gone` in both cases with no write; `create_task` fails as a whole; the foreign key `task_tags(tag_id) -> tags(id)` stops a link to a missing tag even through a bug. | Tests below; warning on `tag_gone`. |
| A4 | The task is looked up by `public_id = $1` inside the locked transaction before any link is written; `task_gone` for malformed and unknown; the foreign key `task_tags(task_id) -> tasks(id)` is the second layer. | Tests below; warning on `task_gone`. |
| A5 | `UNIQUE (name_key)`; `INSERT ... ON CONFLICT DO NOTHING` then select; all under the `instance` lock; the length check is on the name (30), not the lowercased key. | Concurrency test (below); no 500. |
| A6 | 10 tags per task, 100 per instance, 20 new tags per minute, all checked in the locked transaction; title at most 200 characters and an error (not a partial result) when a title has more than 10 distinct tags; a removed tag with no task or view is deleted, so churn does not accumulate; cap on `search_tags` results (8). | Log `tag_limit`/`tag_rate`/`tag_count`; metric on tag count. |
| A7 | `guard()` first in `create_task`, `add_task_tag`, `remove_task_tag`; POST only; SameSite=Lax; the last two need a valid handle. | Origin rejections logged. |
| A8 | `search_tags` checks `Option<Authenticated>` (none: 401, no query); writes use `session::authenticate` (none: nothing written); `private, no-store`; no identity argument. | Log unauthenticated calls per IP. |
| A9 | One pure parser (`tasks::tags`) with a strict token grammar (tags.md); control and format characters are rejected on the raw title before parsing; a token that is not exactly `#` + 1 to 30 allowed characters + whitespace/end stays text or is `tag_long`; lowercase computed by `str::to_lowercase`, column checks 30/90; no 500 path for any input (unit tested). Look-alikes are not prevented (GAP-57). | Unit tests of every case (below); fuzz test of arbitrary strings for no panic. |
| A10 | `starts_with`/`left` comparison, never `LIKE`; the prefix is bound and checked (at most 30 allowed characters); session checked; at most 8 rows and at most 100 tags; the browser debounces (150 ms) and ignores stale answers; ingress rate limit (optional, [deployment.md](../design/deployment.md)). | Slow-query log over 200 ms; test that `%` and `_` match nothing special. |
| A11 | Parse and validate title, tags, dates and dates order first, then one transaction (lock, limits, rate, resolve tags, insert task, links); any error rolls back. | Test that a failed create leaves no tag (below). |

### Validation checks (tests)
Unit tests (`tasks::tags`, no database):
- `Buy milk #Shop #home` gives the title `Buy milk` and the tags `Shop`, `home`; `#a b` gives `b` and `a`; `x #a y` gives `x y`; `#a` alone gives an empty title (`title_empty` at the next step); the same tag twice, `#Work #work`, gives one tag (first spelling); inner double spaces of the remaining text are kept.
- Stay as text: `#`, `# x`, `##x`, `C#`, `a#b`, `#!`, `#work,`, `#a.b`, `#work!`.
- 30 characters are a tag, 31 are `tag_long`; 10 distinct tags are accepted, 11 are `tag_count`; `_`, `-`, digits and non-Latin letters (`#työ`, `#仕事`) are allowed; emoji is not (stays text).
- A title with U+200B, U+202E or NUL anywhere is `title_chars` before parsing; 200 characters (tokens included) are accepted, 201 are `title_long`.
- A fuzz test (random strings, including all of the above) never panics and yields only the documented errors.

Database tests (in `src/tasks/tests/tags.rs`):
- Creating a task with `#Work` creates one tag with the display name `Work`; a later `#work` reuses it and keeps the display name `Work`; `#WORK` too. The task row's title has no tokens.
- **Race:** 30 concurrent creates with `#Work`/`#work`/`#WORK` and 10 concurrent `add_task_tag` calls with different cases end with exactly one tag and no 500. `#İstanbul` and `#istanbul` follow the lowercase rule consistently, without a 500.
- **Limits:** the 11th tag on a task is `tag_count`; the 101st tag is `tag_limit`; the 21st new tag within a minute is `tag_rate`; each writes nothing. 30 concurrent creates at 99 tags end with exactly 100.
- **Atomic:** a create that fails (title only tags, invalid date, `task_limit`, `task_total`, `task_rate`, `tag_limit`) leaves no task, no tag and no link.
- Removing the last tag link of a tag with no view deletes the tag; a tag used by a custom view stays; a tag with another task stays.
- **Unknown tag handle:** a valid UUID that no tag has, sent in `create_task`'s `tags` and in `remove_task_tag`: `tag_gone`, nothing written, same response and log line as for a malformed value. `tag=1` and `tag=<db id of an existing tag>` give `tag_gone`.
- **Unknown task handle:** `add_task_tag` and `remove_task_tag` with a valid UUID that no task has: `task_gone`, no links changed, same response as for a malformed value. A direct insert into `task_tags` with a task id or tag id that does not exist is rejected by the foreign key.
- Adding a tag twice and removing an absent one are no-ops without error.
- No cookie, garbage cookie, replayed after logout: `search_tags` returns 401 and no data, writes change nothing. Foreign, `null` or missing `Origin`: `origin`, nothing written.
- `search_tags`: prefix `wo` returns `Work` and `work2` (case-insensitive, `starts_with`), at most 8, ordered; `%`, `_`, `\`, `'; DROP TABLE tags;--`, a 31-character prefix and a newline return an empty list without a 500; `_` matches only a literal `_`; an empty prefix returns at most 8.
- Fuzz of titles: no input gives a 500.

Rendering tests:
- Tag names and the `Create new tag <name>` line are escaped text; a hand-inserted hostile name (`<script>`, `" onmouseover=x x="`, inserted directly in the table for the test) appears in no attribute, `href`, `id` or `inner_html` in the pane, the row, the autocomplete list, the chips and the "+" list.
- No tag name appears in any URL, redirect, or error text.
- The autocomplete list shows `Create new tag <name>` only when no tag matches, has `role="listbox"`, and Escape closes it first and the dialog second (browser test, `scripts/browser-test.py`).

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
