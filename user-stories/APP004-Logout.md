# Logout

## User Story

As the owner I would like to be able to log out from my client.

### Decisions
The `logout` server function already exists (AU003). This story adds a "Log out" button to the settings page ([settings.md](../design/settings.md)); it ends only this device's session.

Update (owner decision): a button "Log out on all other devices", for a lost device. No list of devices.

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

### APP004-A3 A lost device keeps access or keeps showing tasks
- **Actor:** The finder of a lost phone; someone with a copied cookie.
- **Target asset:** The instance; task titles in notifications.
- **Goal:** Stay logged in, or keep receiving reminders, after the owner logged out all other devices.
- **Abuse path:** 1) The owner uses "Log out on all other devices". 2) The old cookie is replayed. 3) Or the push subscription still gets titles.
- **Impact:** H. **Likelihood:** L.

### APP004-A4 A logged-out device keeps showing task titles
- **Actor:** The next person at a shared or sold device.
- **Target asset:** Task titles in notifications.
- **Goal:** Read the owner's reminders after the owner logged out there.
- **Abuse path:** 1) The owner logs out. 2) The push subscription is still stored. 3) Reminders keep arriving.
- **Impact:** M. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Logout deletes the session row and clears the cookie (AU003); pages are `private, no-store`. | Test that a replayed cookie is refused after logout. |
| A3 | `logout_others` deletes all other sessions and all other push subscriptions in one transaction; needs a session; the sent push address can only keep one subscription, never add one. | Number of ended sessions and subscriptions logged (no address); tests. |
| A4 | `logout` removes the push subscription of this browser in the same transaction as the session (only with a valid session). | Test. |
| A2 | Origin check on `logout` and `logout_others`. | Origin rejections logged. |

### Validation checks (tests)
- The settings page has a "Log out" button posting to `logout`; after it the old cookie is unauthenticated and `/` redirects to `/login`; other sessions keep working; a foreign Origin logs nothing out.
- Logging out removes the push subscription with the sent address and no other; without a valid session, or with an empty, unknown or malformed address, no subscription is removed and logging out still works.
- "Log out on all other devices": other sessions are unauthenticated, this one keeps working with the same cookie; only the push subscription with the sent address is left (none for an empty, missing or unknown one); without a session or with a foreign Origin nothing changes; the settings page shows the button and, for `?notice=others_logged_out`, the confirmation.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
