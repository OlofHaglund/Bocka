# Installed app (PWA)

This is about an instance with a server. Without one (`LOCAL_ONLY`) another service worker
is used: [local-first.md](local-first.md), "Local only, as built".

Bocka can be installed from the browser and then opens from its own icon in its
own window (APP008). Owner decisions: an offline page when the server cannot be
reached, **no task text stored on the device**, and a check mark as icon.

## Files (`public/`, copied to the site root)

| File | Purpose |
|---|---|
| `manifest.webmanifest` | Name "Bocka", `id`, `start_url` and `scope` `/`, `display: standalone`, colours, icons. |
| `icons/icon.svg`, `icon-192.png`, `icon-512.png` | The icon with rounded corners; the SVG is also the browser tab icon. |
| `icons/maskable-512.png`, `icons/apple-touch-icon.png` (180 px) | Full square; the system cuts the shape. |
| `offline.html`, `offline.css` | The offline page: "You are offline" and "Try again", which loads the asked-for page again. No script; a separate stylesheet because the security policy refuses inline styles. Follows the system's light or dark setting. |
| `sw.js` | The service worker, shared with reminders ([reminders.md](reminders.md)). |

The files hold no instance data and are public. Before setup they are exempt
from the redirect to `/setup`, or the browser would store a redirect.
Paths with dot segments (`..`, also encoded) are 404 for the whole app, so an
exempt prefix never leads to a page.

## Service worker

- Registered on every page load (`pages::browser::register_worker`), without
  asking for any permission. Notifications are still asked for as before.
- **Install** stores `offline.html` and `offline.css`, nothing else.
  **Activate** deletes stores with another name. Change the number in
  `OFFLINE_CACHE` when one of the files changes.
- **Network first:** a page load (`GET` navigation) goes to the server; only
  when it fails without an answer is the offline page shown. Error answers
  (for example 502 from a proxy) are shown as they are.
- Not touched: forms, server functions, scripts, other origins, and
  `/settings/backup.json` (the offline page must not be saved as a backup).

## Title bar colour

Two `theme-color` tags (system light, system dark) hold the page background of
the theme in use; choosing a theme updates them at once.

## Requirements

HTTPS, or `localhost`. There is no install button in the app: the browser
offers it.

## Details

- The offline page follows the theme of the system, not the one chosen in Bocka. The splash screen is blue.
