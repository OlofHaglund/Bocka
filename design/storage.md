# Storage without SQL

The storage that replaces Postgres (APP010, [local-first.md](local-first.md)). The
foundation is built in `src/storage/`; **no part of the app uses it yet**.
All decisions here are chosen by the team unless marked otherwise.

- **No SQL** (owner decision). A record is JSON text under a text key in a named table.
  Table names and field names are part of the stored data and are never changed.
- **The logic is written once** for the server and the devices, on the traits `Read` and
  `Write`. It is plain code that never waits (no `async`) and gets the open transaction as
  an argument.
- **Server:** one `redb` file. `Storage::read` sees one unchanging state;
  `Storage::write` saves everything or nothing, also after an error or a panic, and runs
  one at a time. That replaces the Postgres locks.
- **Device (not built):** in one IndexedDB transaction, read the tables into a `Memory`,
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
- **An empty file** counts as a new storage. Before the app uses this, the start must tell a
  new instance from lost data (APP010-A5).
- **An existing file keeps its permissions;** only a new one gets 0600.
