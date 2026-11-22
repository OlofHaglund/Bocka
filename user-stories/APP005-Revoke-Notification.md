# Revoke Notification

## User Story

As the owner I would like from the app stop receiving notifications from the app.

### Decisions
Design in [settings.md](../design/settings.md) "Notifications on this device". Owner decision: turning notifications off affects this device only.

## Abuse Cases

### APP005-A1 Removing other devices' subscriptions
- **Actor:** Script with a session; CSRF attacker.
- **Target asset:** Notifications on the owner's other devices.
- **Goal:** Silently stop reminders on all devices.
- **Abuse path:** 1) Call `remove_push_subscription` with other endpoints, wildcards, an empty value, or SQL text. 2) Or cross-site.
- **Impact:** M. **Likelihood:** L.

### APP005-A2 "Off" that is not really off
- **Actor:** The app itself (bug).
- **Target asset:** The owner's trust and attention.
- **Goal:** (Accidental) notifications keep arriving after Off.
- **Abuse path:** 1) The browser unsubscribes but the server row stays, or the reverse; setting a reminder subscribes again.
- **Impact:** M. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Origin guard and session; deletes only the row whose endpoint equals the given value exactly (bound parameter, no patterns); an empty or malformed value deletes nothing. | Deletions logged (count only). |
| A2 | Server row removed first, then the browser unsubscribes; "off" is remembered in the browser so a new reminder does not re-subscribe; a 404/410 from the push service also removes the row (TK006). | Test that the scheduler sends nothing to a removed endpoint. |

### Validation checks (tests)
- `remove_push_subscription` with an existing endpoint removes that row only; other rows stay; an unknown, empty or malformed value removes nothing and is not an error; `%` and `*` match nothing.
- Without a session or with a foreign Origin nothing is removed.
- After removal the scheduler sends nothing to that endpoint.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
