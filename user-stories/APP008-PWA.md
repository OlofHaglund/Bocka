# Run as an Installed App (PWA)

## User Story

As the owner I would like to run the app as a PWA, so that it opens from its own icon and in its own window.

### Decisions
Design in [pwa.md](../design/pwa.md). Owner decisions: without a connection the app shows an offline page, and no task text is stored on the device; the icon is a simple check mark.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### APP008-A1 Task text left on the device
- **Actor:** The next person on a shared or lost device.
- **Target asset:** Task titles, descriptions, tags.
- **Goal:** Read tasks from the service worker's storage after logout.
- **Abuse path:** 1) The worker stores pages or server answers. 2) The owner logs out or loses the device. 3) The files are read offline.
- **Impact:** H. **Likelihood:** M.

### APP008-A2 Old version kept by the worker
- **Actor:** The app (design bug).
- **Target asset:** Availability, security fixes.
- **Goal:** (Accidental) an installed app keeps running old pages or scripts after an upgrade.
- **Abuse path:** 1) The worker answers from storage before the network. 2) The server is upgraded. 3) The installed app never sees it.
- **Impact:** M. **Likelihood:** M.

### APP008-A3 Offline page saved in place of data
- **Actor:** The app (design bug).
- **Target asset:** The owner's backup; a form being sent.
- **Goal:** (Accidental) the owner believes a backup was downloaded, or a change saved, when the server was not reached.
- **Abuse path:** 1) The connection drops. 2) The owner clicks "Download backup". 3) The worker answers with the offline page, saved as the backup file.
- **Impact:** H. **Likelihood:** L.

### APP008-A4 Public app files reveal or open something
- **Actor:** Anonymous client.
- **Target asset:** Instance details; the login and setup redirects.
- **Goal:** Learn about the instance from the manifest or offline page, or reach a page without logging in through the paths exempt from the setup redirect.
- **Abuse path:** 1) Request the manifest, the offline page and paths that resemble them, with and without setup.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | The worker stores only a fixed list of two static files; pages and answers are never written to storage; pages stay `private, no-store`. | Test of `sw.js`: nothing but the fixed list is stored. |
| A2 | Network first: a stored file is used only when the request fails; older stores are deleted on activation; `/sw.js` is `no-cache`. | Test of `sw.js` and its header. |
| A3 | Only `GET` page loads fall back; the backup path and forms are left to the browser. | Test of `sw.js` for the method and the backup path. |
| A4 | Static files with fixed text only; exact exempt paths (and `/icons/`), which lead to no page; a path with dot segments (`/icons/../settings`) is 404. | Route-table tests with the exempt and look-alike paths; the files hold no instance data. |

### Validation checks (tests)
- The manifest is valid JSON, served as `application/manifest+json`, with name, start address and scope `/`, `standalone`, and 192 and 512 pixel icons plus a maskable one; every icon exists, is served with its type and has the stated size.
- Every page (`/`, `/login`, `/setup`, `/settings`) links the manifest and the icons and has the `theme-color` of the chosen theme, equal to `--bg` in the stylesheet; a hostile `theme` cookie gives the system colours.
- The manifest, icons, offline page and its stylesheet are served without a session and before setup; look-alike paths still redirect to `/setup`.
- The offline page has no script, no inline style and nothing from another origin (it works under the security policy).
- `sw.js`: stores exactly the offline page and its stylesheet, never a response it fetched; uses them only after a failed request; leaves non-`GET` requests, other origins and `/settings/backup.json` alone; deletes older stores.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
