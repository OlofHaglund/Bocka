# Login

## User Story
As the owner I want to log in with my password, so only I can use my instance.

> Changed with the move to a self-hosted, single-owner design: there are no
> accounts and no email; the login form has a password field only.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### AU002-A1 Password guessing
- **Actor:** Remote attacker with a common-password list, possibly from many IPs.
- **Target asset:** The instance and all its data.
- **Goal:** Find the password.
- **Abuse path:** 1) Script POSTs the login server function with password after password. 2) Spread over many IPs to stay under per-IP limits. 3) A correct guess yields a session cookie.
- **Impact:** H. **Likelihood:** H.

### AU002-A2 Lockout of the owner (abuse of the throttle)
- **Actor:** Griefer.
- **Target asset:** The owner's ability to log in on a new device.
- **Goal:** Keep the owner from logging in.
- **Abuse path:** 1) Send wrong passwords until the global failure limit is reached. 2) The owner's correct password is refused for the rest of the window. 3) Repeat every window.
- **Impact:** M. **Likelihood:** M.

### AU002-A3 Login CSRF / forced login
- **Actor:** Malicious website.
- **Target asset:** The owner's browser state.
- **Goal:** Submit logins from the owner's browser (to burn the throttle or probe).
- **Abuse path:** 1) Attacker page auto-submits a cross-site POST to the login endpoint.
- **Impact:** L. **Likelihood:** L.

### AU002-A4 Session fixation
- **Actor:** Attacker able to plant a cookie (sibling subdomain, network).
- **Target asset:** The owner's session.
- **Goal:** Know the session token before the owner logs in.
- **Abuse path:** 1) Set `session=KNOWN` in the owner's browser. 2) Owner logs in. 3) If the server reuses the token, the attacker is logged in.
- **Impact:** H. **Likelihood:** L.

### AU002-A5 Sensitive data leakage in logs, errors or SQL
- **Actor:** Anyone with log access, or an attacker triggering errors.
- **Target asset:** The password and its hash.
- **Goal:** Harvest the credential.
- **Abuse path:** 1) Fail a login with a payload such as `' OR 1=1--`. 2) Look for the password, the hash or DB error detail in the response and logs.
- **Impact:** H. **Likelihood:** L.

### AU002-A6 Resource exhaustion through argon2
- **Actor:** Anonymous attacker.
- **Target asset:** CPU and availability.
- **Goal:** Deny service by making the server hash constantly.
- **Abuse path:** 1) Send many login requests in parallel, with long passwords.
- **Impact:** M. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Argon2id verification; per-IP throttle (10 failures per 15 minutes); global throttle (100 failures per hour across all IPs), checked before hashing; password at least 12 characters (AU006, AU007). | Log each failure with time and IP (never the password); log throttle trips. |
| A2 | Short, non-escalating windows (no permanent lock). Existing sessions are unaffected by the throttle (90-day sessions, AU003), so the owner keeps working on known devices. Accepted (SECURITY.md). | Log global throttle activations with the number of distinct IPs. |
| A3 | `SameSite=Lax` cookie plus the Origin check on the login function (missing or mismatching `Origin` is rejected); POST only. | Log Origin rejections. |
| A4 | A new 32-byte CSPRNG token on every login; a presented session cookie is ignored and its row deleted; cookie HttpOnly, Secure, Path=/. | Log session creation with IP. |
| A5 | sqlx bound parameters; request bodies and passwords are never logged; config `Debug` redacts secrets; generic errors to the client, details only in the server log. | Code review; the smoke test (`scripts/smoke-deploy.sh`) searches the server log for the values it used. |
| A6 | Body size limit; password length checked before hashing (max 128); argon2 concurrency semaphore; throttles are checked before hashing. | Log throttle hits. |

### Validation checks (tests)
- With setup not done, `/login` redirects to `/setup` and login is refused.
- Correct password: a session cookie (HttpOnly, Secure, SameSite=Lax, Path=/, Max-Age) is set and the response redirects to `/`.
- Wrong password: "Invalid password." and no session.
- 10 failures from one IP within 15 minutes: the 11th attempt is refused even with the correct password; it works after the window (injectable clock or backdated rows). Another IP is unaffected.
- 100 failures in one hour across many IPs: the next attempt from a new IP is refused; an existing session still works.
- A pre-set `session=KNOWN` cookie is replaced by a new token; `KNOWN` does not authenticate afterwards.
- Login with a foreign, `null` or missing `Origin` is refused and creates no session.
- A password of 129+ characters is refused without hashing.
- Logs for a failed login contain no password or hash; `' OR '1'='1` does not log in.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
