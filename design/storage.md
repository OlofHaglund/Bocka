# Storage

Where the server keeps its data since Postgres was removed (APP010,
[local-first.md](local-first.md)), built in `src/storage/`. All decisions here are chosen by
the team unless marked otherwise.

- **No SQL** (owner decision). A record is JSON text under a text key in a named table.
  Table names and field names are part of the stored data and are never changed.
- **The logic is written once** for the server and the devices, on the traits `Read` and
  `Write`. It is plain code that never waits (no `async`) and gets the open transaction as
  an argument.
- **Server:** one `redb` file. `Storage::read` sees one unchanging state;
  `Storage::write` saves everything or nothing, also after an error or a panic, and runs
  one at a time. That replaces the Postgres locks.
- **Device:** in one IndexedDB transaction, read the tables into a `Memory`,
  run the logic, and write its changes only if it succeeded. This avoids two traps the test
  found: IndexedDB saves a transaction the code left halfway, and refuses to go on after
  waiting for something else.
- **Two processes** can have the file open (`MultiWriter`), so that
  `bocka reset-password` works next to the server.
- **The file is private:** created with mode 0600. It holds the tasks and the password hash.
- **Format version:** stored in the file. Newer data is refused; older data will be
  converted by code when there is a version 2.
- **Errors** name the table, never a key or a value.
- **A damaged file** is refused with an error at the start: the whole file is checked when
  it is opened.
- **A call that is given up** (the browser disconnects) still finishes and saves its
  change, once it has started.
- **Order:** records come sorted by the UTF-8 bytes of their keys. IndexedDB sorts
  differently, so a device sorts them again (`Memory` does).
- **The place of the file** is the setting `DATA_FILE`. It is required: a default could be a
  place that disappears with the container.
- **Lost data (APP010-A5):** the server creates a file only when there is none, and says so
  in the log. An existing empty file is refused, because a new instance has no file yet.
  `bocka reset-password` never creates one. Without `DATA_FILE`
  but with the settings of a version with Postgres, the server stops and says how to move.
- **Accepted:** if the whole volume is lost, the server can't tell that from a new instance,
  as with Postgres. `/setup` is then open, but no data is behind it.
- **An existing file keeps its permissions;** only a new one gets 0600.

## The login

- **Moved together:** the password, sessions, failed logins and notification subscriptions.
  Changing the password, logging out and the reset change several of them in one
  transaction, so a logged-out device never keeps getting task titles.
- **Times** are microseconds since 1970 (`src/clock.rs`). Logic gets the time as an argument.
- **Keys:** a session under the SHA-256 of its token (base64url), failed logins as a list of
  times under the IP address, a subscription under its push address.
- **A session is only written** when it is made, ends, or is extended (at most once a day),
  so opening a page only reads.
- **Checked again after hashing:** a login fails if the password was changed or reset while
  it was being checked, and a password change fails if its session was ended meanwhile.
  Otherwise the new session would survive "all sessions end". New: with Postgres this was not
  checked.
- **An unreadable record** makes the login fail, and nothing is changed. `bocka
  reset-password` still works: it deletes sessions and subscriptions without reading them.
- **A year** is 365 days for the longest life of a session.

## The book

Tasks, tags, views, events and templates, in `src/tasks/book/`. The server functions use it
through `Caller::read` and `Caller::change` (`src/tasks/http.rs`), the work in the background
through `src/background.rs`.

- **All records are loaded into memory** (a `Book`) for each operation, and the changed ones
  are saved. There are at most 2,000 tasks, so this is simple and still fast, and the same
  code works on a device. An unreadable record is an error, never left out quietly.
- **What belongs to one record is a field of it:** a task has its tags, repeat rule and its
  phase per event; an event has its tags and paused tasks. Whoever deletes a task, tag or
  event must therefore also remove it from the records that name it.
- **Not stored, because it follows from the rest:** the parent of a tag (from its name), the
  lowercase name of a tag, and the time of the last change of a task, which nothing used.
- **Handles** (random UUIDs) are the only ids; the internal numbers are gone.
- **Order:** lists sort by the time of creation, or a task's `position` ([task-model.md](task-model.md) "Order"). Records created at the same moment get times
  one microsecond apart, because there is no internal number to decide.
