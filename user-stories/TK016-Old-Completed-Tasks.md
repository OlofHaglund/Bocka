# Old completed tasks

Status: not built yet (planned after the review of the assumptions).

## User Story
As a user I would like to reach the tasks I completed during the last month from the settings, and delete them if I want. Old completed tasks should be removed automatically, so that they don't fill up Bocka without me seeing them.

### Decisions
Owner decision (2026-12-20): both a page for completed tasks and automatic removal; the page is reached from the settings and shows the last month. Completed tasks are removed after one year by default; the time is a choice in the settings, with "Never" as one of the choices.

Proposals, to be confirmed by the owner before building:
- "Last month" is the last 30 days, newest first, grouped by day. The page is `/completed`, linked from the settings.
- From the page a task can be opened, unchecked and deleted (with Undo), as in the other lists.
- The choices are 3 months, 6 months, 1 year, 2 years and Never.
- The first removal after an upgrade would take every older task at once. The release notes and the settings say so, and the owner can download a backup first.
- A completed subtask stays as long as its parent does. A parent is removed with its subtasks only when all of them are completed long enough ago.
- A repeating task is never removed while its rule is active, because it is never completed for good.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK016-A1 Removing tasks that should be kept
- **Actor:** A bug; a wrong server clock; someone with a session who changes the setting.
- **Target asset:** The owner's tasks.
- **Goal:** Lose open tasks, or completed ones before their time, without Undo.
- **Abuse path:** 1) The server clock jumps forward, or the time is set very short. 2) The removal runs and takes far too much.
- **Impact:** H. **Likelihood:** L.

### TK016-A2 Reading completed tasks without a session
- **Actor:** Anonymous client; someone using a shared computer.
- **Target asset:** Task titles.
- **Goal:** Read a month of history.
- **Abuse path:** 1) Open `/completed` without a session, or from the browser's cache after logging out.
- **Impact:** M. **Likelihood:** L.

### TK016-A3 CSRF on the setting or on deleting
- **Actor:** Malicious website.
- **Target asset:** The owner's tasks.
- **Goal:** Shorten the time, or delete tasks, as the owner.
- **Abuse path:** 1) A cross-site POST to the functions behind the page and the setting.
- **Impact:** M. **Likelihood:** L.

### TK016-A4 Slow page or slow removal
- **Actor:** The owner with many tasks; a script with a session.
- **Target asset:** Availability.
- **Goal:** Make the page or the server slow.
- **Abuse path:** 1) Complete up to 2000 tasks and load the page in a loop, or let them all expire at once.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Only rows with a completion time older than the limit, checked in the same statement that deletes; a lowest allowed time, checked on the server and in the database; subtasks and repeating tasks as above. | The number removed is logged, never titles; tests at the limit, one second on each side. |
| A2 | Session required; `Cache-Control: private, no-store`, as on the other pages. | Tests without a session. |
| A3 | Origin guard and session on every function that writes. | Tests with a wrong `Origin`. |
| A4 | At most 500 rows on the page, with a note when there are more; removal in batches. | Slow-query log; tests with more rows than the limit. |

### Validation checks (tests)
- The page shows tasks completed in the last 30 days in the owner's time zone, newest first, and no open tasks; hostile titles are shown as text.
- Open, uncheck, delete and Undo work from the page; unchecking respects the limit of 500 open tasks.
- Removal: a task just inside the limit stays and one just past it goes, with its tags cleaned up; open tasks, active repeating tasks and the subtask cases above stay.
- A removed task frees room under the limit of 2000.
- With "Never", nothing is removed; a new or upgraded instance has one year.
- A restored backup with old completed tasks follows the same rule.
- Without a session, and with a wrong `Origin`, nothing is shown or written.
