# Local-first

**From December 2026. All steps are built: 1 to 3 in version 0.5.0, sync in 0.6.0, described in [sync.md](sync.md).** It describes what it would take to run Bocka on the device, with the server as an addition. The user story is [APP010](../user-stories/APP010-Local-First.md). What the owner has decided is listed first. Everything else is a suggestion by the team.

## Decided by the owner

- **No SQL anywhere.** The device uses the browser's built-in database, IndexedDB. The server no longer uses Postgres.
- **Both uses count:** using Bocka without hosting it, and going on working while the server is temporarily offline.
- **The administrator chooses in the configuration** whether an instance is local only or has sync.
- **Conflicts:** the latest change wins, field by field.
- **Task text may be stored on the device.** This reverses the decision in [pwa.md](pwa.md), which describes the app until this is built.
- **Timers:** with sync, their actions still run on the server when no device is open.
- **Before 1.0.**

## The idea

From the owner:

- New people can try Bocka on a public website. It runs on their own device, without login and without a server.
- Later they can connect a server of their own, which keeps the devices in sync.
- Everything the app does moves to the device. The server keeps sync, reminders, login and a stored copy.
- Reminders only work with a server. That is fine.

What it gives besides that: Bocka works without a connection, and pages don't wait for the server.

## What changes

| | Today | Local-first |
|---|---|---|
| Where the data is | Postgres on the server | IndexedDB in the browser, on each device; with sync, the server has a copy in a file of its own |
| Who checks the rules | The server | The device, and the server again for what it receives |
| Pages | Rendered on the server, then made interactive | Rendered on the device |
| Without a connection | "You are offline" | Everything except reminders and sync |
| Two devices | Always the same data | The same data after a sync; conflicts are possible |
| Task text on the device | Never stored (owner decision, [pwa.md](pwa.md)) | Always stored (owner decision) |

## What we have

- **The rules can move as they are.** Titles, tags, dates, recurrence, phases, subtasks, templates' rule functions and timers are pure Rust, and most are already compiled for the browser. `recurrence.rs`, the hardest one, is among them.
- **The storage can't.** About 20 files in `src/tasks/` (the `*_store.rs` files, `service.rs`, `list.rs`, `edit.rs`, `delete.rs`) are written around SQL, transactions and Postgres locks. They are written again without SQL. This is the large part of the work.
- **Every record already has a random UUID**, so devices can create records without asking the server.
- **The backup format** describes nearly all data in a stable form, with a checker. It can be the first way to move data between a device and a server.
- **The pages** talk to about 50 server functions. If the same functions can be answered on the device, most of the page code stays.

## The hard parts

### 1. Two devices change the same thing

The phone is offline and renames a task. Meanwhile the computer checks it. Which one counts?

| Way | How it works | For and against |
|---|---|---|
| A. Last change wins, per task | The latest version of the whole task replaces the other | Simple. The rename or the check is lost |
| **B. Last change wins, per field (chosen by the owner)** | Title, date, checked and so on are compared one by one | Both changes survive here. Only two changes of the same field lose one. Needs a time per field |
| C. A CRDT library | Every change is kept and merged by fixed rules | Merges text in descriptions too. Large, hard to look into, and the rules below still have to be added |

No way handles **rules between records** by itself. Examples: two devices each create a tag "home", or each add the 50th subtask; one makes A a subtask of B while the other makes B a subtask of A; both check a repeating task, which then moves on two dates or runs its actions twice. Each needs a decision about what happens after the merge. Suggestion: the server merges in one fixed order, applies the app's own rules, and sends the result to every device.

"Latest" is decided by the time of the change on the device, and clocks can be wrong. Suggestion: a time in the future counts as the time the server received the change. A deleted record is remembered by its id and time, without its text, so that a device that was offline can't bring it back.

### 2. Timers and reminders

- A timer's actions run on the server today, also when no device is open (owner decision, TK013). With sync that stays so, with the same Rust code as on the device. A device must then not run them too: it shows the countdown and waits for the server's result. In a local-only instance they run when the app is opened.
- The hourly removal of old completed tasks (TK016) needs one place that decides. Suggestion: the server when there is one, otherwise the device.
- Notifications without a server can't be sent while the app is closed.

### 3. The browser may delete the data

