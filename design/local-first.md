# Local-first (draft)

**A draft from December 2026. Nothing here is decided or built.** It describes what it would take to run Bocka on the device, with the server as an addition, so that the owner can decide whether and how to do it. The questions at the end come first.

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
| Where the data is | Postgres on the server | A database in the browser, on each device; the server has a copy |
| Who checks the rules | The server | The device, and the server again for what it receives |
| Pages | Rendered on the server, then made interactive | Rendered on the device |
| Without a connection | "You are offline" | Everything except reminders and sync |
| Two devices | Always the same data | The same data after a sync; conflicts are possible |
| Task text on the device | Never stored (owner decision, [pwa.md](pwa.md)) | Always stored. **This reverses that decision** |

## What we have

- **The rules can move as they are.** Titles, tags, dates, recurrence, phases, subtasks, templates' rule functions and timers are pure Rust, and most are already compiled for the browser. `recurrence.rs`, the hardest one, is among them.
- **The storage can't.** About 20 files in `src/tasks/` (the `*_store.rs` files, `service.rs`, `list.rs`, `edit.rs`, `delete.rs`) are written around SQL, transactions and Postgres locks. This is the large part of the work.
- **Every record already has a random UUID**, so devices can create records without asking the server.
- **The backup format** describes nearly all data in a stable form, with a checker. It can be the first way to move data between a device and a server.
- **The pages** talk to about 50 server functions. If the same functions can be answered on the device, most of the page code stays.

## The hard parts

### 1. Two devices change the same thing

The phone is offline and renames a task. Meanwhile the computer checks it. Which one counts?

| Way | How it works | For and against |
|---|---|---|
| A. Last change wins, per task | The latest version of the whole task replaces the other | Simple. The rename or the check is lost |
| **B. Last change wins, per field (suggested)** | Title, date, checked and so on are compared one by one | Both changes survive here. Only two changes of the same field lose one. Needs a time per field |
| C. A CRDT library | Every change is kept and merged by fixed rules | Merges text in descriptions too. Large, hard to look into, and the rules below still have to be added |

No way handles **rules between records** by itself. Examples: two devices each create a tag "home", or each add the 50th subtask; one makes A a subtask of B while the other makes B a subtask of A; both check a repeating task, which then moves on two dates or runs its actions twice. Each needs a decision about what happens after the merge. Suggestion: the server merges in one fixed order, applies the app's own rules, and sends the result to every device.

### 2. Timers and reminders

- A timer's actions run on the server today, also when no device is open (owner decision, TK013). With a thin server either the server keeps this logic, or the actions run when a device is opened. Suggestion: the server uses the same Rust code as the device, so it can keep doing it. Without a server they run when the app is opened.
- The hourly removal of old completed tasks (TK016) needs one place that decides. Suggestion: the server when there is one, otherwise the device.
- Notifications without a server can't be sent while the app is closed.

### 3. The browser may delete the data

- Browsers can clear a site's storage when space is short, and Safari does so after a period without use when the site is not installed as an app. The app can ask the browser to keep it, but not force it.
- Without a server there is then no copy. Someone who tries Bocka on the website must be told, and reminded to download a backup.

### 4. The database in the browser

| Way | For and against |
|---|---|
| IndexedDB | In every browser. No SQL, so all queries are written again |
| **SQLite as WebAssembly (try first)** | SQL, so much of today's logic can be translated. A larger download. How well it works with several tabs open must be tested |

Two different kinds of SQL (SQLite on the device, Postgres on the server) mean writing the storage twice. If the server also used SQLite, one storage layer would do, and the installation would be one container instead of two. That is worth deciding at the same time.

### 5. Security

- The data lies readable in the browser. Anyone with access to the device's user account can read it, also after the session has ended. Logging out must delete it, and "Log out on all other devices" can only do that the next time a lost device connects.
- The server must check everything it receives from a device as strictly as a restore does today.
- On the public website everyone shares one address and the project delivers the code. A mistake there reaches every visitor's data, so the website needs the same care as a release.
- Could the server store only encrypted data? Not together with reminders and timers, which need titles and dates.

## A possible order

Each step is useful by itself, and the work can stop after any of them.

1. **Test:** a small page with SQLite in the browser that stores 1000 tasks and lists them, in Firefox, Chrome and Safari, with two tabs. It answers part 4.
2. **Storage behind one interface:** the pages and rules no longer know where the data is. No visible change.
3. **On the device only:** the public website, with backup and restore.
4. **Move in:** a backup from the website can be restored on a server. This already works if the format is the same.
5. **Sync:** connecting a server, conflicts, more than one device.
6. **The self-hosted app** uses the device's data as well, and today's way is removed.

Steps 3 and 4 give new people a way to try Bocka without the hardest part, sync.

## Alternatives

- **A demo instead:** the public website runs today's app with example data that is thrown away. Little work, but nothing can be kept and it needs a server for the visitors.
- **Reading offline:** today's app also keeps the last lists on the device, for reading only. No conflicts, and it helps on a phone without coverage. It doesn't let people try Bocka without a server.

## Questions for the owner

1. **What matters most:** trying Bocka without a server, or using it offline? The first needs steps 1–4, the second also 5 and 6.
2. **Conflicts:** is it fine that the latest change wins per field (B)?
3. **Task text on the device:** may the decision for the installed app (none is stored) be reversed?
4. **Timers:** should their actions still run on the server when no device is open?
5. **One database:** may the server change from Postgres to SQLite, with a move for existing installations?
6. **Before or after 1.0?** It replaces most of the storage code. After 1.0, existing installations need a move that never loses data; before 1.0, 1.0 comes much later.

User stories with abuse cases are written when these are answered.
