# Change Password

## User Story
As the owner I want to change my password from inside the app.

Flow (design in [login-screen.md](../design/login-screen.md)):
1. The owner opens the settings page (`/settings`, the gear icon); the form is there (APP003). `/password` redirects to `/settings`.
2. The page asks for the current password, a new password and the new
   password again.
3. A valid change stores the new hash, ends every other session, keeps the
   owner logged in on this device (with a new session token) and redirects to
   `/` with a confirmation.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### AU007-A1 Takeover with a stolen session
- **Actor:** Attacker holding a stolen session cookie (AU003-A2), or the next person at an unlocked device.
- **Target asset:** The password, so the instance.
- **Goal:** Change the password and lock the owner out.
- **Abuse path:** 1) Use the session. 2) Submit a new password. 3) The owner's other sessions end and the old password no longer works.
- **Impact:** H. **Likelihood:** M.

### AU007-A2 Guessing the current password through the change form
- **Actor:** Attacker with a session (stolen or unattended device).
- **Target asset:** The current password (reused elsewhere).
- **Goal:** Learn the current password by trying many values, bypassing the login throttle.
- **Abuse path:** 1) POST the change function repeatedly with guessed current passwords.
- **Impact:** M. **Likelihood:** L.

### AU007-A3 Attacker keeps access after the change
- **Actor:** Attacker who already has a session.
- **Target asset:** The instance.
- **Goal:** Stay logged in after the owner changes the password because of a suspected compromise.
- **Abuse path:** 1) The attacker holds a session. 2) The owner changes the password. 3) The old session keeps working.
- **Impact:** H. **Likelihood:** M.

### AU007-A4 Cross-site password change (CSRF)
- **Actor:** Malicious website visited by the logged-in owner.
- **Target asset:** The password.
- **Goal:** Submit a change from the owner's browser.
- **Abuse path:** 1) The page posts the change form cross-site. (It still needs the current password.)
- **Impact:** H. **Likelihood:** L.

### AU007-A5 Leakage of old or new password
- **Actor:** Anyone with log access, shared-device user.
- **Target asset:** The passwords.
- **Goal:** Read them from logs, URL, cache or a refilled form.
- **Abuse path:** 1) Cause an error. 2) Look in logs, the URL, the browser history and the re-rendered form.
- **Impact:** H. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | The current password is required. Owner decision: a recovery path exists (CLI reset, AU008). | Log every change with IP and the number of sessions ended. |
| A2 | A wrong current password counts as a login failure (same per-IP and global throttle as AU002); checked before hashing the new one. | Failures are logged like login failures. |
| A3 | A successful change deletes every session and creates one new session for this device, in one transaction with the hash update. | Log the number of sessions ended. |
| A4 | Origin check on the `POST`; `SameSite=Lax`; the current password is required. | Log Origin rejections. |
| A5 | POST only; passwords are never logged, put in a URL or refilled; `/password` is sent with `Cache-Control: no-store`. | Code review; test that the response has no password; the smoke test searches the server log for it. |

### Validation checks (tests)
- Without a session, `/password` redirects to `/login` and the function changes nothing.
- Wrong current password: refused, the hash is unchanged, a failure is recorded for the IP.
- New password shorter than 12, longer than 128, or a repeat that differs: refused, the hash is unchanged.
- A valid change: the old password no longer logs in, the new one does; every session that existed before is invalid; exactly one new session exists and its cookie is set.
- Wrong current passwords count toward the login throttle: after the per-IP limit, even the correct current password is refused.
- A foreign, `null` or missing `Origin` changes nothing.
- The response contains no password.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
