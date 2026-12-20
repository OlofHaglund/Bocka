# AGENTS.md

Instructions for AI coding agents (and humans) working on this repository.
This file is self-contained: everything needed to work on the project is here
or in the files it links to.

## Project Summary

Bocka, a self-hosted to-do list web application. Leptos 0.8 (Rust, SSR + hydration) on axum, PostgreSQL through sqlx. Postgres runs as a podman container in development and testing, and in production inside the app's pod (second container, own volume/PVC; compose or Kubernetes, DP001). Self-hosted with a single owner and one password (no accounts, no email). Implemented: first-run setup (AU006), login (AU002) and long-lived sessions (AU003), change password (AU007), command-line password reset (AU008), create task with optional due and start dates (TK001), list tasks (TK002), check tasks (TK003), the Today/Tomorrow/All views with a left pane (VL001), editing tasks in a detail dialog with auto-save (TK004), descriptions written in Markdown and rendered when not edited (TK005), tags with autocomplete (TA001) and sub tags written with `/` (TA003), tag views from links (TA002) and custom views (VL002), recurring tasks (TK001 update), events (EV001) with task phases per event (Before, On the start day, During, After; EV001 update), reminders with browser push and an in-app popup (TK006), running as an installed app with an offline page (APP008), and the settings page with JSON backup, restore, change password and log out (APP001–APP004), turning notifications off and on per device (APP005, APP006), dark mode (APP007), the running version in the settings (APP009), and deleting tasks with undo (TK007) and custom views and events (VL003), pinning views, events and tags to the top of the pane (VL004), editing custom views (VL005) and events (EV003), hiding old events whose tasks are done (EV004) and removing them from the settings (EV005), renaming and deleting tags (TA004), subtasks (TK009: one level, added from the parent's detail dialog, shown indented under the parent or with "in: <parent>", "Are all subtasks done?" before a parent is checked), connecting a task as a subtask by dragging it onto another (TK010: drag handle, long press on touch, a drop zone to make it independent, Undo, and "Make subtask of…" / "Make independent" in the context menu), delaying a task to tomorrow or another day from the context menu (TK011), actions that create new tasks when a task is checked (TK012), and task templates (TK008, one-click use from the create form) and event templates (EV002, the event with its tasks, used from the create-event dialog), made with "Save as template" and managed on the Templates page. A GitHub Actions workflow builds a distroless image and publishes it to GHCR and Docker Hub (PB001). Features are described as user stories in `user-stories/`.

## Layout

