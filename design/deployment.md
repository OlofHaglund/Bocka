# Deployment

How the app is packaged for self-hosting (DP001): one container and one volume, which holds
the data file ([storage.md](storage.md)). The same with podman or docker, compose and
Kubernetes.

## Files

| Path | Purpose |
|---|---|
| `Containerfile` | Multi-stage build of the app image (also used by docker as `-f Containerfile`). |
| `.containerignore` / `.dockerignore` | Keep `.env`, `target/` and `.git` out of the build context. |
| `compose.yaml` | Docker/podman compose: one service and its volume. |
| `deploy/kubernetes/bocka.yaml` | Kubernetes: PVC, Deployment (one container) and Service. Also runs with `podman kube play`. |
| `deploy/kubernetes/ingress.example.yaml` | Example Ingress with TLS (cert-manager annotation commented). |

## Image

- Build stage: the Rust toolchain from `rust-toolchain.toml` (with the `wasm32-unknown-unknown` target) and `cargo-leptos`, then `cargo leptos build --release`.
- Guide stage: `ruby:3.4-bookworm` builds `docs/` with Jekyll into `/app/site/doc` ([documentation.md](documentation.md)); nothing of Ruby reaches the image.
- Runtime stage: distroless (`gcr.io/distroless/cc-debian12`, PB001): glibc, CA certificates and nothing else, no shell and no package manager. The server binary is at `/usr/local/bin/bocka` and the site at `/app/site`. It runs as a non-root user (`USER 10001:10001`, numeric; the base has no such passwd entry, which the app does not need). No secrets.
- Environment: `LEPTOS_SITE_ROOT=/app/site`, `LEPTOS_SITE_ADDR=0.0.0.0:3000`. `CMD`/`ENTRYPOINT` in exec form (no shell).
- The same binary provides `bocka reset-password` (AU008), run through `exec`.
- Labels: OCI `org.opencontainers.image.*` (source, revision, version, created, title), set by the release workflow; `licenses=GPL-3.0-only` comes from the `Containerfile` (`design/release.md`); local builds may leave them unset.
- The base images (`rust:1-bookworm`, `distroless/cc-debian12`) are not pinned by digest, so building the same tag again can give other base layers. Accepted; pin them and let Dependabot (`docker`) update them if builds must be reproducible.
- Debugging: there is no shell in the container. Use `podman exec <ctr> bocka …`, the logs, or a debug sidecar (`kubectl debug`).
- The server stops gracefully on SIGTERM (it runs as PID 1, which has no default handler), so a stop or rollout does not wait for SIGKILL.

## The data file

- **`DATA_FILE`** is the only required setting. The image doesn't set it: a default would put
  the data in the container, where it is lost with it, when the volume is forgotten.
- **The volume** is mounted at `/data`. The folder is in the image, owned by 10001, so that a
  new named volume gets that owner; in Kubernetes `fsGroup` does it.
- **New volume names** (`bocka-data`, in Kubernetes `bocka-file`, in compose `data`): the
  Postgres volume of version 0.4 and older is never touched, so going back is possible.
- **One server only** per file: `replicas: 1` and `Recreate`. `bocka reset-password` may run
  next to it.
- **Moving from version 0.4 and older:** by a backup from the old version, restored in the new
  one (`docs/installation/move.md`). A program that reads Postgres would keep `sqlx` for one
  use. Started with the old settings, the server stops and says how to move.
- **Accepted:** an installation that updates itself stops at that version until its owner has
  moved the data. Nothing is lost.

## Network and TLS

- The app serves plain HTTP on port 3000. The bundle has no TLS: the self-hoster's reverse proxy or Ingress terminates it (owner decision).
- Compose publishes `127.0.0.1:3000` by default (`APP_PORT`, `APP_BIND` variables). Binding to all interfaces is an explicit choice of the self-hoster.
- Kubernetes: a `ClusterIP` Service on port 3000. The Ingress example forwards the `Host` header unchanged.
- **Rate limiting** in the proxy is optional and left to the self-hoster (owner decision): the bundle has no proxy to configure. The app itself limits failed logins (10 per IP address in 15 minutes, 100 in total per hour) and how fast tasks, tags, views and templates are created.
- `TRUST_PROXY` defaults to `false`. Set it to `true` only when every request reaches the app through the proxy.

## Outbound traffic (reminders)

- Reminders (TK006) are sent as Web Push by the app container: HTTPS (port 443) to the push services of the browsers, `fcm.googleapis.com`, `updates.push.services.mozilla.com`, `*.push.apple.com` and `*.notify.windows.com` (the only hosts the app accepts, `design/reminders.md`). A cluster with a deny-all egress policy or a firewall needs an allow rule for them, and the app needs DNS and the usual CA roots (the image has `ca-certificates`; the HTTP client also bundles the Mozilla roots).
- Nothing else leaves the pod: no mail, no telemetry. Without egress the reminders still show in the open page; failed pushes are logged with the status only.
- The VAPID key pair lives in the data file, so a copy of that file contains the private key: protect it like the password hash. The backup from the settings does not have it. Optional `VAPID_CONTACT` environment variable (`mailto:` or `https://`), see `.env.example`.
- Browsers need HTTPS for notifications and the service worker (`/sw.js`), so the reverse proxy must serve the app over HTTPS (`localhost` is the only exception).

## Security settings

| Setting | Compose | Kubernetes |
|---|---|---|
| Non-root | `user: "10001"` | `runAsNonRoot: true`, `runAsUser: 10001` |
| Read-only root | `read_only: true` | `readOnlyRootFilesystem: true` |
| Capabilities | `cap_drop: [ALL]` | `capabilities.drop: [ALL]` |
| No escalation | `security_opt: [no-new-privileges:true]` | `allowPrivilegeEscalation: false`, `seccompProfile: RuntimeDefault` |
| Service account | n/a | `automountServiceAccountToken: false` |
| Scaling | one `app` | `replicas: 1`, `strategy: Recreate` |

## Probes

- Liveness and readiness: `GET /healthz` on port 3000. It is 503 when the data file can't be read.
- `/healthz` is exempt from the setup redirect and reveals nothing.
- Probes and checks use `GET`: `HEAD /` answers 401 instead of the redirect.

## Operations

- Backup: the owner's own responsibility (decided by the owner); Bocka makes none by itself.
  The user guide says so and describes Settings → Backup (APP001). A copy of the data file is
  only safe while the server is stopped.
- Reset the password: `exec` into the app container, `bocka reset-password` (AU008).
