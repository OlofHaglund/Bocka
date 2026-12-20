# Description

## User Story
As the owner I want to be able to add details to a task by writing a description. I should be able to edit the description from the detail view. I want to be able to write the description in Markdown and it should render if not being edited.

### Decisions (the developer follows these)
The description rules (plain text, several lines, 2000 characters, characters allowed, storage, how it is shown) are in [task-model.md](../design/task-model.md) ("Description" and "Editing a task"); text rendering, Origin check, handles and auto-save in [conventions.md](../design/conventions.md). Only what is specific to this story is listed here.

- **Server function:** `update_task_description(task: String, description: String)` in `src/tasks/api.rs` (plain `#[server]`, no redirect). It writes `description` only. The description is read through `get_task_detail` (TK004) and is **not** in `list_tasks`.
- **UI:** a multi-line text area in the detail view (AS-32). It saves when the owner leaves it (auto-save, conventions) and the dialog keeps the text if the save fails.
- **Result:** the saved description (normalised) or an error code (`description_long`, `description_chars`, `task_gone`, `origin`, `unauthenticated`, `server`).
- **Empty description:** clears it (stored `NULL`), not an error.
- **Not limited by a rate limit** (GAP-56).
- **Markdown** (owner decision: written in Markdown, rendered when not being edited): rendering rules, link and image rules, and the edit switch are in [task-model.md](../design/task-model.md) ("Markdown (TK005)"; AS-66). The server functions and the stored text are unchanged.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK005-A1 Naming a record the server never issued (guessed or database-id handles)
- **Actor:** Anyone with a session (the owner, or someone with a stolen session).
- **Target asset:** Descriptions (the most private free text in the app), and the handle scheme that hides database ids.
- **Goal:** Read or overwrite a description through `get_task_detail` or `update_task_description` by inventing a name instead of using an issued handle, or learn which handles exist.
- **Abuse path:** 1) Invent a task handle (UUID, number, database id), with extra fields such as `user_id=1`. 2) Call `update_task_description` or `get_task_detail` with it. 3) If a number or malformed value is accepted as an id, or the answer differs between kinds of miss, text is returned or replaced, or the existence of rows leaks.
- **Impact:** M. **Likelihood:** L.

### TK005-A2 CSRF: a malicious site rewrites descriptions
- **Actor:** Malicious website.
- **Target asset:** The owner's descriptions.
- **Goal:** Overwrite or blank descriptions, or plant text.
- **Abuse path:** 1) The owner, logged in, visits an attacker page. 2) The page auto-submits a cross-site POST to `update_task_description`. 3) The cookie is attached unless SameSite=Lax blocks it (not against same-site attackers, AS-3). A valid handle is also needed.
- **Impact:** M. **Likelihood:** L.

### TK005-A3 Calling without a valid session
- **Actor:** Anonymous client, or one with an expired or logged-out cookie.
- **Target asset:** Descriptions.
- **Goal:** Read or write a description with no login.
- **Abuse path:** 1) Call `update_task_description` or `get_task_detail` directly with no, garbage or replayed cookie. 2) See whether a row changes, text is returned, or a 500 comes back.
- **Impact:** M. **Likelihood:** M.

### TK005-A4 Stored XSS through the description
- **Actor:** Anyone with a session, or a CSRF attacker (A2).
- **Target asset:** Page integrity, the owner's session.
- **Goal:** Run script through the description in the dialog.
- **Abuse path:** 1) Save `</textarea><script>alert(1)</script>`, `<img src=x onerror=...>` or `" autofocus onfocus=...`. 2) The text is put in `inner_html`, in an attribute (`value`, `title`), after the closing tag of the text area in server-rendered HTML, or as unescaped text on hydration. 3) The script runs when the dialog opens.
- **Impact:** H. **Likelihood:** L.