- **Time zones** come from a copy of the time zone data in the program (`jiff`), so they no
  longer depend on Postgres or the container. A name must match exactly. A device asks
  the browser instead, which keeps the data out of the download.
- **Checked against the SQL version** with random data before the switch: same lists, answers
  and errors. Known differences, all accepted: the zones `CET`, `EET`, `MET` and `WET` now have summer
  time, which Postgres left out; the time zone data can be of another release than that of
  Postgres; records made at the same moment leave the limits per minute some microseconds
  later.
- **Speed:** loading everything and making a list takes about 4 ms with 2,000 tasks (release
  build).
- **Actions, timers and changed titles are fields of the task** too. A task made by an
  action remembers which uncheck removes it and how it looked, so it is only removed while
  nobody has changed it.
- **A deleted task** is kept as it was, with its tags, for the 60 seconds of the undo. What
  only matters while a task is in use is left out: a running timer and what the latest check
  did.
- **Timers that end together** are handled in one go. When a limit refuses the actions of
  one, only that one is taken back.
- **Old completed tasks** are removed in one go instead of in batches of 200.
- **A value that couldn't be read again is refused when saving,** because one unreadable record
  makes everything unreadable. The change then fails and nothing is saved.
- **Reminders** are marked as handled before they are sent, as before, so each is sent at most
  once. The owner's time zone is one of the settings.
- **The key pair for push** has a table of its own. One that can't be read is an error and is
  never replaced, because every device would silently stop getting reminders. It is not in the
  backup.
- **Backup** (`src/backup/book.rs`): the file and its checks are unchanged, so files of the
  released versions can be restored. The restore deletes the old records without reading them,
  so it also helps when one of them is damaged.
- **Records without a time, or with the same time, in a backup file** get times one microsecond
  apart, so they keep the order they have in the file. The file may then differ by some
  microseconds from the one restored.
- **Instants finer than a microsecond** in a file are rounded to microseconds, an exact half
  up (Postgres: to the even one). Offsets from UTC of 16 hours or more, which Postgres
  refuses, are read.
- **Work that changes nothing isn't saved,** so the loops that run every few seconds cost no
  writes to the disk.
- **Time zone:** that of the request, else the one the owner was in last, else UTC. Before, a
  request without a zone was in UTC, so the first page on a new device could show the wrong
  day.

## Calls

Chosen by the team (2026-12-30), so that the pages work the same with and without a server.

- **What a call does is written once,** next to its server function, as an `Ask` (only reads),
  a `Change` or a `Submit` (a form of the home page) from `src/tasks/calls.rs`. The server
  runs it after the checks of the `Origin` and the session (`src/tasks/http.rs`).
- **The protocol of the server function decides where it is answered:** in the browser,
  `Asks`, `Changes` and `Submits` run the call on the device when the page was made for that,
  and send it to the server otherwise. A call without a version for the device doesn't
  compile, nor does a changing one that is missing in `Op`, which the queue needs
  ([sync.md](sync.md) "The queue").
- An error is only its code in both cases, so the pages show the same texts.
- The functions for push notifications have no version for the device: they need a server.

## On a device

`src/device/`: all data with `LOCAL_ONLY=true` ([local-first.md](local-first.md), "Local only,
as built"), otherwise a copy of the server's ([sync.md](sync.md)).

- **One IndexedDB store** (`records` in the database `bocka`) has the text of every record
  under `[table, key]`, the same text as on the server. A new table needs no new version of
  the database, which old tabs could hold up.
- **One transaction per call:** read everything, run the rules, save what changed, without
  waiting in between. Two tabs therefore never work on the same data at once. An error or a
  crash of the code ends the transaction without saving.
- **The version of the records** is stored with the first change. Data of a newer version is
  refused, not changed.
- **Days and time zones** come from the browser, so the time zone data isn't in the download.
- **The page is made in the browser.** The server sends the same empty document for every page,
  marked with `data-local` without a server's data (then there is no login and there are no
  server functions) or `data-sync` with it.
- **Download:** the rules and backup make the WebAssembly file 4.1 MB instead of 3.2 MB
  (compressed: 1.55 instead of 1.21 MB), measured with the release build on 2026-12-30.
- **Speed** with 2,000 tasks (the limit), 450 of them open, in Firefox on a fast computer: the
  app opens in 0.3 s, a checked task shows in the list after 0.2 s, and the background work is
  not noticeable. Not measured on a phone.
