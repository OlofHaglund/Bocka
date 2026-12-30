# Local-first

## User Stories

### User Story - User

As a user I would like to be able to use the app without hosting my own instance.

### Use Story - User temporary offline

If the backend is temporary offline I want to still be able to use the application.

### User Story - System Admin

As a system admin I would like to be able to specify in the configuration if instance is a local only or with sync.

### Decisions
Design in [local-first.md](../design/local-first.md). Owner decisions: no SQL, neither on the device (IndexedDB) nor on the server; the latest change wins, field by field; task text may be stored on the device (reverses APP008); with sync, timer actions still run on the server when no device is open; built before 1.0.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### APP010-A1 Tasks read on a shared or lost device
- **Actor:** The next person on the device.
- **Target asset:** All tasks, now stored on the device.
- **Goal:** Read them after logout, or on a device logged out from elsewhere.
- **Abuse path:** 1) The owner logs out, or loses the device and uses "Log out on all other devices". 2) The person opens the app or the browser's storage, possibly offline.
- **Impact:** H. **Likelihood:** M.

### APP010-A2 Data lost on the device
- **Actor:** The browser, or the app (design bug).
- **Target asset:** Tasks with no other copy: a local-only instance, or changes not yet sent.
- **Goal:** (Accidental) the user loses tasks they believed were saved.
- **Abuse path:** 1) The browser clears the storage, or the user logs out with changes waiting. 2) No copy exists.
- **Impact:** H. **Likelihood:** M.

### APP010-A3 Script reads the stored data
- **Actor:** An attacker who gets a script to run in the app's address, for example through task text in a shared backup, or a changed release on the public website.
- **Target asset:** All tasks on the device, for every visitor of a public instance.
- **Goal:** Copy the tasks to another server.
- **Abuse path:** 1) The script runs in the page. 2) It reads IndexedDB and sends it away.
- **Impact:** H. **Likelihood:** L.

### APP010-A4 Harmful changes through sync
- **Actor:** Anonymous client, another website, or a device with a session and changed code.
- **Target asset:** The server's copy and every connected device.
- **Goal:** Read or change tasks without a session, or store records that break the rules or fill the storage.
- **Abuse path:** 1) Send hand-made changes to the sync address: no session, foreign origin, invalid records, very large or very many. 2) The server passes them on.
- **Impact:** H. **Likelihood:** L.

### APP010-A5 Upgrade opens an empty instance
- **Actor:** Anonymous client.
- **Target asset:** Control of the instance.
- **Goal:** Choose the password before the owner does.
- **Abuse path:** 1) The owner upgrades from a version with Postgres, or starts without the volume. 2) The app starts empty with `/setup` open. 3) The attacker completes it.
- **Impact:** H. **Likelihood:** L.

### APP010-A6 Wrong clock or old device overwrites newer changes
- **Actor:** A device with a wrong clock, or one that was offline for long.
- **Target asset:** Newer changes and deleted tasks.
- **Goal:** (Accidental) old values win, or deleted tasks come back.
- **Abuse path:** 1) The device changes tasks with a time in the future, or holds deleted tasks. 2) It syncs.
- **Impact:** M. **Likelihood:** M.

### APP010-A7 Wrong kind of instance
- **Actor:** The administrator (mistake).
- **Target asset:** The users' data; the server's copy.
- **Goal:** (Accidental) users believe tasks are synced when they are not, or the server's copy is no longer reachable.
- **Abuse path:** 1) The setting is misspelled, or an instance with data is changed to local only. 2) The app starts anyway.
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Logout deletes the device's data; a device whose session was ended elsewhere deletes it at its next contact with the server. Accepted: until then it can be read (`SECURITY.md`). | Test of the storage after both; the server logs when a device with an ended session makes contact. |
| A2 | The app asks the browser to keep the storage; local only tells the user that there is no other copy and reminds about backup; logout warns when changes are waiting. | The app shows the number of changes waiting and the last backup; tests of both. |
| A3 | The Content-Security-Policy allows scripts and connections only from the app itself; task text is never inserted as HTML. | Header tests in both kinds of instance; hostile text from restore and sync is shown as text. |
| A4 | Session and Origin check; every record passes the same checks as a restore; limits on size and number. | Refused changes are logged with a code and never with their text; tests per case. |
| A5 | The app refuses to start when it finds the old database settings, and explains the move (until Postgres is gone: when the database has a password in it); an existing empty data file is refused, and `reset-password` never creates one; the guide says to finish setup before the instance is public. | A log line at start when a new, empty storage file is created; start test. |
| A6 | A time in the future counts as the time received; deletions are remembered by id and time. | Corrected times are logged without text; merge tests with wrong clocks and old devices. |
| A7 | An unknown value stops the start; local only refuses to start when the server holds data; local only has no sync, login or setup routes. | The kind of instance is shown in the settings and logged at start; configuration and route tests. |

### Validation checks (tests)
- Local only: the app opens without login, tasks survive a reload, and everything except reminders and sync works with the server stopped.
- With sync: a change made while the server is stopped is kept over a reload, shown as waiting, and reaches the server and a second device afterwards.
- Two devices change different fields of a task: both changes remain. The same field: the later one remains on both.
- A change sent twice (lost answer) is applied once.
- A timer that ends with no device open runs its actions on the server, once.
- A backup from a version with Postgres is restored completely.
- Every abuse case has a test for its preventive control, as listed above.