- `Cargo.toml`: dependencies, `ssr`/`hydrate` features and cargo-leptos settings.
- `.cargo/config.toml`: test settings: 6 threads (more overload Postgres in the database tests) and a larger stack (`design/conventions.md` "Thread stacks").
- `src/main.rs`: server entry point (config, database, reminders) and the `reset-password` subcommand (AU008).
- `src/lib.rs`: module list and the browser (`hydrate`) entry point.
- `src/app.rs`: Leptos UI: HTML shell (`<html data-theme>` from the `theme` cookie), router and pages (`/`, `/login`, `/setup`, `/settings`, `/templates`).
- `src/theme.rs`: the `Theme` enum (`system`, `light`, `dark`), the cookie parser (anything else is `system`) and `current()` (APP007; both targets).
- `src/config.rs`: environment configuration (secrets redacted in debug output; builds `DATABASE_URL` from `POSTGRES_*` when it is unset, PB001).
- `src/db.rs`: Postgres pool and migrations.
- `src/pages.rs`: setup (choose password) and login pages; re-exports `HomePage`, `SettingsPage` and `TemplatesPage`. `src/pages/home.rs`: the home page (no header; right pane with notice and error banners, create form with tag autocomplete and prefill (and the Phase select in an event view), the "Sub tags" and "in #parent" links of a tag view, lists (an event view in four phase sections, each with "Add task"), `tz` cookie script). `src/pages/left_pane.rs` (views, events, tags, Create new View and Create new Event buttons, the templates and settings icons as links to `/templates` and `/settings`), `src/pages/settings.rs` (the settings page: Backup link, Restore form, Change password form, Notifications switch, Appearance (theme), Log out button, About with the version, banners), `src/pages/old_events.rs` (the "Old events" section of the settings, EV005), `src/pages/notifications.rs` (the "Notifications on this device" switch), `src/pages/context_menu.rs` (the shared accessible menu shell `MenuPopup` and the context menu with "Delete", "Save as template" on events, "Make subtask of…" on tasks and "Make independent" on subtasks, used by the pane and the task rows), `src/pages/connecting.rs` (TK010: the drag state provided as context by the home page, the valid-target rule of the page, the "Drop here to make it a task of its own" zone, the "Moved to subtasks of <parent>." banner with Undo, and the "Make subtask of…" dialog), `src/pages/delaying.rs` (TK011: the "Delay to…" dialog with the calendar and the "Delayed to <date>." banner), `src/pages/pinning.rs` (VL004: "Pin"/"Unpin" and its error banner), `src/pages/deleting.rs` (the undo banner and the confirmation dialog for a view or event), `src/pages/task_rows.rs` (rows: drag handle, checkbox, title button, tag links, dates; the `drop-target` class while dragging), `src/pages/dialog.rs` (the shared modal `<dialog>`), `src/pages/task_dialog.rs` (the detail view and its save queue, with "Save as template"; the description shown rendered with an Edit button; one "Phase in <event>" select per event), `src/pages/markdown.rs` (Markdown descriptions, TK005: `parse` turns the source into a typed tree of allowed elements with `pulldown-cmark`, applying the link, image, raw-HTML and nesting rules, and the `Markdown` component builds it as Leptos elements, never `inner_html`), `src/pages/view_dialog.rs` (create and edit a custom view, VL002, VL005), `src/pages/event_dialog.rs` (create and edit event with the pause checklist and the Template select, EV002), `src/pages/pause_list.rs` (the list of recurring tasks to pause with "Select all", used by the event and the event template dialog), `src/pages/templates.rs` (the Templates page: task and event template lists with Edit, Delete, Create task or Use, the delete confirmation), `src/pages/template_dialogs.rs` (the task and event template edit dialogs with a phase per task line, explicit Save), `src/pages/task_choice.rs` (the "Choose tasks" dialog that copies existing tasks into an event template's lines), `src/pages/template_menu.rs` (the create form's templates button and its one-click menu, the "Saved as template." banner), `src/pages/subtasks.rs` (the "Are all subtasks done?" confirmation, provided as context by the home page, and the detail view's Subtasks section with "Add subtask", TK009), `src/pages/actions.rs` (the detail view's "When checked" section, TK012), `src/pages/tag_suggest.rs` (autocomplete list, `#word` title field, "+" tag picker), `src/pages/tag_chips.rs`, `src/pages/tag_dialogs.rs` (the "Rename" and "Delete" dialog of a tag, TA004), `src/pages/browser.rs` (browser-only JavaScript helpers, no-ops on the server), `src/pages/date_picker.rs`: the calendar field (with the Repeat section for the due date) and date text helpers.
- `src/backup/`: backup and restore (APP001, APP002; `design/backup-format.md`, `design/settings.md`), server-only. `v1.rs` (typed records of format version 1; a future version gets its own module and a converter), `format.rs` (envelope check, error type with code and position, reader dispatch per version), `instant.rs` (RFC 3339 parsing), `export.rs` (explicit column lists in one repeatable-read transaction; no secrets), `check.rs` (pure validation that feeds every record to the app's own rule functions: title, description, dates, recurrence parser, reminder time, tag names, view, event and template rules, limits), `import.rs` (delete all and insert in one transaction under the instance lock, templates included; marks passed reminders as sent), `http.rs` (the axum routes `GET /settings/backup.json` and `POST /settings/restore` with its own 8 MiB body limit, merged before the session layer).
- `src/auth/`: the owner's password and sessions. `api.rs` (server functions: setup, login, change_password, logout, logout_others), `messages.rs` (error codes to texts), server-only: `service.rs` (setup/login/change-password/logout use cases), `cli.rs` (the `reset-password` use case), `instance.rs` (the singleton `instance` row with the password hash), `validation.rs`, `password.rs` (argon2 + semaphore), `session.rs` (tokens, cookies, session table), `throttle.rs` (login-failure limits), `request.rs` (client IP, Origin check), `http.rs` (server function glue), `middleware.rs` (session layer, page redirects by setup and login state; `/password` leads to `/settings`), `tests.rs` and `tests/` (database and HTTP tests per story; `tests/harness.rs` is the shared HTTP test harness, also used by the task tests).
- `src/tasks/`: tasks, tags, views, events and templates. `api.rs` (the DTOs `TaskView`, `TaskList`, `TaskDetail` (with its events as `TaskEvent`, and its parent or subtasks as `TaskRef` and `SubtaskItem`), `TagView`, `ViewLink`, `EventLink`, `RecurringTask`, `Prefill` (with `PhaseDates` in an event view); server functions `create_task` (with `remind_at` and an optional event phase), `set_task_completed`, `list_tasks`, `get_task_detail`, `update_task_title`, `update_task_description`, `update_task_dates` (with `remind_at`)), `tag_api.rs` (`add_task_tag`, `remove_task_tag`, `search_tags`; the read-only `get_tag_usage`, `rename_tag` and `delete_tag`, TA004), `view_api.rs` (`create_view`; the read-only `get_view` and `update_view`, VL005), `delete_api.rs` (`delete_task`, `undo_delete_task`, `delete_view`, `delete_event`), `delay_api.rs` (`delay_task`, TK011), `pin_api.rs` (`set_pinned`, VL004), `event_api.rs` (`create_event` with an optional event template, the read-only `get_event` and `update_event`, EV003, `list_recurring_tasks`, `set_task_event_phase`, the read-only `list_old_events` and `delete_old_events`, EV005), `subtask_api.rs` (`create_subtask`, TK009; `set_task_parent` and the read-only `list_parent_candidates`, TK010), `action_api.rs` (`save_task_actions`, TK012), `template_api.rs` (DTOs `TaskTemplate`, `EventTemplate`, `TemplateTask`, `TemplateList`, `TaskChoice`; `list_templates`, `list_task_choices`, `create_task_from_template`, `save_task_template`, `save_event_template`, `save_task_as_template`, `save_event_as_template`, `delete_template`), `messages.rs` (error codes to texts), `views.rs` (the `View` enum: Today, Tomorrow, All, Tag, Custom, Event), `tags.rs` (pure tag syntax: title split, tag names with sub-tag segments and ancestors, token under the caret), `validation.rs` (title, description, date, reminder-time and handle rules) and `recurrence.rs` (recurrence rules: strict field parser, next-date arithmetic, description text, DTO `RecurSpec`; see `design/recurrence.md`) and `phases.rs` (event phases: the `Phase` enum, due-date fit and marker, a template line's due date), `actions.rs` (actions of a task: triggers, types, setting rules, TK012) and `subtasks.rs` (the pure subtask rules `check_link`, `check_rule`, `check_completion`, shared by create, restore and TK010); all also compiled for the browser, server-only: `custom_views.rs` (view name, mode, ranges, window and tag rules), `service.rs` (create with tags and limits in a locked transaction, split into `validate_new` and `insert_valid` so template use shares it; check/uncheck including moving a recurring task on and its undo; `pause_windows` reads the periods from `event_pauses`), `templates.rs` (template rules: offsets, length, task lines, built on the task and event rule functions), `template_store.rs` (templates: list, save, delete, use, "Save as template", the task lines of `create_event`), `edit.rs` (detail read, title, description and dates updates), `old_events.rs` (which old events are hidden from the pane, EV004), `pin_store.rs` (pin and unpin, the pinned entries of the pane, VL004), `delay.rs` (delay a task: the rule for the new dates and the use case), `delete.rs` (delete a task with its undo snapshot in `deleted_tasks`, undo, purge of expired snapshots), `tag_store.rs` (resolve/create tags with their missing parents, links, orphan cleanup up to the main tag, search; main tags for the pane, sub tags and parent of a tag view), `tag_edit.rs` (where a tag is used, rename and delete a tag, TA004), `view_store.rs` (create, read, update and delete view; the limits and the name space shared with events), `events.rs` (event name, period, tag and pause rules), `event_pause.rs` (moves paused tasks out of an event's period and back, EV003), `event_store.rs` (create, read, update and delete event with its tags and pauses, the tasks of an event template, the recurring-task checklist), `recur_store.rs` (recurrence rows: load, save, delete, rules of many tasks), `subtask_store.rs` (TK009: `link_facts` for the rules, create a subtask, TK010: `set_parent` under the instance lock and `parent_candidates`, complete or reopen a parent's subtasks, the detail and list reads, `nest` for the lists), `action_store.rs` (TK012: save and load actions, run them on a check, undo what they created on an uncheck), `phase_store.rs` (event phases: `set_phase` with the membership check, the phase of a new task, the phases for the detail and event views), `list.rs` (the fixed SQL per view, a tag matching its sub tags too, pane data, prefill, the sub tags and parent of a tag view), `timezone.rs` (`tz` cookie checked against `pg_timezone_names`), `error.rs`, `http.rs` (Origin guard and session start, redirects for form actions, status and code for dialog functions).
- `src/reminders/`: reminders (TK006, `design/reminders.md`). `api.rs` (DTO `DueReminder`; server functions `save_push_subscription`, `remove_push_subscription`, `push_public_key`, `due_reminders`; also compiled for the browser), server-only: `endpoint.rs` (push endpoint allow-list and subscription key checks), `keys.rs` (VAPID key pair in `instance`, generated once, redacted `Debug`), `store.rs` (subscriptions, stored owner zone, the popup list), `sender.rs` (the `PushSender` trait, the real `WebPushSender` on `web-push-native` + `reqwest`, and the `RecordingPush` fake), `scheduler.rs` (`run_once(pool, sender, now)` and the 30-second background loop, which also purges expired undo snapshots and, every hour, expired sessions and old login attempts). `public/sw.js` is the service worker; `src/pages/reminders.rs` is the popup and the subscribe flow.
- `src/router.rs`: the complete axum router (pages, server functions, static files, layers), built here for both `main.rs` and the HTTP tests.
- `src/health.rs`: `/healthz` endpoint for Kubernetes probes.
- `src/security_headers.rs`: response headers for every response (CSP with a per-request nonce on pages, `frame-ancestors 'none'`, `nosniff`, `X-Frame-Options`, COOP, `Permissions-Policy`; see `design/conventions.md` "Security headers").
- `migrations/`: sqlx SQL migrations, applied on server start (instance, sessions, auth_attempts, tasks, tags and task_tags, views and view_tags, task_recurrence with tasks.last_completed_at, events with event_tags and event_pauses, reminders: tasks.remind_at and reminded_for, instance time zone and VAPID keys, push_subscriptions, deleted_tasks for undo, weekday sets, templates: task_templates, task_template_recurrence, event_templates (length optional since EV002's update) with event_template_tags, event_template_pauses and event_template_tasks, sub tags: tags.parent_id, event phases: event_task_phases and event_template_tasks.phase, subtasks: tasks.parent_id with its constraint and triggers (appended, not rewritten), pins: `pinned_at` on views, events and tags, actions: task_actions and action_created_tasks; rewritten for the single-owner schema, so an older dev database must be reset).
- `scripts/db.sh`: podman wrapper for the dev Postgres (`up`, `down`, `status`, `logs`, `psql`, `backup`), and `test [ARGS]`: runs `cargo test --features ssr [ARGS]` against a throwaway Postgres in memory.
- `scripts/image-tags.sh`: image tags for a git ref (PB001; `main` and `main-<sha>`, `vX.Y.Z` and `latest`, or failure).
- `scripts/check-workflow.sh`: static checks of the workflows (PB001), including `actionlint`.
- `.github/workflows/checks.yml`: fmt, clippy, build and tests, for pull requests and before every publish. `.github/workflows/audit.yml`: `cargo audit`, also weekly; warns and blocks nothing. `.github/workflows/container-image.yml`: calls `checks.yml`, then builds, smoke tests and publishes the image (PB001, `design/release.md`). `.github/dependabot.yml`: update PRs for the pinned actions.
- `scripts/smoke-deploy.sh`: DP001 smoke test: builds the image and checks the Kubernetes manifest (`podman kube play`) and `compose.yaml` (skipped without a compose tool). Options `--skip-build` (needs a current image), `--only image|kube|compose`.
- `scripts/browser-test.py`: browser regression test with headless Firefox (Python standard library only) against the built app and a throwaway database: creating, checking and editing tasks, the calendar, tag autocomplete, the context menu, dragging, creating and editing views, renaming and deleting tags, the mobile layout, theme and logout. Options `--build`, `--only`, `--list`.
- `style/main.css`, `public/`: stylesheet and static assets (`public/sw.js`, the service worker for push and the offline page, served at `/sw.js`; `manifest.webmanifest`, `icons/`, `offline.html` and `offline.css` for the installed app, `design/pwa.md`).
- `.env.example`: configuration template (copy to `.env`, git-ignored).
- `Containerfile`, `.containerignore`/`.dockerignore`: the app image (multi-stage, distroless runtime without a shell, non-root UID 10001, no secrets). `compose.yaml`: app + Postgres as one pod-like stack. `deploy/kubernetes/`: `bocka.yaml` (PVC, Deployment, Service), `secret.example.yaml`, `ingress.example.yaml`. See `design/deployment.md` and the README "Self-hosting" section.
- `README.md`: setup, run commands, dependencies, and required configuration.
- `todo.md` (optional, git-ignored): the maintainer's local planning list.
- `docs/`: the user guide, published at bocka.olofhaglund.name (one page per area, `installation/` for setup).
- `user-stories/`: user stories with abuse cases and mitigations.
- `SECURITY.md`: how to report vulnerabilities, scope.
- `.cargo/audit.toml`: `cargo audit` ignores, each with its reason.
- `design/`: UI designs (`Home-Screen.md`, `login-screen.md`, `TK001-create-task.md`, `TK002-task.md`, `Left-Pane.md`) and shared specifications (`task-model.md`, `conventions.md`, `views.md`, `tags.md`, `events.md`, `recurrence.md`, `reminders.md`, `settings.md`, `backup-format.md`, `deleting.md`, `templates.md`, `deployment.md`, `release.md`, `pwa.md`, `actions.md`).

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

## Working Guidelines

- New user stories always have abuse cases, and there are tests for both.
- There is no list of gaps or assumptions. A trade-off is described where it belongs (`design/`, `SECURITY.md` or the user guide), and changed there when it changes.
- Every new state-changing server function calls the Origin check (`auth::request::check_origin`, via `auth::http::guard()`) and requires a session (see `design/conventions.md`).
- User stories state only what the owner asked for. Anything likely to be shared between user stories or areas goes in `design/`, not in a user story.
- **Migrations are append-only.** Never edit or delete a migration that has been released (sqlx stores checksums, and existing databases would refuse to start); add a new one instead.
- **The backup format is stable** (`design/backup-format.md`): only add optional fields within a version; anything else is a new version with a converter.
- Keep changes small and reversible. Match existing coding conventions and file layout.
- Never put secrets, personal data or user-written text in logs, URLs or test fixtures.
- Don't stop or restart a developer's running server; run your own on another port against a throwaway database.
- `README.md`: setup, run commands, dependencies, and required configuration. `AGENTS.md` (this file): layout, workflow and maintenance rules.

## Verification

Run each once and read the summary (save long output to a file):

- `scripts/db.sh test` (the whole suite, about a minute plus compiling; arguments go to `cargo test`)
- `cargo clippy --features ssr --all-targets` and `cargo clippy --lib --features hydrate --target wasm32-unknown-unknown`
- `cargo fmt --check`
- `cargo leptos build` (the real build: debug builds erase component types, so code that passes clippy can still fail here)
- Before a release and after changes to the pages (`src/pages/`, `style/`): `scripts/browser-test.py` after `cargo leptos build` (needs Firefox and the dev Postgres)
- After dependency changes: `cargo audit`
- After packaging or server-start changes: `scripts/smoke-deploy.sh`
- After workflow or tag changes: `scripts/check-workflow.sh`

Intermittent test failures are investigated case by case and reported to the owner (or as a GitHub issue), not hidden by reruns.

## Expected Outputs

- A clear plan before non-trivial changes.
- A summary of changes: files touched and why.
- Tests run (with results) or suggested.
- README, the user guide in `docs/` and the relevant documentation updated, or a note that the change is not visible to the user.
