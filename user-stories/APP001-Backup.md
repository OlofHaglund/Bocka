# Back Up Application

## User Story

As the owner I would like to go into settings att push a button that generates a backup of all my tasks and views.
I want to have it generally accepted format as JSON. I want the strucutre to be stabile so it can survive multiple version of the app.

### Decisions
Design in [settings.md](../design/settings.md) and [backup-format.md](../design/backup-format.md). Owner decisions: settings is its own page `/settings`; the backup is JSON with a versioned, stable structure.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### APP001-A1 Downloading the backup without a session
- **Actor:** Anonymous client, or someone with a guessed URL.
- **Target asset:** All tasks, tags, views and events.
- **Goal:** Get the full data set in one request.
- **Abuse path:** 1) Request `GET /settings/backup.json` with no, a garbage, an expired or a logged-out cookie.
- **Impact:** H. **Likelihood:** M.

### APP001-A2 Secrets in the backup file
- **Actor:** Anyone who later gets the file (cloud storage, mail, a shared folder).
- **Target asset:** The password hash, session tokens, push subscriptions, VAPID private key.
- **Goal:** Take over the instance or send notifications from a backup file.
- **Abuse path:** 1) The export dumps whole tables. 2) The file contains secrets that outlive the backup's purpose.
- **Impact:** H. **Likelihood:** L.

### APP001-A3 Backup left in caches or history
- **Actor:** Next person on a shared device, a caching proxy.
- **Target asset:** The backup content.
- **Goal:** Read a cached copy of the backup.
- **Abuse path:** 1) The owner downloads a backup on a shared computer. 2) A proxy or the browser cache keeps it.
- **Impact:** M. **Likelihood:** L.

### APP001-A4 Cross-site reading or triggering of the backup
- **Actor:** Malicious website visited by the owner.
- **Target asset:** The backup content.
- **Goal:** Read the backup through the owner's cookie (script `fetch`, `<script src>`, JSON hijacking).
- **Abuse path:** 1) An attacker page loads `/settings/backup.json` cross-site.
- **Impact:** H. **Likelihood:** L.

### APP001-A5 Expensive export
- **Actor:** Script with a session.
- **Target asset:** Database and CPU.
- **Goal:** Slow the server by downloading backups in a loop.
- **Abuse path:** 1) Request the backup in parallel many times.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Session required (401 without, no body); no data in the error. | Unauthenticated requests logged. |
| A2 | The export is an explicit list of fields (backup-format.md); no secret table or column is read. | Test that the file contains no hash, token, subscription or key. |
| A3 | `Cache-Control: private, no-store`, `Content-Disposition: attachment`. | Header tests. |
| A4 | Content is JSON with `Content-Type: application/json` and `X-Content-Type-Options: nosniff` (not executable as script); no CORS headers, so cross-site `fetch` cannot read it; SameSite=Lax. | Header tests. |
| A5 | Bounded data (limits: 2000 tasks etc.); one consistent read transaction; ingress rate limit (optional, [deployment.md](../design/deployment.md)). | Log each export with its size. |

### Validation checks (tests)
- With a session the file is valid JSON in format version 1 with every task (active and completed), tag, view and event and all their fields; ids are the public UUIDs; references are consistent.
- Without a session: 401 and no data.
- The file contains no password hash, session token, push endpoint or key, VAPID key.
- Headers: `application/json`, `attachment` with the dated file name, `private, no-store`, `nosniff`.
- Export → restore (APP002) → export gives the same content (apart from `exported_at`).

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
