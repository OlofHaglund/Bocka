# Dark Mode

## User Story

As the owner I would like to switch between light mode and dark mode in the settings. The default should be based on my system defaults.

### Decisions
Design in [settings.md](../design/settings.md) "Theme". Owner decisions: light and dark, chosen in settings, defaulting to the system setting.

## Abuse Cases

### APP007-A1 Hostile theme cookie
- **Actor:** Script on a sibling subdomain (AS-3), or the owner editing cookies.
- **Target asset:** The page markup.
- **Goal:** Inject markup or CSS through the `theme` cookie that the server renders into `<html>`.
- **Abuse path:** 1) Set `theme="><script>…` or a 1 MB value. 2) The server copies it into an attribute.
- **Impact:** H. **Likelihood:** L.

### APP007-A2 Unreadable text
- **Actor:** The app (design bug).
- **Target asset:** Readability and accessibility.
- **Goal:** (Accidental) text or focus outlines invisible in one theme.
- **Abuse path:** 1) A colour is hard-coded instead of a token, or the dark tokens have low contrast.
- **Impact:** M. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | The server maps the cookie to one of three fixed values (`system`, `light`, `dark`); anything else is `system`; only the fixed word is rendered. | Test with hostile cookie values. |
| A2 | All colours as CSS custom properties with a light and a dark set; contrast at least 4.5:1 for text in both. | Review of the token table; test that the stylesheet has no hard-coded colours outside the token blocks. |

### Validation checks (tests)
- No cookie, `system`, `light`, `dark` render `data-theme` accordingly on `/`, `/settings`, `/login` and `/setup`; any other value (hostile, long, empty) renders `system`.
- The settings page has the three theme choices with the current one selected.
- The stylesheet defines the colour tokens for both themes.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
