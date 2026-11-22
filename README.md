# Bocka

Bocka is a to-do list web application. It is written in Rust with
[Leptos](https://leptos.dev) and axum, and stores its data in PostgreSQL.
It is meant to be self-hosted: one instance has one owner, protected by one
password. There are no accounts, no email and no outgoing mail. The owner
can add tasks, tag them, and see them in views.

## Requirements

- Rust installed through [rustup](https://rustup.rs). A distribution `cargo`
  can't build the browser part, because it lacks the wasm target.
- cargo-leptos: `cargo install --locked cargo-leptos`
- podman, for the development database

## Setup

```bash
cp .env.example .env
$EDITOR .env        # set POSTGRES_PASSWORD (letters and digits only)
scripts/db.sh up    # start Postgres
```

The comments in `.env.example` explain each setting. There is no mail
configuration: the app sends no email.

### Resetting the development database

The migrations were rewritten for the single-owner schema, so a database
created by an earlier version must be dropped and recreated. This deletes all
its data:

```bash
scripts/db.sh down                # stops and removes the container
podman volume rm bocka-db     # drops the data volume
scripts/db.sh up                  # fresh, empty database
```

## Build

```bash
cargo leptos build --release
```

## Run

```bash
cargo leptos watch            # development, with live reload
cargo leptos serve --release  # optimized build
```

The app is served at <http://127.0.0.1:3000>. Database migrations run
automatically at startup.

## Reminders and notifications

A task with a due date can have a reminder time ("Remind me" under Repeat in
the date popover). At that time on the due date, in the time zone of your
browser, the app shows a popup in the open page and sends a browser push
notification with the task title.

- **Outbound HTTPS.** Push notifications are sent by the server to the push
  service of your browser (Google, Mozilla, Apple or Microsoft; only these hosts
  are accepted) on port 443. The server needs outbound HTTPS to them, for
  example `fcm.googleapis.com` and `updates.push.services.mozilla.com`. Without
  it the reminders still show in the open page. There is no other outbound
  traffic (no mail).
- **HTTPS in the browser.** Browsers allow notifications and the service
  worker only on HTTPS pages, with `http://localhost` (and `127.0.0.1`) as the
  exception for development. Behind a reverse proxy, serve the app over HTTPS.
- **Keys.** The server creates a VAPID key pair on its first start and keeps it
  in the database (the private key never leaves the server). Optionally set
  `VAPID_CONTACT` (a `mailto:` or `https://` address) as the contact in the push
  requests; some push services want a real address. The default is
  `mailto:noreply@localhost`.
- **First use.** Choosing a reminder time asks the browser for permission to
  show notifications. If you refuse, the reminder is still saved and shows in
  the app.
- **Turning notifications off and on.** The settings page has a switch
  "Notifications on this device". Off removes this browser's subscription from the
  server and from the browser; other devices keep theirs. A device that was
  switched off is not subscribed again by setting a reminder, only by the
  switch (On asks for permission again). You can also block notifications in the
  browser's site settings (the switch is then disabled). Changing the
  password, or `bocka reset-password`, deletes all stored subscriptions on
  the server too, so devices that were logged in stop receiving titles; choose a
  reminder time again, or turn the switch off and on, to subscribe a browser.

## Theme

The settings page has an Appearance section with System (the default,
follows the operating system), Light and Dark. The choice is stored per browser
in the `theme` cookie and applies at once and on every page, including login.

## Deleting

Right-click a task (or press the context-menu key or Shift+F10 on its title, or
long-press on a touch screen) and choose Delete, or use Delete in the task's detail
view. There is no confirmation; a banner offers Undo for 10 seconds (the server
keeps the task text for 60 seconds for it, then purges it). A recurring task is
deleted with its whole series. Custom views and events have the same menu in the
left pane and ask for confirmation first; tasks are not changed when a view or
event is deleted.

## First run and the password

A fresh instance has no password. Every page redirects to `/setup`, where the
first visitor chooses the password (12 to 128 characters) and is logged in.
There is no other guard, so:

- Open `/setup` yourself right after the first start.
- In production, deploy without a public route (ingress, port forward) until
  setup is done, then add the route.

Afterwards `/setup` redirects to `/login`. The settings page (`/settings`, the
gear icon in the left pane) has the backup and restore of the data, the "Change
password" form (`/password` leads there), the notifications switch for this
device, the theme and a "Log out" button. Changing the password ends all other
sessions.

## Forgot the password

There is no email reset. Run the server binary with the `reset-password`
subcommand on the server, with the same `DATABASE_URL` as the server:

```bash
cargo run --features ssr -- reset-password       # development
bocka reset-password                         # installed binary
kubectl exec -it deploy/bocka -c app -- bocka reset-password   # Kubernetes
```

It clears the password, ends all sessions, prints how many it ended and exits
without starting the server. Tasks, tags and views are kept. Until the owner
completes `/setup` again, anyone who can reach the instance can choose the
password and read the data, so open `/setup` immediately (or remove the public
route first).

## Self-hosting

The app runs as one pod: the app container and its own Postgres 17 container
(Postgres listens on localhost inside the pod, nothing publishes a database
port). The app serves plain HTTP on port 3000. **TLS is not included**: put
your own HTTPS reverse proxy or Ingress in front. The session cookie is
`Secure`, so login only works over HTTPS (or `http://localhost`); do not
disable that. The proxy must keep the `Host` header.

Files: `Containerfile` (image), `compose.yaml`, `deploy/kubernetes/`
(`bocka.yaml`, `secret.example.yaml`, `ingress.example.yaml`). Details:
`design/deployment.md`.

### Compose (docker or podman)

```bash
cp .env.example .env
openssl rand -hex 24          # copy the output into POSTGRES_PASSWORD in .env
$EDITOR .env
podman compose up -d --build  # or: docker compose up -d --build
curl -sI http://127.0.0.1:3000/healthz
```

Compose refuses to start without `POSTGRES_PASSWORD`. Use letters and digits
only (`openssl rand -hex 24` does). The app is published on
`127.0.0.1:3000` (`APP_BIND`, `APP_PORT`). The stack is named `bocka-stack`
with its own volume `bocka-stack_pgdata`, so it does not clash with the
development container `bocka-db` from `scripts/db.sh` (only the host
ports can overlap: change `APP_PORT` or `DB_PORT`).

**`compose down -v` deletes the database volume and all data.** Use plain
`compose down` to stop. Back up first (below).

### Kubernetes

1. Use a published image (`ghcr.io/<owner>/bocka:<tag>`, see "Publishing the
   image" below) or build your own and push it to your registry, then set
   `image:` in `deploy/kubernetes/bocka.yaml`.
2. Create the Secret (letters and digits only; never commit it):

   ```bash
   kubectl create secret generic bocka-db \
     --from-literal=POSTGRES_USER=todo \
     --from-literal=POSTGRES_PASSWORD="$(openssl rand -hex 24)" \
     --from-literal=POSTGRES_DB=todo
   ```

3. `kubectl apply -f deploy/kubernetes/bocka.yaml` creates a 1 Gi PVC, a
   Deployment (one pod with two containers, `replicas: 1`, `Recreate`) and a
   ClusterIP Service on port 3000. Do not scale it up: two Postgres processes
   must never share the volume.
4. Finish first-run setup (below), then add your Ingress
   (`deploy/kubernetes/ingress.example.yaml`).

The app container may restart once or twice while Postgres starts (GAP-66).

Local test with podman (no cluster): create the Secret as a file and play
both, publishing the port:

```bash
podman kube play secret.yaml      # one file per call: podman 4.x accepts only one
podman kube play --publish 127.0.0.1:3000:3000 deploy/kubernetes/bocka.yaml
podman kube down deploy/kubernetes/bocka.yaml   # add --force to remove volumes
```

`podman kube play` ignores `strategy`, and the PVC becomes a podman volume.
`kube down` leaves the Secret behind: remove it with `podman secret rm bocka-db`.
The app builds `DATABASE_URL` itself from `POSTGRES_USER/PASSWORD/DB`
(host `127.0.0.1:5432`, each part percent-encoded) when `DATABASE_URL` is
unset, so the manifest needs no `$(VAR)` expansion (which `podman kube play`
does not support) and `exec ... bocka reset-password` gets the same database.
Setting `DATABASE_URL` (an external database) wins. The image is distroless:
there is no shell in the app container, so use `exec ... bocka …`, the logs or
a debug sidecar (`kubectl debug`) instead.

### First-run setup order

A fresh instance has no password and anyone who opens `/setup` first sets it
(GAP-61). So:

1. Start the stack with no public route. Compose binds to `127.0.0.1`;
   Kubernetes has no Ingress yet.
2. Open `/setup` yourself: <http://127.0.0.1:3000/setup>, or
   `kubectl port-forward deploy/bocka 3000:3000`.
3. Only then add the public route (change `APP_BIND`, or apply the Ingress).
   Do the same right after a `reset-password`.

### Reverse proxy and `TRUST_PROXY`

Checklist: HTTPS with a valid certificate; `Host` header forwarded unchanged;
HSTS set at the proxy; the proxy appends the client address to
`X-Forwarded-For`.

The app itself sets the other security headers on every response
(Content-Security-Policy with a per-request script nonce, `nosniff`,
`X-Frame-Options`, `Referrer-Policy`, `Cross-Origin-Opener-Policy`,
`Permissions-Policy`; see `design/conventions.md`, "Security headers"). It does
not send `Strict-Transport-Security`: the proxy must add it, for example
`Strict-Transport-Security: max-age=31536000`. Do not let the proxy replace or
drop the app's headers.

Set `TRUST_PROXY=true` (in `.env`, or the `TRUST_PROXY` env of the app
container) only when every request reaches the app through the proxy:
compose with the port bound to `127.0.0.1` and a proxy on the same host, or
Kubernetes with the ClusterIP Service behind the Ingress. Otherwise a client
can forge `X-Forwarded-For` and bypass the login throttle. Leave it `false`
if unsure.

### Backup and restore

**From the app (Settings, the gear icon at the bottom of the left pane).**
"Download backup" saves all tasks, tags, views and events as one JSON file
(`bocka-backup-YYYY-MM-DD.json`; the format is versioned and stable, see
`design/backup-format.md`). It never contains the password hash, sessions, push
subscriptions or the VAPID key. "Restore" takes such a file and the current password
and **replaces** all tasks, tags, views and events with the file's content (up to
8 MiB); the password, sessions, notification subscriptions and the time zone stay.
It is all or nothing: a file that fails validation changes nothing. Download a backup
first: the replaced data is not kept (GAP-81). The file is not encrypted (GAP-80), so
keep it private. Reminders whose time has passed are not sent after a restore.

**With `pg_dump`** (still available; it also covers the password hash and sessions):

```bash
# compose
podman compose exec db sh -c 'pg_dump --clean --if-exists -U "$POSTGRES_USER" "$POSTGRES_DB"' > backup.sql
# Kubernetes
kubectl exec deploy/bocka -c postgres -- sh -c 'pg_dump --clean --if-exists -U "$POSTGRES_USER" "$POSTGRES_DB"' > backup.sql
```

The dump drops and recreates the tables (`--clean --if-exists`), so it restores over
a running instance or an empty database. Stop the app first if you can.

```bash
podman compose exec -T db sh -c 'psql -U "$POSTGRES_USER" "$POSTGRES_DB"' < backup.sql
kubectl exec -i deploy/bocka -c postgres -- sh -c 'psql -U "$POSTGRES_USER" "$POSTGRES_DB"' < backup.sql
```

There are no automatic backups (GAP-63): schedule the dump yourself and keep
it off the host. Backups contain the password hash and all tasks.

### Upgrading

- App: rebuild the image and `compose up -d --build`, or push the new image
  and restart the Deployment. Migrations run at start.
- Postgres major version (the image is pinned to 17): dump with the old
  version, remove the volume (`compose down -v` or delete the PVC), start with
  the new image tag, restore the dump.

### Reset the password

```bash
podman compose exec app bocka reset-password
kubectl exec -it deploy/bocka -c app -- bocka reset-password
```

Then open `/setup` right away (see the setup order above).

### Testing the packaging

`scripts/smoke-deploy.sh` builds the image and checks it, the Kubernetes
manifest (with `podman kube play`) and `compose.yaml` (skipped when no
compose tool is installed) against the checks in
`user-stories/DP001-Self-Hosted-Pod.md`. It uses its own generated password,
ports 38000/38001 and resource names, and removes everything it created.

```bash
scripts/smoke-deploy.sh                       # build and test everything
scripts/smoke-deploy.sh --skip-build --only kube
```

`--skip-build` reuses `localhost/bocka:dev`, which must be built from the
current sources.

### Publishing the image

GitHub Actions (`.github/workflows/container-image.yml`, design in
`design/release.md`) builds the image for `linux/amd64`, runs
`scripts/smoke-deploy.sh` on exactly that image and only then pushes it to

- `ghcr.io/<owner>/bocka` (the repository owner, lowercased), and
- `docker.io/<DOCKERHUB_NAMESPACE>/bocka`,

with a build provenance attestation for each. Pull requests and other
branches are not built.

| Git event | Image tags |
|---|---|
| Push (merge) to `main` | `main`, `main-<7-char sha>` (release candidate) |
| Tag `vX.Y.Z` | `vX.Y.Z`, `latest` |
| Tag `vX.Y.Z-<pre>` (for example `v1.2.0-rc.1`) | `vX.Y.Z-<pre>` only |
| Any other tag | none: the run fails before building |

One-time setup in the GitHub repository settings:

1. **Environment** `release` (Settings → Environments) with the secrets
   `DOCKERHUB_USERNAME` and `DOCKERHUB_TOKEN` (a Docker Hub personal access
   token with the Read & Write scope, never the account password; a personal
   token covers every repository of the account, GAP-93).
   Limit its deployment branches and tags to `main` and `v*`; add reviewers if
   you want to approve every publish.
2. **Variable** `DOCKERHUB_NAMESPACE` (your Docker Hub user or organisation).
   Without it, or without the secrets, the run fails before pushing anything.
3. **Rulesets** (Settings → Rules): protect `main` (pull requests required, no
   force pushes, no deletion) and tags `v*` (only you may create them; block
   updates and deletion), so a release tag always points at reviewed code.
4. After the first publish, make the GHCR package public (Packages → `bocka`
   → Package settings → Change visibility).

Release a version:

```bash
git tag v1.2.3 && git push origin v1.2.3
```

Check where an image comes from:

```bash
gh attestation verify oci://ghcr.io/<owner>/bocka:v1.2.3 --owner <owner>
podman image inspect --format '{{index .Labels "org.opencontainers.image.revision"}}' ghcr.io/<owner>/bocka:v1.2.3
```

## License

Bocka is licensed under the GNU General Public License, version 3 only
(`GPL-3.0-only`); see [LICENSE](LICENSE).

## Security

Please report vulnerabilities privately as described in [SECURITY.md](SECURITY.md). Known and accepted risks are listed in [known-gaps.md](known-gaps.md).
