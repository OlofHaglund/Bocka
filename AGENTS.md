# AGENTS.md

Instructions for AI coding agents (and humans) working on this repository.
This file is self-contained: everything needed to work on the project is here
or in the files it links to, except the owner's design language ("Design" below).

## Project Summary

Bocka, a self-hosted to-do list web application. Leptos 0.8 (Rust, SSR + hydration) on axum. All data is in one `redb` file (`DATA_FILE`, no SQL; `design/storage.md`); packaged as one container with a volume (compose or Kubernetes, DP001). The browser works on a copy of the data and syncs with the server (`design/sync.md`); with `LOCAL_ONLY` there is no server data. Self-hosted with a single owner and one password (no accounts, no email). Implemented: first-run setup (AU006), login (AU002) and long-lived sessions (AU003), change password (AU007), command-line password reset (AU008), create task with optional due and start dates (TK001), list tasks (TK002), check tasks (TK003), the Today/Tomorrow/All views with a left pane (VL001), editing tasks in a detail dialog with auto-save (TK004), descriptions written in Markdown and rendered when not edited (TK005), tags with autocomplete (TA001) and sub tags written with `/` (TA003), tag views from links (TA002) and custom views (VL002), recurring tasks (TK001 update), events (EV001) with task phases per event (Before, On the start day, During, After; EV001 update), reminders with browser push and an in-app popup (TK006), running as an installed app (APP008), working offline and syncing several devices (APP010), and the settings page with JSON backup, restore, change password and log out (APP001–APP004), turning notifications off and on per device (APP005, APP006), dark mode (APP007), the running version in the settings (APP009), the user guide of the running version at `/doc` (DOC001), and deleting tasks with undo (TK007) and custom views and events (VL003), pinning views, events and tags to the top of the pane (VL004), editing custom views (VL005) and events (EV003), hiding old events whose tasks are done (EV004) and removing them from the settings (EV005), completed tasks in the settings and their removal after a month (TK016), renaming and deleting tags (TA004), subtasks (TK009: one level, added from the parent's detail dialog, shown indented under the parent or with "in: <parent>", or with "Create subtask" in the context menu, "Are all subtasks done?" before a parent is checked), connecting a task as a subtask by dragging it onto another (TK010: drag handle, long press on touch, a drop zone to make it independent, Undo, and "Make subtask of…" / "Make independent" in the context menu), changing the order of the tasks by dragging or with "Move up" and "Move down" (TK017), delaying a task to tomorrow or another day from the context menu (TK011), actions that create new tasks when a task is checked (TK012), a timer per task with its own actions (TK013), actions that change the title or notify the devices (TK014), and task templates (TK008, one-click use from the create form) and event templates (EV002, the event with its tasks, used from the create-event dialog), both with subtasks (TK015), made with "Save as template" and managed on the Templates page, which lists an event template's tasks by phase (EV002 update). In an event view, tasks move between phases by dragging or from the context menu (EV007), and a checked repeating task whose next date is after its phase leaves the list (EV006). A GitHub Actions workflow builds a distroless image and publishes it to GHCR and Docker Hub (PB001). Features are described as user stories in `user-stories/`.

## Layout

- `Cargo.toml`: dependencies, `ssr`/`hydrate` features and cargo-leptos settings.
- `.cargo/config.toml`: test settings: a larger stack (`design/conventions.md` "Thread stacks").
- `src/main.rs`: server entry point (config, data file, background work) and the `reset-password` subcommand (AU008).
- `src/lib.rs`: module list and the browser (`hydrate`) entry point.
- `src/app.rs`: Leptos UI: HTML shells (the server only makes `/login` and `/setup`; the browser makes the rest) (`<html data-theme>` from the `theme` cookie), router and pages (`/`, `/login`, `/setup`, `/settings`, `/templates`).
- `src/theme.rs`: the `Theme` enum (`system`, `light`, `dark`), the cookie parser (anything else is `system`) and `current()` (APP007; both targets).
- `src/config.rs`: environment configuration (`DATA_FILE`, `TRUST_PROXY`, `LOCAL_ONLY`; stops with instructions when it finds the settings of a version with Postgres).
- `src/clock.rs`: the time as the storage keeps it. `src/random.rs`: random bytes. Both for the server and the browser.
- `src/background.rs`: what runs while no page is open: ends timers (every 5 s), sends the notifications of actions (5 s) and reminders (30 s), forgets deleted tasks, and cleans up every hour.
- `src/pages.rs`: setup (choose password) and login pages; re-exports `HomePage`, `SettingsPage` and `TemplatesPage`. `src/pages/home.rs`: the home page (no header; right pane with notice and error banners, create form with tag autocomplete and prefill (and the Phase select in an event view), the "Sub tags" and "in parent" links of a tag view, lists (an event view in four phase sections, each with "Add task"), `tz` cookie script). `src/pages/left_pane.rs` (views, events, tags, Create new View and Create new Event buttons, the templates, documentation and settings icons as links to `/templates`, `/doc` and `/settings`), `src/pages/settings.rs` (the settings page: Backup link, Restore form, Change password form, Notifications switch, Appearance (theme), Log out button, About with the version and the link to `/doc`, banners), `src/pages/old_events.rs` (the "Old events" section of the settings, EV005), `src/pages/completed.rs` (the "Completed tasks" section of the settings, TK016), `src/pages/notifications.rs` (the "Notifications on this device" switch), `src/pages/context_menu.rs` (the shared accessible menu shell `MenuPopup` and the context menu with "Delete", "Save as template" on events, "Make subtask of…" on tasks and "Make independent" on subtasks, used by the pane and the task rows), `src/pages/connecting.rs` (TK010: the drag state provided as context by the home page, the valid-target rule of the page, the "Drop here to make it a task of its own" zone, the "Moved to subtasks of <parent>." banner with Undo, and the "Make subtask of…" dialog; TK017: where on a row a drop lands, "Move up" and "Move down"), `src/pages/delaying.rs` (TK011: the "Delay to…" dialog with the calendar and the "Delayed to <date>." banner), `src/pages/pinning.rs` (VL004: "Pin"/"Unpin" and its error banner), `src/pages/deleting.rs` (the undo banner and the confirmation dialog for a view or event), `src/pages/task_rows.rs` (rows: drag handle, checkbox, title button, tag links, dates; the `drop-target` class while dragging), `src/pages/dialog.rs` (the shared modal `<dialog>`), `src/pages/task_dialog.rs` (the detail view and its save queue, with "Save as template"; the description shown rendered with an Edit button; one "Phase in <event>" select per event), `src/pages/markdown.rs` (Markdown descriptions, TK005: `parse` turns the source into a typed tree of allowed elements with `pulldown-cmark`, applying the link, image, raw-HTML and nesting rules, and the `Markdown` component builds it as Leptos elements, never `inner_html`), `src/pages/view_dialog.rs` (create and edit a custom view, VL002, VL005), `src/pages/event_dialog.rs` (create and edit event with the pause checklist and the Template select, EV002), `src/pages/pause_list.rs` (the list of recurring tasks to pause with "Select all", used by the event and the event template dialog), `src/pages/templates.rs` (the Templates page: task and event template lists with Edit, Delete, Create task or Use, the delete confirmation), `src/pages/template_lines.rs` (the task lines of an event template grouped by phase, with their days or due dates, used by the Templates page and the create-event dialog), `src/pages/template_dialogs.rs` (the task and event template edit dialogs with a phase per task line, subtask lines (TK015), explicit Save), `src/pages/task_choice.rs` (the "Choose tasks" dialog that copies existing tasks into an event template's lines), `src/pages/template_menu.rs` (the create form's templates button and its one-click menu, the "Saved as template." banner), `src/pages/subtasks.rs` (the "Are all subtasks done?" confirmation, provided as context by the home page, the "Create subtask" dialog of the context menu, and the detail view's Subtasks section with "Add subtask", TK009), `src/pages/actions.rs` (the detail view's "When checked" section, TK012), `src/pages/timers.rs` (TK013: the countdown provided as context by the home page, the "Time is up" lines, the timer controls of the detail view), `src/pages/tag_suggest.rs` (autocomplete list, `#word` title field, "+" tag picker), `src/pages/tag_chips.rs` (removable chips, and `TypedText`: a typed text shown with its tags, without `#`), `src/pages/tag_dialogs.rs` (the "Rename" and "Delete" dialog of a tag, TA004), `src/pages/call_form.rs` (a form for a server function that can be answered on the device), `src/pages/browser.rs` (browser-only JavaScript helpers, no-ops on the server), `src/pages/date_picker.rs`: the calendar field (with the Repeat section for the due date) and date text helpers.
- `src/backup/`: backup and restore (APP001, APP002; `design/backup-format.md`, `design/settings.md`), for the server and the browser except `http.rs`. `v1.rs` (typed records of format version 1; a future version gets its own module and a converter), `format.rs` (envelope check, error type with code and position, reader dispatch per version), `instant.rs` (RFC 3339 parsing), `check.rs` (pure validation that feeds every record to the app's own rule functions: title, description, dates, recurrence parser, reminder time, tag names, view, event and template rules, limits), `book.rs` (makes the file, without secrets, and restores a checked one, all or nothing; marks passed reminders as sent), `http.rs` (the axum routes `GET /settings/backup.json` and `POST /settings/restore` with its own 8 MiB body limit, merged before the session layer).
- `src/auth/`: the owner's password and sessions. `api.rs` (server functions: setup, login, change_password, logout, logout_others), `messages.rs` (error codes to texts), server-only: `service.rs` (setup/login/change-password/logout use cases), `cli.rs` (the `reset-password` use case), `instance.rs` (the password hash), `validation.rs`, `password.rs` (argon2 + semaphore), `session.rs` (tokens, cookies, stored sessions), `throttle.rs` (login-failure limits), `request.rs` (client IP, Origin check), `http.rs` (server function glue), `middleware.rs` (session layer, page redirects by setup and login state; `/password` leads to `/settings`), `tests.rs` and `tests/` (tests per story; `tests/harness.rs` is the shared HTTP test harness and `tests/data.rs` has helpers for the stored data, both also used by the task tests).
- `src/tasks/`: tasks, tags, views, events and templates. `api.rs` (the DTOs `TaskView`, `TaskList`, `TaskDetail` (with its events as `TaskEvent`, and its parent or subtasks as `TaskRef` and `SubtaskItem`), `TagView`, `ViewLink`, `EventLink`, `RecurringTask`, `Prefill` (with `PhaseDates` in an event view); server functions `create_task` (with `remind_at` and an optional event phase), `set_task_completed`, `list_tasks`, `get_task_detail`, `update_task_title`, `update_task_description`, `update_task_dates` (with `remind_at`)), `tag_api.rs` (`add_task_tag`, `remove_task_tag`, `search_tags`; the read-only `get_tag_usage`, `rename_tag` and `delete_tag`, TA004), `view_api.rs` (`create_view`; the read-only `get_view` and `update_view`, VL005), `delete_api.rs` (`delete_task`, `undo_delete_task`, `delete_view`, `delete_event`), `delay_api.rs` (`delay_task`, TK011), `pin_api.rs` (`set_pinned`, VL004), `event_api.rs` (`create_event` with an optional event template, the read-only `get_event` and `update_event`, EV003, `list_recurring_tasks`, `set_task_event_phase`, the read-only `list_old_events` and `delete_old_events`, EV005), `completed_api.rs` (DTOs `CompletedTask`, `CompletedList`; the read-only `list_completed`, `set_keep_completed`, `reopen_task`, TK016), `subtask_api.rs` (`create_subtask`, TK009; `set_task_parent` and the read-only `list_parent_candidates`, TK010), `order_api.rs` (`move_task`, TK017), `action_api.rs` (`save_task_actions`, TK012), `timer_api.rs` (`start_timer`, `stop_timer`, the read-only `list_timers`, TK013), `template_api.rs` (DTOs `TaskTemplate`, `EventTemplate`, `TemplateTask`, `TemplateList`, `TaskChoice`; `list_templates`, `list_task_choices`, `create_task_from_template`, `save_task_template`, `save_event_template`, `save_task_as_template`, `save_event_as_template`, `delete_template`), `messages.rs` (error codes to texts), `views.rs` (the `View` enum: Today, Tomorrow, All, Tag, Custom, Event), `tags.rs` (pure tag syntax: title split, tag names with sub-tag segments and ancestors, token under the caret), `validation.rs` (title, description, date, reminder-time and handle rules) and `recurrence.rs` (recurrence rules: strict field parser, next-date arithmetic, description text, DTO `RecurSpec`; see `design/recurrence.md`) and `phases.rs` (event phases: the `Phase` enum, due-date fit and marker, a template line's due date and its preview in the dialog), `actions.rs` (actions of a task: triggers, types, setting rules, TK012), `timers.rs` (timer length, countdown text and DTOs, TK013) and `subtasks.rs` (the pure subtask rules `check_link`, `check_rule`, `check_completion`, shared by create, restore and TK010); `custom_views.rs` (view name, mode, ranges, window and tag rules), `events.rs` (event name, period, tag and pause rules), `templates.rs` (template rules: offsets, length, task lines, built on the task and event rule functions), `delay.rs` (the rule for the dates of a delayed task), `timezone.rs` (the `tz` cookie), `book.rs` (below), `error.rs`, `http.rs` (Origin guard and session start, redirects for form actions, status and code for dialog functions).
- `src/tasks/book.rs`, `src/tasks/book/`: the rules and data of tasks, tags, views, events and templates (`design/storage.md` "The book"). What each server function does with it is in `*_api.rs` as an `Ask`, `Change` or `Submit` (`src/tasks/calls.rs`), for the server and the device. `records.rs` (the stored records), `zone.rs` (time zones), `tags.rs`, `create.rs`, `subtasks.rs`, `order.rs` (the order of the tasks, TK017), `pins.rs`, `list.rs` (the home page's lists and the pane), `check.rs` (check and uncheck), `edit.rs` (the detail view, delaying), `actions.rs`, `titles.rs`, `timers.rs`, `delete.rs` (with undo), `completed.rs` (old completed tasks), `views.rs`, `events.rs` (with the tasks they pause), `templates.rs`, `tag_edit.rs` (rename and delete a tag), `reminders.rs` (what is due, the popup, the waiting notifications).
- `src/reminders/`: reminders (TK006, `design/reminders.md`). `api.rs` (DTO `DueReminder`; server functions `save_push_subscription`, `remove_push_subscription`, `push_public_key`, `due_reminders`; also compiled for the browser), server-only: `endpoint.rs` (push endpoint allow-list and subscription key checks), `keys.rs` (VAPID key pair, generated once, redacted `Debug`), `store.rs` (subscriptions), `sender.rs` (the `PushSender` trait, the real `WebPushSender` on `web-push-native` + `reqwest`, and the `RecordingPush` fake), `delivery.rs` (sends one notification to every device; the limits of a pass). `public/sw.js` is the service worker; `src/pages/reminders.rs` is the popup and the subscribe flow.
- `src/docs.rs`: the user guide at `/doc` (DOC001, `design/documentation.md`): serves the Jekyll build of `docs/` from `<site root>/doc`, with its own Content-Security-Policy.
- `doc-build/`: building the guide for `/doc` with Jekyll and Just the Docs: `Gemfile` and `Gemfile.lock` (pinned with checksums), `_config.yml` (the app's settings over `docs/_config.yml`) and `build.sh` (used by the `Containerfile` and `scripts/docs.sh`).
- `scripts/docs.sh`: builds the guide in a Ruby container into `public/doc` (git-ignored), which `cargo leptos build` copies into the site.
- `src/router.rs`: the complete axum router (pages, server functions, static files, layers), built here for both `main.rs` and the HTTP tests.
- `src/device/`: the data in the browser, all of it or a copy (APP010, `design/storage.md` "On a device"), browser only: `mod.rs` (start, answers the calls), `storage.rs` (IndexedDB), `calendar.rs` (days from the browser), `background.rs` (timers and cleanup while the app is open), `tabs.rs` (other tabs), `backup.rs` (download and restore). What differs with `LOCAL_ONLY=true` is in `src/pages/local.rs`; its service worker is `public/sw-local.js`.
- `src/sync/`: keeping the devices and the server alike (APP010, `design/sync.md`): `mod.rs` (what is sent), `op.rs` (`Op`, every changing call as the queue stores it, and the field it sets), `copy.rs` (the device's queue and taking over an answer), `replay.rs` (making a waiting change again), server-only: `server.rs` (handles a request), `times.rs` (when each field changed), `http.rs` (`POST /sync`). `src/device/sync.rs` is the loop in the browser, `src/pages/sync_notice.rs` and `sync_state.rs` what the owner sees.
- `src/health.rs`: `/healthz` endpoint for Kubernetes probes.
- `src/storage.rs`, `src/storage/`: the storage (APP010, `design/storage.md`), for the server and the browser except `file.rs`. `storage.rs` (the traits `Read` and `Write` that the app's logic is written on, `Table`, `StorageError`), `file.rs` (the server's `redb` file), `memory.rs` (records in memory with a list of changes, for the devices), `tests.rs` and `tests/`.
- `src/security_headers.rs`: response headers for every response (CSP with a per-request nonce on pages, `frame-ancestors 'none'`, `nosniff`, `X-Frame-Options`, COOP, `Permissions-Policy`; see `design/conventions.md` "Security headers").
- `scripts/image-tags.sh`: image tags for a git ref (PB001; `main` and `main-<sha>`, `vX.Y.Z` and `latest`, or failure).
- `scripts/check-workflow.sh`: static checks of the workflows (PB001), including `actionlint`.
- `.github/workflows/checks.yml`: fmt, clippy, build and tests, for pull requests and before every publish. `.github/workflows/audit.yml`: `cargo audit`, also weekly; warns and blocks nothing. `.github/workflows/container-image.yml`: calls `checks.yml`, then builds, smoke tests and publishes the image (PB001, `design/release.md`). `.github/dependabot.yml`: update PRs for the pinned actions and the guide's gems.
- `scripts/smoke-deploy.sh`: DP001 smoke test: builds the image and checks the Kubernetes manifest (`podman kube play`) and `compose.yaml` (skipped without a compose tool). Options `--skip-build` (needs a current image), `--only image|kube|compose`.
- `scripts/browser-test.py`: browser regression test with headless Firefox (Python standard library only) against the built app and a throwaway data file: creating, checking and editing tasks, the calendar, tag autocomplete, the context menu, dragging, creating and editing views, renaming and deleting tags, the mobile layout, theme and logout. With `--local` it tests Bocka without a server (`LOCAL_ONLY`): the ordinary scenarios that fit, and storage in the browser, two tabs, backup and restore, offline use and time zones. Options `--local`, `--build`, `--only`, `--list`.
- `examples/edit-test-data.rs`: edits the data file of a running test server, only for `scripts/browser-test.py`.
- `style/main.css`, `public/`: stylesheet and static assets (`public/sw.js`, the service worker for push and the offline page, served at `/sw.js`; `manifest.webmanifest`, `icons/`, `fonts/`, `offline.html` and `offline.css` for the installed app, `design/pwa.md`).
- `.env.example`: configuration template (copy to `.env`, git-ignored).
- `Containerfile`, `.containerignore`/`.dockerignore`: the app image (multi-stage, distroless runtime without a shell, non-root UID 10001, no secrets). `compose.yaml`: the app and its volume. `deploy/kubernetes/`: `bocka.yaml` (PVC, Deployment, Service), `ingress.example.yaml`. See `design/deployment.md` and the README "Self-hosting" section.
- `README.md`: setup, run commands, dependencies, and required configuration.
- `todo.md` (optional, git-ignored): the maintainer's local planning list.
- `docs/`: the user guide, published at bocka.olofhaglund.name by GitHub Pages and built with the same theme for the app at `/doc` (one page per area, `installation/` for setup).
- `user-stories/`: user stories with abuse cases and mitigations.
- `SECURITY.md`: how to report vulnerabilities, scope.
- `.cargo/audit.toml`: `cargo audit` ignores, each with its reason.
- `design/`: UI designs (`Home-Screen.md`, `login-screen.md`, `TK001-create-task.md`, `TK002-task.md`, `Left-Pane.md`) and shared specifications (`visual-design.md`, `task-model.md`, `conventions.md`, `views.md`, `tags.md`, `events.md`, `recurrence.md`, `reminders.md`, `settings.md`, `backup-format.md`, `deleting.md`, `templates.md`, `deployment.md`, `release.md`, `pwa.md`, `actions.md`, `timer.md`, `documentation.md`, `storage.md`, `sync.md` and `local-first.md`).

## Ways of Working

Work is split into three roles. One agent may take several roles, except that
**the same agent never writes both the implementation and its tests**.

### Lead (default)
- Turn a request into a user story (what the owner asked for only) and shared
  design notes in `design/`. Ask the owner when a decision changes the design;
  write every decision you make yourself in `design/`, marked as chosen by the
  team, and tell the owner about the ones they can notice.
- Hand implementation and tests to separate agents, review their reports,
  record their decisions, and run the full verification at the end.
- Keep this file and `README.md` up to date.
- Keep the user guide in `docs/` up to date: every change the owner can see or
  use is described there in the same piece of work, before it is called done.
  Write for someone using the app, in plain words: what it does and how to use
  it, with the button names as shown on screen. No code, file names, story IDs
  or design reasons (those go in `design/`). Compare the text with the finished
  app, not with the plan.

### Developer
- Implement exactly what the user story and `design/` say; small, focused,
  readable changes that follow the existing patterns and file layout.
- Document every module, function and type (Rust doc comments).
- Do not write new tests (a separate agent does); update existing tests only
  where the spec changes their expectation, and say which and why.
- Report: files changed and why, decisions beyond the spec, verification run.

### Abuse case analyst (mandatory for every story)
- Every user story has abuse cases: actor, target asset, goal, abuse path,
  impact and likelihood (Low/Medium/High), ordered by risk.
- Every abuse case has at least one preventive and one detective control, in
  the story's Mitigations table, and its checks in "Validation checks (tests)".
- Accepted risks go to `SECURITY.md` when someone running Bocka needs to know them,
  otherwise to `design/`, with the reason. Open issues go to GitHub issues.

### Tester
- Write tests for every validation check and abuse case of the story; never
  change production code. A test that finds a bug stays, marked
  `#[ignore = "BUG: <what is wrong>"]`, and is reported; every fixed bug keeps
  its test as a regression test.

## Design

Follow the design language in `~/Documents/Design-Language/` (start with its `README.md`, then only the files relevant to the task). It is the owner's shared reference and is not part of this repository; without access to it, follow `design/visual-design.md`.

- What is **Set** there applies to every change of how the app looks, behaves or words things. What is **Open** is decided here: keep to `design/visual-design.md`, and tell the owner about new choices.
- Write deviations in `design/visual-design.md`, with the reason. Don't edit the design language from this project; propose changes to the owner.
- It never overrides the security rules, such as the Content-Security-Policy (`design/conventions.md`): no fonts, styles or images from other servers.

## Working Guidelines

- New user stories always have abuse cases, and there are tests for both.
- There is no list of gaps or assumptions. A trade-off is described where it belongs (`design/`, `SECURITY.md` or the user guide), and changed there when it changes.
- A new server function for tasks gets `#[server(protocol = …)]` and an `Ask`, `Change` or `Submit` (`design/storage.md` "Calls"), so it works on a device too. A changing one is added to `Op` in `src/sync/op.rs` with the field it sets.
- **The queue of waiting changes is stored on devices** (`design/sync.md` "The queue"): never rename a changing server function or its arguments, only add optional ones.
- Every new state-changing server function calls the Origin check (`auth::request::check_origin`, via `auth::http::guard()`) and requires a session (see `design/conventions.md`).
- User stories state only what the owner asked for. Anything likely to be shared between user stories or areas goes in `design/`, not in a user story.
- **Stored data must stay readable.** A changed record in `src/tasks/book/records.rs` (or another `Table`) must still read what an older version wrote: add fields with a default, or raise the version of the storage and convert (`design/storage.md`).
- **The backup format is stable** (`design/backup-format.md`): only add optional fields within a version; anything else is a new version with a converter.
- Keep changes small and reversible. Match existing coding conventions and file layout.
- Never put secrets, personal data or user-written text in logs, URLs or test fixtures.
- Don't stop or restart a developer's running server; run your own on another port with a throwaway data file.
- `README.md`: setup, run commands, dependencies, and required configuration. `AGENTS.md` (this file): layout, workflow and maintenance rules.

## Verification

Run each once and read the summary (save long output to a file):

- `cargo test --features ssr` (the whole suite, about half a minute plus compiling)
- `cargo clippy --features ssr --all-targets` and `cargo clippy --lib --features hydrate --target wasm32-unknown-unknown`
- `cargo fmt --check`
- `cargo leptos build` (the real build: debug builds erase component types, so code that passes clippy can still fail here)
- Before a release and after changes to the pages (`src/pages/`, `style/`): `scripts/browser-test.py` after `scripts/docs.sh` and `cargo leptos build` (needs Firefox)
- After dependency changes: `cargo audit`
- After packaging or server-start changes, and changes in `doc-build/`: `scripts/smoke-deploy.sh`
- After workflow or tag changes: `scripts/check-workflow.sh`

Intermittent test failures are investigated case by case and reported to the owner (or as a GitHub issue), not hidden by reruns.

## Expected Outputs

- A clear plan before non-trivial changes.
- A summary of changes: files touched and why.
- Tests run (with results) or suggested.
- README, the user guide in `docs/` and the relevant documentation updated, or a note that the change is not visible to the user.
