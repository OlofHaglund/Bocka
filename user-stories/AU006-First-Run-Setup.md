# First-Run Setup

## User Story
As the owner of a self-hosted instance I want to choose the password the first
time I open the app, so the instance is protected before I store anything in it.

Flow (design in [login-screen.md](../design/login-screen.md)):
1. While no password is set, every page redirects to `/setup` (and `/setup` is
   the only page that works).
2. `/setup` asks for a password and the same password again. Submitting a valid
   pair stores the argon2id hash, logs the owner in on this device and
   redirects to `/`.
3. Once a password is set, `/setup` redirects to `/login` (or `/` with a
   session), and the setup server function refuses.

The owner decided that setup has **no guard**: the first visitor of a fresh
instance sets the password (accepted gap, see known-gaps.md). There is one
owner and no user accounts.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### AU006-A1 Claiming a fresh instance first
- **Actor:** Anyone who reaches a public instance before the owner (scanners look for new hosts within minutes of a certificate being issued).
- **Target asset:** The whole instance and all data later stored in it.
- **Goal:** Set the password, so the attacker owns the instance and the owner is locked out (or stores data in an instance the attacker can read).
- **Abuse path:** 1) Find a freshly deployed instance (certificate transparency log, DNS). 2) Open `/setup` and choose a password. 3) The owner later finds `/login` instead of `/setup`.
- **Impact:** H. **Likelihood:** M.

### AU006-A2 Overwriting an existing password through setup
- **Actor:** Remote attacker.
- **Target asset:** The owner's password and data.
- **Goal:** Replace the password of an instance that is already set up.
- **Abuse path:** 1) POST the setup server function directly, after setup, or race two setup requests. 2) If the function does not check that no password exists, in the same statement that stores it, the attacker's hash replaces the owner's.
- **Impact:** H. **Likelihood:** M.

### AU006-A3 Weak password chosen at setup
- **Actor:** The owner (by mistake), then a password-guessing attacker.
- **Target asset:** The instance.
- **Goal:** Guess the password through login (AU002).
- **Abuse path:** 1) Owner chooses `password1234`. 2) Attacker guesses common passwords against `/login`.
- **Impact:** H. **Likelihood:** L.

### AU006-A4 Resource exhaustion through setup input
- **Actor:** Anonymous attacker.
- **Target asset:** CPU (argon2), memory.
- **Goal:** Deny service.
- **Abuse path:** 1) Send multi-MB passwords, or many setup requests in parallel, to a fresh or set-up instance. 2) Each one costs an argon2 hash.
- **Impact:** M. **Likelihood:** L.

### AU006-A5 Cross-site setup (CSRF)
- **Actor:** Malicious website visited by the owner before setup.
- **Target asset:** The fresh instance.
- **Goal:** Set an attacker-chosen password through the owner's browser.
- **Abuse path:** 1) Owner visits an attacker page. 2) The page posts the setup form to the owner's instance.
- **Impact:** H. **Likelihood:** L.

### AU006-A6 Password leakage in logs or errors
- **Actor:** Anyone with log access.
- **Target asset:** The chosen password.
- **Goal:** Read the password.
- **Abuse path:** 1) Cause a setup error (mismatching repeat, too short). 2) Look for the password in logs, URLs or the response.
- **Impact:** H. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | None in the app (owner decision: no guard, SECURITY.md). Operational: open the instance right after deploy, or deploy without a public route until setup is done (README). | Setup is logged with time and client IP; the owner sees `/login` instead of `/setup` if someone else was first. |
| A2 | One statement stores the hash only when none exists (`UPDATE instance SET password_hash = $1 WHERE id = 1 AND password_hash IS NULL`); zero rows updated means "already set up": nothing is written and the request redirects to `/login`. The check runs again after hashing, so a race has exactly one winner. | Log refused setup attempts with IP. |
| A3 | Password 12–128 characters (same rules as change password, AU007); argon2id. | Throttled login failures are logged (AU002). |
| A4 | Body size limit; length check before hashing; the argon2 semaphore (`password.rs`); setup after setup is refused before hashing; per-IP throttle on setup attempts (shared with login failures). | Log rejected validation counts. |
| A5 | Origin check on the setup `POST`; `SameSite=Lax` cookie. | Log Origin rejections. |
| A6 | Passwords are never logged, never placed in a URL and never echoed; the form clears both fields after an error. | Code review; test that the response does not contain the password; the smoke test searches the server log for it. |

### Validation checks (tests)
- Fresh database: `/` and `/login` redirect to `/setup`; `/setup` shows the form.
- Password of 11 characters is rejected, 12 and 128 are accepted, 129 is rejected; a repeat that differs is rejected; nothing is stored on rejection.
- A valid setup stores a hash starting with `$argon2id$`, creates one session (cookie with HttpOnly, Secure, SameSite=Lax) and redirects to `/`.
- After setup: `/setup` redirects to `/login` (to `/` with a session); a setup `POST` changes nothing and the old password still logs in.
- Two concurrent setup requests with different passwords: exactly one is stored, the other request is refused, no 500.
- Setup `POST` with a foreign, `null` or missing `Origin` stores nothing.
- The setup response and log contain no password.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