- Browsers can clear a site's storage when space is short, and Safari does so after a period without use when the site is not installed as an app. The app can ask the browser to keep it, but not force it.
- Without a server there is then no copy. Someone who tries Bocka on the website must be told, and reminded to download a backup.

### 4. The database in the browser

IndexedDB is in every browser, so it adds nothing to the download. It stores records and finds them by key or index, but it has no joins and no query language. What that means:

- **Lists are made in Rust.** The app reads the records and filters, sorts and groups them itself. The test showed that this is fast enough, also with 10,000 tasks (see "What the test showed").
- **The app keeps the rules the database keeps today**, such as unique tag names and which records are deleted together. IndexedDB can only enforce unique values in an index.
- **Changes that belong together** go in one IndexedDB transaction. It ends by itself when the code waits for something else, so everything is read and checked first or inside the same transaction. A transaction that the code leaves without ending it is **saved**, half done or not, so errors must always abort it in one shared place.
- **Several tabs** share the database. A tab must tell the others what it changed, and a new version of the app can't change the database's structure while an old tab keeps it open.

### The server's storage without SQL

With sync the server needs a place for its copy, and for the password hash, sessions, login attempts, notification keys and subscriptions.

| Way | For and against |
|---|---|
| JSON files | Easy to look into. The app must itself make sure that a crash never leaves half a change |
| **An embedded key-value database, `redb` (suggested, tested)** | Written in Rust, one file, with transactions. Finds records by key, like IndexedDB, so the device and the server can share one storage interface and one set of tests |

What follows from removing Postgres:

- **Installation gets simpler:** one container and one volume. `DATABASE_URL` and `POSTGRES_*` go away.
- **`bocka reset-password` can still run next to the server,** if both open the file in `redb`'s `MultiWriter` mode. Saving a change then takes about 8 ms instead of 4. In the normal mode a second process is refused.
- **Time zones** are checked by Postgres today, and some date arithmetic is done there. That moves to Rust with a time zone library, on the device too.
- **`migrations/` is replaced** by a version number in the stored data and Rust code that converts older versions.
- **Copying the file while the server runs is not a safe backup.** Settings → Backup still is.
- **Tests** no longer need a Postgres container.

**Existing installations** move with a backup: download it in the last version with Postgres, upgrade, choose a password, restore. The backup has no password, sessions or notification subscriptions, so each device logs in and turns on notifications again. If the new version finds the old database settings it must stop and explain this, instead of starting empty with `/setup` open.

### Local only or with sync

The two kinds of instance (details chosen by the team):

| | Local only | With sync |
|---|---|---|
| The server | Delivers the app and the guide, stores nothing | Also keeps a copy, syncs the devices, sends reminders |
| Storage on the server | None | One file on a volume |
| Setup and login | None | As today |
| Reminders | Not available | Available |
| If the server is offline | The app works | The app works; changes wait on the device and are sent later |

The app must show which kind it is, and with sync whether changes are still waiting to be sent.

### Local only, as built

Chosen by the team (2026-12-30). How calls and storage work: [storage.md](storage.md), "Calls" and "On a device".

- **The setting** is `LOCAL_ONLY=true`. Another value than `true` or `false` stops the start. So does an existing `DATA_FILE`, or the settings of a version with Postgres without one: the server's tasks would no longer be shown. The log says which kind of instance starts.
- **The server** sends one empty page for every address of the app, the app's files, the guide (without login) and `/healthz`. `/login`, `/setup` and `/password` lead to `/`. There are no server functions and no backup routes.
- **While the app is open** a pass every 5 seconds ends timers, forgets deleted tasks and drops waiting push notifications; once an hour old completed tasks are removed. A timer that ran out while the app was closed ends at the next start.
- **Other tabs** hear through a `BroadcastChannel` that something was saved, without what, and fetch their lists again.
- **Without a connection:** the service worker `sw-local.js` stores the app's files, never tasks. A running page tells it which files it uses, and they are all stored at once or not at all, so they belong to one version. The server is asked first; the stored file is used when it doesn't start to answer within 4 seconds. Then the stored files are used at once for a minute, so a server that hangs delays the start once and not for every file. The guide isn't stored and shows the offline page. A forced reload (Ctrl+Shift+R) skips service workers and therefore fails.
- **Settings:** a section "Where your tasks are" first, and none for the password, notifications and logout. Restore asks for no password.
- **Backup notice** on the home page: the tasks are only in this browser, and how old the last backup is. It is shown from the start until a backup is made or it is closed, and again 30 days later. Both times are in `localStorage`.
- **The browser is asked to keep the data** only with a button in the settings, because Firefox then asks the user.
- **"Notify my devices"** can't be chosen as an action. It stays where a restored task has it, and does nothing.

