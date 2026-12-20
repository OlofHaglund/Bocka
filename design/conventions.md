# Conventions

Rules that apply across user stories and areas.

## Single owner

- The app is self-hosted: one instance has one owner, protected by one password (AU006, AU002). There are no user accounts, no email and no user id. All tasks, tags and views belong to the owner, so queries have no owner filter.
- The password hash lives in the singleton row `instance` (`id = 1`); `password_hash IS NULL` means "not set up" (AU006). Data-limit transactions (create task, uncheck, tags, views) serialise on `SELECT 1 FROM instance WHERE id = 1 FOR UPDATE`.
- Limits on tasks, tags, views and rates are per instance.

## Who is calling

- Every server function except setup and login requires a valid session. Being logged in is the only permission; no request field or argument can grant or change it.
- State-changing server functions resolve the session token with `session::authenticate`. Without a valid session they write nothing and redirect to `/login`.
- Read-only server functions check the request's `Option<Authenticated>` extension (set by `session_layer`). `None` is an error with status 401, never rows and never a 500.

## Malformed and oversized requests

- A request body may have 128 KB (the restore upload 8 MiB): room for everything the app allows, percent-encoded in any script. A server function request that the framework cannot read (missing or repeated field, body too large) is answered with 400 and a fixed text; the function does not run. (A plain form post sent before hydration is redirected by the framework instead.)

## JavaScript

- Bocka requires JavaScript and WebAssembly (owner decision): dialogs, menus, pinning and reminders need them. Plain form posts and the menu link that work without them only cover the time before the page is hydrated; new features need no such fallback.

## Requests

- Every state-changing server function starts with `auth::http::guard()`, which runs the Origin check. Read-only ones don't need it. A test goes through every server function and fails for one that is neither guarded nor on its list of read-only functions. Two on that list store something that is not taken from the arguments: `list_tasks` (the time zone from the owner's own `tz` cookie) and `push_public_key` (the key pair, made on first use).
- All SQL uses bound parameters. SQL text is never built from request data, not even from a whitelisted value: a whitelisted choice (such as a view) selects one of several fixed queries.
- Request values that choose something (view, time zone) are checked against a fixed list, or, for a tag or custom view, are a UUID handle that must exist. An unknown value falls back to the default and is never echoed, logged in full, or placed in a URL.
- A rule or filter that the owner can define (a custom view) is stored as typed data (enums, dates, integers, handles) and evaluated by fixed SQL. It is never stored or run as query text.

## Identifying a record from the browser

- The browser never sees a database id. A record that the browser must name (for example a task to check) has a **handle**: a random UUID column (`public_id`, `gen_random_uuid()`, 122 random bits) next to the internal id.
- The handle is only a name, not a permission: access comes from the session alone. Queries use `WHERE public_id = $1` with the handle parsed strictly as a UUID, and never accept a database id or any other number in its place.
- A handle that is malformed or unknown gives the same result (`task_gone` for tasks): no write, and no way to tell the cases apart. Handles still hide database ids and keep guessing and probing pointless; there is no "another owner's handle".
- A task handle is sent in the POST body only, never in a URL. A **tag or custom-view handle** is also the only name a link to that view can carry, so it may appear in the GET URL `/?view=tag:<uuid>` or `/?view=custom:<uuid>` (read only; a copied link is useless without a session). It can be seen in the browser history, an access log or a screenshot; `Referrer-Policy: same-origin` keeps it from other sites. Accepted; look at it again if views can ever be shared. No handle is logged. Handles are server-generated, so they may appear in a form field, an attribute, a link or an element id (unlike user-written text).
- The **same text never names two things**: names and titles are never used as handles, and no URL ever carries a title, a tag name, a view name or a description.

## State changes that can be repeated

A state-changing server function sets a stated target (`completed = true`), never "toggle". Repeating or replaying it gives the same state, and must not move timestamps that already record the first change.

