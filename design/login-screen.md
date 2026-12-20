# Login Screen Design

Covers first-run setup (AU006), the login page (AU002) and the change-password
page (AU007), which share the same layout. Session behaviour (AU003) is
invisible to the owner apart from staying logged in. The instance has one
owner and no accounts, so there is no email, registration or username.

## Routes

| Route | Page | Not set up | Set up, logged out | Logged in |
|---|---|---|---|---|
| `/setup` | Choose your password | Shown | Redirect to `/login` | Redirect to `/` |
| `/login` | Login form | Redirect to `/setup` | Shown | Redirect to `/` |
| `/password` | Change password | Redirect to `/setup` | Redirect to `/login` | Shown |
| `/` | Home | Redirect to `/setup` | Redirect to `/login` | Shown |

## Layout

One centred card, max width 24rem, on a plain page.

```
            +----------------------------------+
            |            Bocka             |   <- app name, h1
            |                                  |
            |  Log in                          |   <- page title, h2
            |                                  |
            |  +----------------------------+  |
            |  | ! Invalid password.        |  |   <- error banner (only on error)
            |  +----------------------------+  |
            |                                  |
            |  Password                        |
            |  [____________________________]  |
            |                                  |
            |  [          Log in            ]  |   <- primary button, full width
            +----------------------------------+
```

- **Setup** card (`/setup`): title "Set up Bocka", the text "Choose the
  password that protects this instance.", fields "Password" (hint "At least 12
  characters.") and "Repeat password", button "Save password".
- **Change password** card (`/password`): title "Change password", fields
  "Current password", "New password" (hint "At least 12 characters.") and
  "Repeat new password", the note "You will be signed out on all other
  devices.", button "Change password", footer link "Back" to `/`.

## Fields

| Field | `type` | `autocomplete` | Constraints |
|---|---|---|---|
| Password (login, current) | `password` | `current-password` | required, max 128 |
| Password, repeat (setup, new) | `password` | `new-password` | required, 12–128 |

A hidden `username` field with a fixed value (`owner`, `autocomplete="username"`)
helps password managers store the entry; the server ignores it. The browser
constraints are a convenience only; the server validates everything again.
Pasting is never blocked.

## States

- **Idle:** empty form, focus on the first password field.
- **Submitting:** button disabled with the text "Logging in…" / "Saving…", so
  a double-click doesn't submit twice.
- **Error:** red banner above the form with `role="alert"`. Password fields
  are always cleared. Messages:
  - Login, wrong password: "Invalid password."
  - Login or change, throttled: "Too many attempts. Try again in a few minutes."
  - Setup or change, too short or too long: "Password must be 12 to 128 characters."
  - Setup or change, repeat differs: "The passwords do not match."
  - Change, wrong current password: "Current password is wrong."
  - Setup when already set up: redirect to `/login` (no message).
  - Anything else: "Something went wrong. Try again." (details only in the
    server log).
- **Success:** setup and login redirect to `/`; change password redirects to
  `/` with the banner "Password changed."

## Home page

The home page has no header ([Home-Screen.md](Home-Screen.md)). Change password
and log out are on the settings page ([settings.md](settings.md)), reached by
the gear icon; `/password` redirects to `/settings`.

## Visual style

Uses the system font and no images or external resources.

| Token | Value | Use |
|---|---|---|
| Background | `#f5f5f7` | page |
| Surface | `#ffffff`, 1px `#d0d0d7` border, 8px radius | card |
| Text | `#1d1d1f` | body |
| Muted | `#5f5f6a` | hints, footer |
| Primary | `#2457c5`, hover `#1b4399`, white text | button, links |
| Error | `#b3261e` on `#fdecea` | error banner |
| Focus | 2px `#2457c5` outline, 2px offset | all controls |

Spacing is in steps of 0.5rem. Inputs and the button are at least 2.75rem
high (touch target).

## Accessibility

- Every input has a visible `<label for>`; hints are linked with
  `aria-describedby`.
- The error banner has `role="alert"`, so screen readers announce it.
- Contrast meets WCAG AA (all text colours above are at least 4.5:1 on their
  background).
- Fully usable by keyboard; the focus outline is never removed.

## Details

- Change password checks the session, the rules for the new password, the throttle and then the current password. Only a wrong current password, a wrong login and a refused setup count as failures.
- If the server can't look up whether setup is done, it acts as if it is, so a database error never opens `/setup`. Before setup only `/setup`, `/healthz`, `/pkg/` and `/api/` can be reached.
- `bocka reset-password` does not run migrations.
