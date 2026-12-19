# Recovery

## User story

As the owner I would like in settings to be able to import a json file that was earlier created in a backup.

### Decisions
Design in [settings.md](../design/settings.md) and [backup-format.md](../design/backup-format.md). Owner decision: restoring **replaces** all tasks, tags, views and events with the file's content.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### APP002-A1 Wiping or replacing the owner's data cross-site
- **Actor:** Malicious website visited by the logged-in owner.
- **Target asset:** All data.
- **Goal:** Replace the owner's data with an attacker's file.
- **Abuse path:** 1) An attacker page posts a multipart form with a crafted file to `/settings/restore`. 2) The browser sends the cookie.
- **Impact:** H. **Likelihood:** L.

### APP002-A2 Data loss with a stolen session or by mistake
- **Actor:** Someone with a stolen session or at an unlocked device; the owner choosing the wrong file.
- **Target asset:** All data.
- **Goal:** Destroy the data by restoring an empty or old file.
- **Abuse path:** 1) Upload `{"format":"bocka-backup","version":1,"tasks":[]…}`. 2) Everything is gone.
- **Impact:** H. **Likelihood:** M.

### APP002-A3 Hostile file content
- **Actor:** Whoever made or changed the file.
- **Target asset:** Server stability, page integrity, data consistency.
- **Goal:** Crash the server, store script, or store data the app cannot handle.
- **Abuse path:** 1) Upload a 1 GB file, deeply nested arrays, numbers where strings belong, titles with `<script>` or control characters, dates in year 99999, unknown recurrence kinds, 100 000 tasks, duplicate ids, references to missing tags, a pause on a task without a rule, a future `version`, invalid UTF-8, a zip bomb named `.json`.
- **Impact:** H. **Likelihood:** M.

### APP002-A4 Partial restore
- **Actor:** A crash, a database error, a constraint violation half-way.
- **Target asset:** Data consistency.
- **Goal:** (Accidental) leave the instance half-deleted.
- **Abuse path:** 1) The delete succeeds, then an insert fails. 2) The data is gone and the restore incomplete.
- **Impact:** H. **Likelihood:** L.

### APP002-A5 Password guessing through the restore form
- **Actor:** Someone with a session.
- **Target asset:** The password.
- **Goal:** Guess the current password via restore attempts, around the login throttle.
- **Abuse path:** 1) Post restores with guessed passwords in a loop.
- **Impact:** M. **Likelihood:** L.

### APP002-A6 Notification burst after a restore
- **Actor:** The owner restoring an old backup.
- **Target asset:** The owner's devices.
- **Goal:** (Accidental) many old reminders fire at once.
- **Abuse path:** 1) Restore a backup with many reminders in the past. 2) The scheduler sends them all.
- **Impact:** L. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Origin check, session and the current password are all required before the file is read. | Origin rejections logged. |
| A2 | The current password is required and the form warns that everything is replaced; the owner can download a backup first on the same page. | Every restore is logged with counts before and after. |
| A3 | 8 MiB body limit on this route only; JSON parsed with serde's recursion limit into typed structs (wrong types fail); every record checked by the app's own rules and limits; ids and references checked; `version` above 1 refused; text only rendered as text nodes later. | Log the error code and position, never field content. |
| A4 | Delete and insert in one transaction under the instance lock; any error rolls back everything. | Test that a failing record leaves the old data intact. |
| A5 | A wrong password counts as a login failure (shared per-IP and global throttle, AU002). | Failures logged like login failures. |
| A6 | Reminders whose time has passed are marked as sent on restore. | Scheduler send counts logged. |

### Validation checks (tests)
- A valid file replaces all tasks, tags, views and events; ids, links, recurrence, pauses, reminders and completion times match the file; sessions, password, subscriptions and keys are unchanged.
- Without Origin/with a foreign Origin, without a session, or with a wrong password: nothing changes (a wrong password is a recorded login failure).
- Each hostile file in A3 gives its error code and changes nothing; a file over 8 MiB is refused without being stored; other routes still refuse bodies over 128 KB.
- A file that fails on its last record leaves the previous data exactly as it was.
- After restoring a file with reminders in the past, a scheduler run sends nothing.
- A file of version 1 with an extra unknown field restores; version 2 is `backup_version`.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
