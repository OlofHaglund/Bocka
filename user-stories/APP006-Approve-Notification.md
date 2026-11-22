# Approve Notification

## User Story

As the owner I would like from the settings to be able to turn on notifications again if I have turned them off.

### Decisions
Design in [settings.md](../design/settings.md) "Notifications on this device". The switch turns this device back on by asking for permission and subscribing again (TK006 rules apply).

## Abuse Cases

### APP006-A1 Subscribing an attacker's endpoint
- **Actor:** Script with a session; CSRF attacker.
- **Target asset:** Task titles (sent in notifications).
- **Goal:** Make the server send reminders to an attacker-controlled endpoint.
- **Abuse path:** 1) Call `save_push_subscription` with the attacker's own push-service endpoint, cross-site or with a stolen session.
- **Impact:** M. **Likelihood:** L.

### APP006-A2 Re-subscribing without the owner's consent
- **Actor:** The app (bug).
- **Target asset:** The owner's choice.
- **Goal:** (Accidental) turn notifications on again without the switch.
- **Abuse path:** 1) A later reminder or page load subscribes again after Off.
- **Impact:** L. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | As TK006-A1/A2/A7: Origin guard, session, endpoint allow-list and key checks, at most 10 subscriptions; a password change deletes all. | As TK006. |
| A2 | Only the switch re-subscribes a device that was switched off (browser flag). | Browser-side; covered by GAP-52 (no browser tests). |

### Validation checks (tests)
- After Off and On, the device has exactly one subscription row; TK006 endpoint rules still apply to `save_push_subscription`.
- The settings page shows the notifications section with the switch (server-rendered markup).

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
