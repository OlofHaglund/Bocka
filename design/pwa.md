# Installed app (PWA)

The app works without a connection, with and without a server: [sync.md](sync.md) and
[local-first.md](local-first.md), "Local only, as built".

Bocka can be installed from the browser and then opens from its own icon in its
own window (APP008). Owner decisions: a check mark as icon, and an offline page when the
server cannot be reached, which is now only needed for the guide and before the app was
opened once. "No task text stored on the device" was reversed with APP010.

## Files (`public/`, copied to the site root)

| File | Purpose |
|---|---|
| `manifest.webmanifest` | Name "Bocka", `id`, `start_url` and `scope` `/`, `display: standalone`, colours, icons. |
| `icons/icon.svg`, `icon-192.png`, `icon-512.png` | The icon with rounded corners; the SVG is also the browser tab icon. |
| `icons/maskable-512.png`, `icons/apple-touch-icon.png` (180 px) | Full square; the system cuts the shape. |
| `fonts/` | The typeface ([visual-design.md](visual-design.md)) and its licence. The two font files are stored for use offline. |
| `offline.html`, `offline.css` | The offline page: "You are offline" and "Try again", which loads the asked-for page again. No script; a separate stylesheet because the security policy refuses inline styles. Follows the system's light or dark setting. |
| `sw.js` | The service worker with a server: reminders ([reminders.md](reminders.md)), and all of `sw-local.js`. |
| `sw-local.js` | Stores the app's files. Alone it is the service worker without a server. |

The files hold no instance data and are public. Before setup they are exempt
from the redirect to `/setup`, or the browser would store a redirect.
Paths with dot segments (`..`, also encoded) are 404 for the whole app, so an
exempt prefix never leads to a page.

## Service worker

- Registered on every page load, without asking for any permission. Notifications are still
  asked for as before.
- **A running page tells it which files it uses.** All are fetched again and stored only when
  every one arrived, so they belong to one version. `/` is stored too: it is the empty page
  without any task. An answer that was redirected (to the login page) is never stored.
- **Network first:** the stored file is used when the server doesn't start to answer within 4
  seconds, and then for a minute at once.
- Error answers (for example 502 from a proxy) are shown as they are.
- Not touched: forms, server functions, `/sync`, other origins, and `/settings/backup.json`.
- The guide is not stored; it shows the offline page.

## Title bar colour

Two `theme-color` tags (system light, system dark) hold the page background of
the theme in use; choosing a theme updates them at once.

## Requirements

HTTPS, or `localhost`. There is no install button in the app: the browser
offers it.

## Details

- The offline page follows the theme of the system, not the one chosen in Bocka. The splash screen is blue.
