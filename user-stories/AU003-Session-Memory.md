# Longlived Sessions

## User Story
As the owner I rarely want to need to log in again from the same device. I
want the session to survive device restarts.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### AU003-A1 Session token theft from the database
- **Actor:** Attacker with read access to the DB (SQL injection, leaked backup, compromised DB host).
- **Target asset:** Active sessions.
- **Goal:** Hijack a session.
- **Abuse path:** 1) Obtain a dump of the sessions table. 2) Use the stored values as cookies. 3) If raw tokens are stored, every session is hijacked.
- **Impact:** H. **Likelihood:** M.

### AU003-A2 Session token theft in the browser or in transit (XSS, sniffing, shared device)
- **Actor:** XSS attacker, network attacker, or the next person on a shared or lost device.
- **Target asset:** A long-lived (90 day) session cookie.
- **Goal:** Reuse the cookie to act as the owner.
- **Abuse path:** 1) Inject script reading `document.cookie` or sniff HTTP traffic. 2) Replay the cookie from another machine. 3) Because the session is long-lived and sliding, access persists for months.
- **Impact:** H. **Likelihood:** M.

### AU003-A3 Token guessing / brute force
- **Actor:** Remote attacker.
- **Target asset:** Any session.
- **Goal:** Guess a valid token.
- **Abuse path:** 1) Send requests with random or sequential `session` values. 2) Observe which are accepted.
- **Impact:** H. **Likelihood:** L.

### AU003-A4 CSRF on state-changing requests using the ambient cookie
- **Actor:** Malicious website.
- **Target asset:** State-changing actions (logout, task changes, password change).
- **Goal:** Perform actions as the owner.
- **Abuse path:** 1) Owner with a valid session visits an attacker page. 2) The page submits a cross-site POST to a server function. 3) The browser attaches the cookie.
- **Impact:** M. **Likelihood:** M.

### AU003-A5 Sessions that never die
- **Actor:** Attacker holding a stolen token; owner who lost a device.
- **Target asset:** The instance.
- **Goal:** Keep access after logout, a password change or a password reset, or past the expiry.
- **Abuse path:** 1) Use a stolen token. 2) The owner logs out, changes or resets the password, or the limit passes. 3) Check whether the token still works.
- **Impact:** H. **Likelihood:** M.

### AU003-A6 Session table growth
- **Actor:** The owner's own scripts or many devices.
- **Target asset:** DB storage.
- **Goal:** Bloat the sessions table.
- **Abuse path:** 1) Log in repeatedly in a loop (each creates a row with a 90-day life).
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Store only SHA-256 of the 32-byte token; the raw token exists only in the cookie; DB credentials least-privilege, encrypted backups. | Log session creation with a hashed id prefix only. |
| A2 | Cookie HttpOnly, Secure, SameSite=Lax, Path=/; Leptos output escaping and a restrictive Content-Security-Policy (`design/conventions.md`, "Security headers"); 1-year absolute maximum. | Record IP and User-Agent at creation and last use. |
| A3 | 32 bytes from the OS CSPRNG; lookup by SHA-256 hash via indexed equality. | Log unknown-token requests at a low level. |
| A4 | SameSite=Lax; Origin check on all state-changing server functions (GAP-17); POST only for state changes. | Log Origin rejections. |
| A5 | Server-side validation on every request: row exists, `last_seen + 90d > now`, `created_at + 1y > now`; logout deletes the row and clears the cookie; a password change deletes all other sessions (AU007), and so does "Log out on all other devices" (APP004); a CLI reset deletes all sessions (AU008). | Log logout, expiry rejections, and the number of sessions ended. |
| A6 | At most 20 sessions in total; the oldest is deleted on overflow; login throttle (AU002); expired sessions and login attempts older than a day are deleted at login, at server start and every hour. | Log evictions. |

Sliding update: refresh `last_seen` and the cookie Max-Age at most once per
day; Max-Age never exceeds the absolute limit.

### Validation checks (tests)
- `sessions` stores a 32-byte SHA-256 digest; the raw cookie value is in no column.
- Two logins produce two different 32-byte tokens.
- The background loop deletes expired sessions and login attempts older than a day without anyone logging in, and leaves valid sessions and newer attempts.
- Cookie attributes on login and setup: HttpOnly, Secure, SameSite=Lax, Path=/, Max-Age equal to the remaining lifetime.
- Unknown, malformed or empty cookie is unauthenticated (no 500).
- After logout, replaying the old cookie is unauthenticated and the row is gone; the response clears the cookie.
- With an injectable clock: idle 91 days is rejected and deleted; used every 30 days is rejected after 1 year; used within 90 days slides `last_seen`.
- The 21st session evicts the oldest.
- Logout with a foreign or missing `Origin` is refused.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