There is no one-time number in requests, so an old request of the owner can be replayed and sets the state it states. Another site is stopped by the Origin check, and anyone else needs the cookie. Accepted.

Checking and editing have no rate limit: each call changes one row and adds none. Only creating is limited. Add a limit at the reverse proxy if load shows it.

The login throttle, also used by setup and change password, checks first and records afterwards, so requests at the same moment can pass a limit by a few attempts. Accepted, since it only slows down guessing; the limits on creating are exact, because they run inside the `instance` lock.

## Time zone and "today"

- "Today" is a calendar day in the owner's time zone. Dates are stored without a zone (`date`), instants as `timestamptz`.
- The browser sets a cookie `tz` with its IANA zone name (`Intl.DateTimeFormat().resolvedOptions().timeZone`; `Path=/; Max-Age=31536000; SameSite=Lax; Secure`). It is not HttpOnly, because script writes it. It is not a credential and never grants access.
- The server accepts the cookie value only if it is at most 64 characters and is in the set of names loaded from Postgres `pg_timezone_names` at start. Anything else (missing, unknown, malformed) means `UTC`. The zone is passed to SQL only as a bound parameter (`now() AT TIME ZONE $tz`).
- The server computes today and tomorrow in SQL, in one statement with the query that uses them. The server tells the browser today's date (for prefilling forms) in the same response, so both agree.
- The cookie is written by script, so the first page, and the first one after the zone changes, uses `UTC` or the old zone until the page has fetched the list again. The owner can also set the cookie to any valid zone and so move "today"; that changes only their own view. Both accepted; the alternative is a stored setting.
- Tests need a clock: service functions take an optional `now` for tests, or tests backdate stored timestamps.

## Results and errors

- A failed form action redirects to the page with `?error=<code>`. The texts are in a messages module, like `auth/messages.rs`.
- A form action on a view page redirects back to the same view (see [views.md](views.md)).
- Functions called from a dialog (auto-save, create view) do not redirect: they return the saved values or an error code (`ServerFnError` carrying only the code), which the dialog turns into a text from the messages module. Origin and session failures use the codes `origin` and `unauthenticated`.
- A database failure shows the generic error text (`server`), with the details only in the log. Never show partial results.
- User-written text is never placed in a URL.

- Functions called from dialogs set a status next to the code: 401 no session, 403 `origin`, 404 `task_gone` or `tag_gone`, 500 `server`, and 400 for every other rule or limit.

## Showing user-written text

User-written text is rendered only as a plain text node (Leptos escaping). It is never used in `inner_html`, an attribute (including `aria-label`, `title`, `value` set from text), a link or a URL. A control that needs the text as its name uses a `<label>` containing the text node, or `aria-labelledby` pointing at the id of an element that holds the text node (the id is built from the handle, never from the text). Multi-line text (a description) goes in a `<textarea>` as its content or property. This holds in every place the text appears: rows, pane, autocomplete entries, `Create new tag <name>`, dialogs, chips and error messages.

## Dialogs and auto-save

Applies to the task detail view (TK004) and the create-view dialog (VL002).

- A dialog is a modal pop-up (`<dialog>` opened with `showModal()`): focus moves into it when it opens (to the title field, or the name field), stays inside while open, and returns to the control that opened it when it closes (the task title button, the Create new View button).
- It closes with Escape (when no autocomplete list or month calendar is open: Escape closes that first), with a close button (an "x" with an accessible name), and by clicking the backdrop. Closing flushes a pending save first (a field that was changed and not yet left is saved on close).
- Its open or closed state is **not** in the URL, and a reload closes it. The page's URL, history and Referer never contain a task handle.
- **Auto-save** (detail view only): each field saves when the user leaves it (blur), and a date or a tag when it is picked. There is no Save or Cancel button. A field has at most one save in flight; changes made meanwhile are saved after it, in order, so an older answer cannot overwrite a newer value. Text fields are not saved on every keystroke.
- A status line (`aria-live="polite"`) shows "Saving...", "Saved", or "Not saved: <text of the error code>". A failed save (validation, `task_gone`, `task_limit`, network, 401) leaves the user's text in the field, marks it invalid, keeps the old value in the database, and is retried the next time the field changes or is left. An empty title or a start date after the due date is such a failure (shown with the error text), never stored. When the dialog is closed with a failed field, the list shows the stored values.
- After a successful save the dialog shows the values returned by the server, and the list behind it is fetched again.
- The create-view dialog has a Create button (a view is created once, not auto-saved).

