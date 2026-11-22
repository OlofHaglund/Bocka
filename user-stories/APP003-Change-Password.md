# Change Password

## User Story

As the owner I want to be able in the settings I would like to be able to change the password for the instance. 

### Decisions
The change-password feature already exists ([AU007](AU007-Change-Password.md)); this story moves it into the settings page ([settings.md](../design/settings.md)). The form, rules, server function and the AU007 abuse cases and mitigations apply unchanged; `/password` redirects to `/settings`.

## Abuse Cases

### APP003-A1 All AU007 abuse cases
- **Actor, asset, goal, path:** as AU007-A1 to AU007-A5 (stolen session, guessing the current password, keeping access after a change, CSRF, leakage).
- **Impact:** H. **Likelihood:** M.

### APP003-A2 Error text or password echoed on the settings page
- **Actor:** Anyone with log or screen access.
- **Target asset:** The passwords.
- **Goal:** Read a password from the settings page after a failed change.
- **Abuse path:** 1) A failed change redirects to `/settings?error=…`. 2) The page or URL contains the typed value.
- **Impact:** H. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | As AU007. | As AU007. |
| A2 | Only the error code in the URL; password fields are never refilled; `/settings` is `private, no-store`. | Test that the redirect and page contain no password. |

### Validation checks (tests)
- `/password` redirects to `/settings`; the settings page contains the change-password form; a successful change redirects to `/settings?notice=password_changed` and the AU007 checks still pass.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
