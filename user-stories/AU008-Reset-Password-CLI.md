# Reset Password From the Command Line

## User Story
As the operator I want to reset a forgotten password from the server's
command line, so I can get back into my instance without email.

Flow:
1. The operator runs the server binary with the subcommand `reset-password`
   (same `DATABASE_URL` configuration as the server; in Kubernetes with
   `kubectl exec`).
2. The command clears the stored password, deletes every session, prints what
   it did and exits. It starts no web server.
3. The next visit to the instance shows `/setup` again (AU006).

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### AU008-A1 Instance left open after a reset
- **Actor:** Anyone reaching the instance between the reset and the owner's new setup.
- **Target asset:** The instance and all its data (the data stays during a reset).
- **Goal:** Complete setup first and own the existing data.
- **Abuse path:** 1) The operator resets the password. 2) Before the operator opens `/setup`, an attacker (or scanner) opens it and chooses a password. 3) The attacker reads all tasks.
- **Impact:** H. **Likelihood:** L.

### AU008-A2 Reset reachable from the web
- **Actor:** Remote attacker.
- **Target asset:** The password.
- **Goal:** Trigger a reset over HTTP.
- **Abuse path:** 1) Look for a route or server function that clears the password.
- **Impact:** H. **Likelihood:** L.

### AU008-A3 Old sessions survive the reset
- **Actor:** Attacker holding a stolen session (the reason for the reset).
- **Target asset:** The instance.
- **Goal:** Keep access after the reset.
- **Abuse path:** 1) Keep using the old cookie after the reset.
- **Impact:** H. **Likelihood:** M.

### AU008-A4 Secrets in the command's output
- **Actor:** Anyone reading the terminal or shell history.
- **Target asset:** `DATABASE_URL` credentials.
- **Goal:** Read them from the output.
- **Abuse path:** 1) The command prints its configuration or an error with the connection string.
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | The command prints a warning that setup is open until the owner completes it, and tells the operator to open `/setup` now (or remove the public route first). Accepted (SECURITY.md). | The reset and the next setup are logged with time (and IP for setup). |
| A2 | The reset exists only as a CLI subcommand; no route or server function clears the password. | Code review. |
| A3 | Clearing the hash and deleting all sessions run in one transaction. | The command prints the number of sessions ended. |
| A4 | The command prints only counts and fixed texts; `Config` `Debug` redacts secrets; database errors are printed without the URL. | Code review. |

### Validation checks (tests)
- After a reset: the hash is NULL, the sessions table is empty, `/` redirects to `/setup`, and the tasks, tags and views are unchanged.
- An old session cookie is unauthenticated after the reset.
- Running the reset on an instance that is not set up is harmless (no error, nothing to clear).
- There is no HTTP route or server function that clears the password (code review; route list test).

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
