# Logout

## User Story

As the owner I would like to be able to log out from my client.

### Decisions
The `logout` server function already exists (AU003). This story adds a "Log out" button to the settings page ([settings.md](../design/settings.md)); it ends only this device's session.

## Abuse Cases

### APP004-A1 Session survives logout
- **Actor:** Someone who copied the cookie, the next person at the device.
- **Target asset:** The session.
- **Goal:** Keep using the session after the owner logged out.
- **Abuse path:** 1) Owner logs out. 2) The old cookie is replayed. 3) Or the back button shows cached pages.
- **Impact:** H. **Likelihood:** M.

### APP004-A2 Forced logout (CSRF)
- **Actor:** Malicious website.
- **Target asset:** The owner's convenience.
- **Goal:** Log the owner out repeatedly.
- **Abuse path:** 1) A cross-site POST to the logout function.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Logout deletes the session row and clears the cookie (AU003); pages are `private, no-store`. | Test that a replayed cookie is refused after logout. |
| A2 | Origin check on `logout`. | Origin rejections logged. |

### Validation checks (tests)
- The settings page has a "Log out" button posting to `logout`; after it the old cookie is unauthenticated and `/` redirects to `/login`; other sessions keep working; a foreign Origin logs nothing out.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