## Logging

Never log user-written content. Log ids and lengths instead. Never log handles or raw cookie, date or view input.

## Caching

`/` (with any query) and the server functions under `/api/` get `Cache-Control: private, no-store`, so a proxy, a shared cache or the back button on a shared device doesn't show the owner's data to the next person after logout. Pages also send `Referrer-Policy: same-origin`, so a view handle in the URL is not passed to other sites (see Security headers). Every other response (scripts, WebAssembly, styles) gets `Cache-Control: no-cache`: the browser keeps the file but asks whether it changed, so a page never runs the code of an older version after an upgrade.

## Thread stacks

Rendering a page on the server uses a lot of stack, because the whole page is one deeply nested type. The home page needs more than Tokio's default of 2 MiB in a debug build (an overflow stops the whole server), so the server gives each worker thread 16 MiB (`WORKER_STACK_BYTES` in `main.rs`) and the tests do the same (`RUST_MIN_STACK` in `.cargo/config.toml`). The memory is only reserved, not used. A release build needs between 0.5 and 1 MiB for a list of 500 tasks (measured 2026-12-19). The view code is not restructured to need less.

## Generating the route list

`generate_route_list` (Leptos) renders the app once to find its pages, and meanwhile stops data loading in the whole process (`SuppressResourceLoad` in `leptos_server`). A page that is rendered at that moment waits for its data for ever: the response starts and its body never ends. So the list is generated once per process (`ROUTES` in `src/router.rs`), before the first request is served. Never call `generate_route_list` anywhere else.

The tests used to generate it for every test, so now and then a page in another test hung (`HANG:` in the output). The server itself always generated it once, before listening, and was never affected.

## Security headers

`src/security_headers.rs` adds these to every response (pages, server functions, `/settings/*`, static files, `/sw.js`, `/healthz`):

- `Content-Security-Policy`: `default-src 'self'; script-src 'self' 'wasm-unsafe-eval' 'nonce-<per request>'; style-src 'self'; img-src 'self' data:; connect-src 'self'; worker-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; object-src 'none'`. No `'unsafe-inline'` for scripts or styles.
- `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin`, `X-Frame-Options: DENY` (old browsers; `frame-ancestors` is the real rule), `Cross-Origin-Opener-Policy: same-origin`, `Permissions-Policy: camera=(), microphone=(), geolocation=(), payment=(), usb=()` (notifications and push stay allowed).
- No HSTS: the reverse proxy sets it.

Inline scripts: the only ones are Leptos's own (hydration bootstrap, streamed resource data, and in `cargo leptos watch` the live-reload script). Leptos gives each a per-request nonce; the shell (`app.rs`) puts the same nonce into that page's policy. Responses that are not rendered pages get the policy without a nonce, so no inline script runs there. Own scripts are never inline: browser helpers are compiled into the WebAssembly bundle's JavaScript snippets under `/pkg/`.

Inline styles: none. A `style` attribute, even one set from the browser with `setAttribute`, is blocked by `style-src 'self'`, so an element that needs a computed position gets it through the style object (`element.style.left = ...`, which the policy allows), as the context menu does. New code must not use `style=`, `<style>` or `style:` bindings.

Debug builds also allow `connect-src ws://127.0.0.1:3001 ws://localhost:3001` for the live-reload socket; release builds do not.