### TK005-A5 Oversized or malformed text, and storage flooding
- **Actor:** Anyone with a session, or a script.
- **Target asset:** Storage, request handling, stability.
- **Goal:** Fill the database or the memory with huge descriptions, or trigger a 500 with a character Postgres refuses.
- **Abuse path:** 1) Send a 1 MB or 100 MB description, a description with NUL, `‮`, `​` or lone control characters, or 2000 characters of 4-byte emoji. 2) Do it for 2000 tasks. 3) See whether the body limit, validation or database check stops it and whether a 500 occurs.
- **Impact:** M. **Likelihood:** M.

### TK005-A6 Description turned into links, markup or log lines
- **Actor:** Anyone with a session (writes text that another feature, a future one, or the owner's browser treats as markup).
- **Target asset:** The owner's browser, privacy of the text.
- **Goal:** Make the description a clickable `javascript:` link, Markdown or HTML, or get its text into URLs, error messages or logs.
- **Abuse path:** 1) Save `[click](javascript:alert(1))`, `<a href=...>`, or a very long unbroken string. 2) The text is autolinked or rendered as Markdown, echoed in an error redirect, or logged. 3) The result is a script link, a layout break, or personal text in the log.
- **Impact:** M. **Likelihood:** L.

### TK005-A8 Markdown turned into script, tracking or phishing
- **Actor:** Anyone with a session, a CSRF attacker (A2), or someone who gets the owner to paste text (a shared template or a copied note).
- **Target asset:** The owner's browser and session, privacy (which IP opens the task), page integrity.
- **Goal:** Run script, load a tracking image, or lead the owner to a hostile site through the rendered description.
- **Abuse path:** 1) Save `[x](javascript:alert(1))`, `[x](JaVaScRiPt:...)`, `[x]( data:text/html,...)`, `<script>`, `<img src=https://evil/t.gif>`, `![t](https://evil/t.gif)`, `<a href=... onclick=...>`. 2) The renderer passes raw HTML through, accepts a dangerous scheme, loads the image, or puts text in another attribute. 3) Script runs, a request leaks the IP, or a link opens with `window.opener` access.
- **Impact:** H. **Likelihood:** L.

### TK005-A9 Crafted Markdown that freezes the browser
- **Actor:** Anyone with a session, or a CSRF attacker.
- **Target asset:** The owner's browser tab.
- **Goal:** Make the dialog hang or crash when the task is opened.
- **Abuse path:** 1) Save 2000 characters of `>` or `-` nesting, `[[[[[`, or `*` runs that are slow for some parsers. 2) Open the task.
- **Impact:** L. **Likelihood:** L.

### TK005-A7 Lost update between tabs
- **Actor:** The owner with two tabs, or a script.
- **Target asset:** The description text.
- **Goal:** Overwrite a newer description with an older one, silently.
- **Abuse path:** 1) Open the task in two tabs. 2) Edit and leave the field in both. 3) The last save wins; the other text is lost without warning.
- **Impact:** L. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | `UPDATE tasks SET description = $2, updated_at = ... WHERE public_id = $1`, the handle parsed strictly as a UUID; reads use the same filter; a number or database id is never accepted; no other identity argument, extra fields ignored; malformed and unknown are the same `task_gone`; detail response `no-store`. | Tests below; warning on `task_gone`. |
| A2 | `guard()` first; POST only; SameSite=Lax; attacker needs a valid handle. | Origin rejections logged. |
| A3 | `session::authenticate` first; none: nothing written, `unauthenticated`; `get_task_detail` 401 without a session. | Log unauthenticated calls per IP; no 500. |
| A4 | The text goes into the `<textarea>` through the element's property or as its text content, which the framework escapes; never `inner_html`, never an attribute, never a URL; the dialog is built on the client after `get_task_detail`, so the description is not part of the server-rendered page. | Rendering test with the payloads above; code review: no description in an attribute. |
| A5 | 2000 characters, characters rules and line-break normalisation in `tasks::validation` before any query; database `CHECK (char_length(description) <= 2000)`; body limit; the bound parameter is a text value (NUL is rejected before the database); at most 2000 tasks per instance, so at most about 8 MB (4-byte characters) of descriptions. | Tests of every hostile value; no 500; storage size in the log at limit. |
| A6 | Edited in a `<textarea>`; rendered only by the Markdown rules (A8), no automatic links for bare URLs; error codes never carry the text; the description is only logged as a length. | Rendering test that `[x](javascript:...)` stays text; log check by code review and the smoke test. |
| A8 | Events of the parser become elements built in code, text always a text node; raw HTML events shown as text; no `inner_html`; links only for `http`/`https`/`mailto` (case-insensitive, trimmed), with `rel="noopener noreferrer nofollow"`, `referrerpolicy="no-referrer"`; images never loaded (alt text); CSP without inline script and with `img-src 'self' data:` as second layer. | Renderer unit tests with each payload; code review: no `inner_html` in `markdown.rs`. |
| A9 | 2000-character limit; `pulldown-cmark` is linear-time by design; nesting capped at 20 levels in the renderer. | Unit test: deep nesting and pathological inputs render under a time bound. |
| A7 | One atomic statement per save; last write wins accepted (owner decision, [task-model.md](../design/task-model.md)); the dialog shows the value returned by the server after each save. | None. |

