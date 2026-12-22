# Deployment

How the app is packaged for self-hosting (DP001). One pod holds two
containers: the app and its own Postgres. The same layout is used with
compose and with Kubernetes.

## Files

| Path | Purpose |
|---|---|
| `Containerfile` | Multi-stage build of the app image (also used by docker as `-f Containerfile`). |
| `.containerignore` / `.dockerignore` | Keep `.env`, `target/` and `.git` out of the build context. |
| `compose.yaml` | Docker/podman compose: `app` and `db` services. |
| `deploy/kubernetes/bocka.yaml` | Kubernetes: PVC, Deployment (one pod, two containers) and Service. Also runs with `podman kube play`. |
| `deploy/kubernetes/secret.example.yaml` | Template for the Secret with the database password (never committed with real values). |
| `deploy/kubernetes/ingress.example.yaml` | Example Ingress with TLS (cert-manager annotation commented). |

## Image

- Build stage: the Rust toolchain from `rust-toolchain.toml` (with the `wasm32-unknown-unknown` target) and `cargo-leptos`, then `cargo leptos build --release`.
- Guide stage: `ruby:3.4-bookworm` builds `docs/` with Jekyll into `/app/site/doc` ([documentation.md](documentation.md)); nothing of Ruby reaches the image.
- Runtime stage: distroless (`gcr.io/distroless/cc-debian12`, PB001): glibc, CA certificates and nothing else, no shell and no package manager. The server binary is at `/usr/local/bin/bocka` and the site at `/app/site`. It runs as a non-root user (`USER 10001:10001`, numeric; the base has no such passwd entry, which the app does not need). No secrets.
- Environment: `LEPTOS_SITE_ROOT=/app/site`, `LEPTOS_SITE_ADDR=0.0.0.0:3000`. Migrations run at start (as today). `CMD`/`ENTRYPOINT` in exec form (no shell).
- The same binary provides `bocka reset-password` (AU008), run through `exec`.
- `DATABASE_URL`: when it is unset, the app builds it itself (`src/config.rs`) from `POSTGRES_USER`, `POSTGRES_PASSWORD` and `POSTGRES_DB` with host `127.0.0.1:5432`, each part percent-encoded. This replaces the former `sh` wrapper. Kubernetes `$(VAR)` expansion is not used, because `podman kube play` does not support it, and `exec` sessions (`reset-password`) get the same variables from the container, so they work too. Setting `DATABASE_URL` directly (for an external database) wins.
- Labels: OCI `org.opencontainers.image.*` (source, revision, version, created, title), set by the release workflow; `licenses=GPL-3.0-only` comes from the `Containerfile` (`design/release.md`); local builds may leave them unset.
- The base images (`rust:1-bookworm`, `distroless/cc-debian12`) are not pinned by digest, so building the same tag again can give other base layers. Accepted; pin them and let Dependabot (`docker`) update them if builds must be reproducible.
- Debugging: there is no shell in the container. Use `podman exec <ctr> bocka …`, the logs, or a debug sidecar (`kubectl debug`).
- The server stops gracefully on SIGTERM (it runs as PID 1, which has no default handler), so a stop or rollout does not wait for SIGKILL.

## Database in the pod

- Image `docker.io/library/postgres:17-alpine`, the same as `scripts/db.sh`.
- Postgres listens on `localhost` only. In Kubernetes the containers share the pod's network namespace. In compose the app joins the database's network namespace (`network_mode: service:db`), so `127.0.0.1:5432` works the same way and no network port is opened for the database.
- The data directory is a named volume (compose) or a PVC (Kubernetes, `ReadWriteOnce`, 1 Gi by default).
- The app waits for the database: compose uses `depends_on` with a `pg_isready` health check. In Kubernetes the app container retries until the database accepts connections (startup probe on `/healthz`). The app exits when it can't connect, so a pod start can show a few restarts. Accepted; a native sidecar (`initContainers` with `restartPolicy: Always`) or a retry in `db::connect` would avoid them.
- `DATABASE_URL` is built from `POSTGRES_USER`, `POSTGRES_PASSWORD` and `POSTGRES_DB`, which come from `.env` (compose, `${VAR:?}` interpolation) or the Secret (Kubernetes, by the image's wrapper). The password contains letters and digits only, the same rule as `.env.example`.

## Network and TLS

- The app serves plain HTTP on port 3000. The bundle has no TLS: the self-hoster's reverse proxy or Ingress terminates it (owner decision).
- Compose publishes `127.0.0.1:3000` by default (`APP_PORT`, `APP_BIND` variables). Binding to all interfaces is an explicit choice of the self-hoster.
- Kubernetes: a `ClusterIP` Service on port 3000. The Ingress example forwards the `Host` header unchanged.
- **Rate limiting** in the proxy is optional and left to the self-hoster (owner decision): the bundle has no proxy to configure. The app itself limits failed logins (10 per IP address in 15 minutes, 100 in total per hour) and how fast tasks, tags, views and templates are created.
- `TRUST_PROXY` defaults to `false`. Set it to `true` only when every request reaches the app through the proxy.

## Outbound traffic (reminders)

- Reminders (TK006) are sent as Web Push by the app container: HTTPS (port 443) to the push services of the browsers, `fcm.googleapis.com`, `updates.push.services.mozilla.com`, `*.push.apple.com` and `*.notify.windows.com` (the only hosts the app accepts, `design/reminders.md`). A cluster with a deny-all egress policy or a firewall needs an allow rule for them, and the app needs DNS and the usual CA roots (the image has `ca-certificates`; the HTTP client also bundles the Mozilla roots).
- Nothing else leaves the pod: no mail, no telemetry. Without egress the reminders still show in the open page; failed pushes are logged with the status only.
- The VAPID key pair lives in the database (`instance`), so a backup contains the private key: protect it like the password hash. Optional `VAPID_CONTACT` environment variable (`mailto:` or `https://`), see `.env.example`.
- Browsers need HTTPS for notifications and the service worker (`/sw.js`), so the reverse proxy must serve the app over HTTPS (`localhost` is the only exception).

## Security settings

| Setting | Compose | Kubernetes |
|---|---|---|
| Non-root | `user: "10001"` (app); the Postgres image drops to `postgres` itself | `runAsNonRoot: true`, `runAsUser: 10001` (app), `70` (postgres-alpine) |
| Read-only root | `read_only: true` (app) | `readOnlyRootFilesystem: true` (app) |
| Capabilities | `cap_drop: [ALL]` (app) | `capabilities.drop: [ALL]` (both) |
| No escalation | `security_opt: [no-new-privileges:true]` | `allowPrivilegeEscalation: false`, `seccompProfile: RuntimeDefault` |
| Service account | n/a | `automountServiceAccountToken: false` |
| Scaling | one `app`, one `db` | `replicas: 1`, `strategy: Recreate` |

## Probes

- Liveness and readiness: `GET /healthz` on port 3000 (app). The database container uses `pg_isready`.
- `/healthz` is exempt from the setup redirect and reveals nothing.
- Probes and checks use `GET`: `HEAD /` answers 401 instead of the redirect.

## Operations

- Backup: the owner's own responsibility (decided by the owner); Bocka makes none by itself. The user guide says so and describes Settings → Backup (APP001). `pg_dump` through `exec` into the `db`/`postgres` container works too.
- Restore: `psql` through `exec` into an empty database.
- Upgrade Postgres major version: dump, recreate the volume with the new image, restore.
- Reset the password: `exec` into the app container, `bocka reset-password` (AU008).
