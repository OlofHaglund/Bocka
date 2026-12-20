# Version

## User Story

As a user I would like in the settings page, be able to se which is the current version running.

### Decisions
Design in [settings.md](../design/settings.md) "About". Chosen by the team: the last section of the settings page, text only.

## Abuse Cases

### APP009-A1 Version tells an attacker which holes to try
- **Actor:** Someone on the internet without the password.
- **Target asset:** The instance.
- **Goal:** Find out that an old version with a known hole is running.
- **Abuse path:** 1) Open the login page, an error page or `/healthz`. 2) Read the version. 3) Use a published hole.
- **Impact:** M. **Likelihood:** L.

### APP009-A2 Wrong version shown
- **Actor:** The app (bug).
- **Target asset:** The owner's decision to update.
- **Goal:** (Accidental) the owner believes that a security update is installed when it isn't.
- **Abuse path:** 1) The version is written by hand in the page. 2) A release forgets to change it.
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Shown only on the settings page, which needs a login; no version in response headers, the login and setup pages or `/healthz`. Accepted: the public program files under `/pkg/` differ per version and contain the number (settings.md "About"). | Test that the public pages and headers don't have it. |
| A2 | Taken from `Cargo.toml` at build time, the same number as in a backup's `app_version`. | Test that the page shows the version of the package. |

### Validation checks (tests)
- `/settings` shows "Bocka version " and the version of the package, in the last section, "About".
- `/login`, `/setup`, `/healthz`, a redirect from `/settings` when logged out, and all response headers don't contain the version.