### Validation checks (tests)
Unit tests (`tasks::validation`): empty and whitespace-only give no description; 2000 characters are accepted, 2001 are `description_long`; 2000 four-byte characters are accepted; `\r\n` and `\r` become `\n`; a newline and a tab are kept; NUL, `\u0007`, DEL, `‮`, `​` are `description_chars`; leading and trailing whitespace is trimmed; inner whitespace is kept.

Database tests (in `src/tasks/tests/edit.rs`):
- Saving, reading back and clearing a description; the title, dates, tags and `completed_at` do not change; a completed task can be edited.
- **Unknown handle:** `update_task_description` and `get_task_detail` with a valid UUID that no task has (also with `user_id=1`): `task_gone`, nothing written or returned; same response as for a malformed handle. `task=1` and `task=<db id of an existing task>` give `task_gone`. Malformed handles give `task_gone` with no 500.
- No session: nothing written or returned; foreign or missing `Origin`: `origin`, nothing written.
- A 1 MB description is rejected without a 500 and writes nothing; the database `CHECK` rejects a direct insert of 2001 characters.
- 20 concurrent saves with different texts leave exactly one of them.
- `list_tasks` output has no description field and its size does not depend on description length.

Rendering tests:
- The payloads `</textarea><script>alert(1)</script>`, `<img src=x onerror=alert(1)>`, `" autofocus onfocus=alert(1) x="` and `[a](javascript:alert(1))` are shown as text in the dialog, with no element or attribute created from them, and are in no URL or error message.
- No description text is in the server-rendered page HTML.

Markdown rendering tests (unit tests of the renderer, A8, A9):
- Paragraphs, headings (`#` shown as level 3), emphasis, strong, strikethrough, inline code, code blocks, block quotes, ordered (with start) and unordered lists, task-list markers (disabled checkboxes), tables, horizontal rules and hard breaks give the expected elements.
- `[a](https://example.org)` and `<mailto:a@b.c>` become links with `target="_blank"`, `rel="noopener noreferrer nofollow"`, `referrerpolicy="no-referrer"` and no `title`; `[a](javascript:alert(1))`, `[a](JAVASCRIPT:x)`, `[a]( javascript:x)`, `[a](data:text/html,x)`, `[a](vbscript:x)`, `[a](/relative)` and `[a]()` give the text `a` and no link.
- `<script>alert(1)</script>`, `<img src=x onerror=alert(1)>` and `<b>x</b>` are shown as literal text; no element other than the allowed list is ever produced.
- `![t](https://example.org/t.gif)` produces no `<img>`.
- A bare `https://example.org` in text is not a link.
- 2000 characters of `>`, of `- `-nesting and of `[` render in under 100 ms with at most 20 nested levels.

Dialog tests:
- With a description the dialog shows the rendered block and an Edit button; Edit shows the text area with the source; leaving it saves and shows the rendered saved value; a failed save stays in edit mode.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