### 5. Security

- The data lies readable in the browser. Anyone with access to the device's user account can read it, also after the session has ended. Logging out must delete it, after a warning if changes have not been sent. "Log out on all other devices" can only do that the next time a lost device connects. A session that has merely expired keeps the data and asks for the password.
- The server must check everything it receives from a device as strictly as a restore does today.
- On the public website everyone shares one address and the project delivers the code. A mistake there reaches every visitor's data, so the website needs the same care as a release.
- Could the server store only encrypted data? Not together with reminders and timers, which need titles and dates.

## What the test showed

Step 1, December 2026: a throwaway program outside the repository. The logic (save, change, unique tag names) was written once on a small storage interface and passed the same tests on IndexedDB (Firefox 162) and `redb` 5 (on the disk of a fast computer).

| | IndexedDB, 1000 / 10,000 tasks | `redb`, 1000 / 10,000 tasks |
|---|---|---|
| Save all in one transaction | 25 / 300 ms | 25 / 60 ms |
| Read all | 10 / 85 ms | 1–2 / 7–14 ms |
| Make the Today list and tag counts in Rust | under 1 ms | under 1 ms |
| Change one task | 0.2 ms | 4 ms (8 ms in `MultiWriter`) |

- **Two tabs** changing the same task about 8,500 times in 1.5 seconds lost nothing, and a tag created in both existed once. A control that read and saved in separate transactions lost half of the changes: the shared transaction is what makes it work.
- **A change shows in the other tab** after about 65 ms when it reads everything again (1000 tasks).
- **A new version of the app** has to wait while an old tab keeps the database open, unless the old tab closes it when asked. The app must do that from its first version.
- **`redb` killed while writing,** 20 times, never left half a change or lost a saved one. A power failure was not tested.
- **Firefox agreed to keep the storage** when the page asked, on the owner's computer.
- **Timers are slow in a hidden tab,** so nothing about saving or syncing may depend on them being on time.
- **Not tested:** Chrome, Safari and a slow phone. The owner has no Apple device, so Safari must be tried by someone else before the public website (step 3) says that it works there. It is also the browser most likely to delete the data (part 3).

## A possible order

1. **Test (made in Firefox; Chrome and Safari remain):** a small page that uses IndexedDB from Rust, stores 1000 tasks and lists them, in Firefox, Chrome and Safari, with two tabs. The same with `redb` on the server.
2. **The server without Postgres,** on the branch `local-first`:
   - ~~Login and notification subscriptions~~ (done, in use).
   - ~~Tasks, tags, views, events, templates, timers, reminders and backup~~ (done, in use). They change each other's records together, so the new code was written next to the old, compared with it on random data, and switched all at once.
   - ~~The packaging (one container and a volume for `DATA_FILE`) and the move for existing installations~~ (done).
   - ~~Converting the last tests, and removing the SQL modules, `sqlx` and `scripts/db.sh`~~ (done).
3. **Local only** (built; not tried in Chrome, Safari or on a phone): the same interface on IndexedDB, pages rendered on the device, the configuration setting, backup and restore.
4. **Sync** (built, [sync.md](sync.md)): connecting a server, conflicts, more than one device, changes that wait while the server is offline.
5. **One way** (built together with sync): instances with sync use the device's data as well, and pages rendered on the server are removed.

The work can stop after any of these steps with a working app. Step 3 covers using Bocka without hosting it. Working while the server is offline needs steps 4 and 5.

## Decided for sync (owner, 2026-12-30)

- **One way:** with sync the browser always works from its own copy, and syncing runs beside it. Pages rendered on the server are removed. Steps 4 and 5 are therefore built together. The tasks are stored on every device that is logged in; logging out deletes them there.
- Two devices create a tag with the same name: they become one tag, on all the tasks.
- A limit is passed by the merge (such as 50 subtasks): the records are kept, and no more can be added.
- Two devices make A and B subtasks of each other: the later change is undone.
- Two devices check the same repeating task on the same date: it counts once, and its actions run once.
