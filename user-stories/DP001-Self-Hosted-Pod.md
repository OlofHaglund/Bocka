# Self-Hosted Pod

## User Story
As a self-hoster I want to run the app as one pod, either with docker/podman
compose or in a Kubernetes cluster.

How it is packaged (container image, data file, TLS)
is in [deployment.md](../design/deployment.md). The owner decided that TLS is
not part of the bundle: the self-hoster puts their own reverse proxy or
Ingress in front.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### DP001-A1 Data file readable by others
- **Actor:** Another user or program on the host, or another container with the same volume.
- **Target asset:** All data, the password hash, sessions.
- **Goal:** Read or change the data without logging in.
- **Abuse path:** 1) Find the volume of the app. 2) Copy or change the file in it.
- **Impact:** H. **Likelihood:** L.

### DP001-A2 Secrets in the image, the repository or the manifest
- **Actor:** Anyone who reads the repository, the image, `docker inspect`, the compose file or the manifest.
- **Target asset:** The password and the data of an instance.
- **Goal:** Learn a secret, or get in with a default one.
- **Abuse path:** 1) A password, `.env` or data file is baked into the image, an image layer or a committed file. 2) Use it on running instances.
- **Impact:** H. **Likelihood:** L.

### DP001-A3 Plain HTTP exposed to the internet
- **Actor:** Network attacker (public Wi-Fi, ISP, a hop between proxy and client).
- **Target asset:** The password and the session cookie.
- **Goal:** Read credentials in transit.
- **Abuse path:** 1) The self-hoster publishes port 3000 directly on a public interface without TLS. 2) Login does not work (the cookie is `Secure`), so they look for a way to make it work, such as disabling `Secure`. 3) The password crosses the network in clear text.
- **Impact:** H. **Likelihood:** M.

### DP001-A4 Spoofed client IP through `TRUST_PROXY`
- **Actor:** Remote attacker guessing the password.
- **Target asset:** The login throttle (AU002).
- **Goal:** Get unlimited guesses by sending a new `X-Forwarded-For` value with each request.
- **Abuse path:** 1) `TRUST_PROXY=true` is set, but the app port can also be reached without passing the proxy. 2) Each request carries a new forged address, so the per-IP limit never triggers.
- **Impact:** M. **Likelihood:** M.

### DP001-A5 Container breakout or tampering through excess privileges
- **Actor:** Attacker who found a remote code execution bug in the app or a dependency.
- **Target asset:** The host or node.
- **Goal:** Escalate from the app process.
- **Abuse path:** 1) Exploit a bug in the app. 2) The container runs as root with a writable filesystem, all capabilities and a service account token. 3) Write to the image, read the token, or escape.
- **Impact:** H. **Likelihood:** L.

### DP001-A6 Data loss or corruption
- **Actor:** The self-hoster by mistake (scaling up, upgrading, deleting the stack), or a node failure.
- **Target asset:** All tasks.
- **Goal:** (Accidental) lose or corrupt the data.
- **Abuse path:** 1) The data file is not in a volume, so a pod restart loses everything. 2) Or two replicas use the same data file, or the old pod still writes while the new one starts. 3) Or `compose down -v` deletes the volume, and no backup exists.
- **Impact:** H. **Likelihood:** M.

### DP001-A7 Unpinned or tampered images
- **Actor:** Supply-chain attacker, or an upstream breaking change.
- **Target asset:** The running code.
- **Goal:** Run different code than the self-hoster tested.
- **Abuse path:** 1) The build uses an unpinned base image. 2) A new upstream tag changes behaviour or is compromised.
- **Impact:** M. **Likelihood:** L.

### DP001-A8 Instance claimed while it is being set up
- **Actor:** Scanner or opportunist.
- **Target asset:** The fresh instance (AU006-A1).
- **Goal:** Complete `/setup` before the owner.
- **Abuse path:** 1) The bundle publishes the app to the internet on first start. 2) The attacker opens `/setup` first.
- **Impact:** H. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | The data file can be read and written only by the user of the app (mode 0600), is in a volume of its own, and the app publishes no port but its own. | The smoke test checks the owner and mode of the file and the open ports. |
| A2 | There is no password to configure: the owner chooses it at `/setup`, and only its hash is stored. No secret is in the image, the repository or the manifest. | The smoke test checks the image, its history and settings, and the manifests. |
| A3 | Compose publishes the app on `127.0.0.1:3000` by default. The installation guide requires an HTTPS reverse proxy or Ingress for any other access. `Secure` stays on. | The installation guide. Login fails visibly over plain HTTP, which is the intended signal. |
| A4 | `TRUST_PROXY` defaults to `false`. It must be `true` only when the app port is reachable only through the proxy (compose: port bound to localhost; Kubernetes: a ClusterIP Service behind the Ingress). | Throttle trips are logged with the IP (AU002). |
| A5 | The app image runs as a non-root user and contains only the binary and site files. In Kubernetes: `runAsNonRoot`, `readOnlyRootFilesystem` (app), `allowPrivilegeEscalation: false`, all capabilities dropped, `seccompProfile: RuntimeDefault`, `automountServiceAccountToken: false`. Compose gets the matching `read_only`, `cap_drop`, `no-new-privileges` and `user` settings. | The smoke test checks that the app does not run as UID 0. |
| A6 | A named volume (compose) or PVC (Kubernetes) holds the data. Kubernetes uses `replicas: 1` and the `Recreate` strategy, so two processes never share the data file; the app also locks it. Without a usable `DATA_FILE` it stops instead of running without saving. Backups are the owner's own responsibility; the user guide says so and describes backup and restore. | The smoke test checks that data survives restarting the stack. |
| A7 | Base images are pinned, and Rust by `rust-toolchain.toml`. | Image digests are visible in `podman images`. `cargo audit` runs on GitHub for every change and every week, and turns red for a library with a known security problem. |
| A8 | The first-run steps: start, open `/setup` through the local port or a port forward, and only then add the public route. | Setup is logged with time and IP (AU006). |

### Validation checks (tests)
- The image builds from a clean checkout and contains no `.env`, sources or toolchain.
- Compose: `/healthz` answers 200, `/` redirects to `/setup`, and only the port of the app is published on the host.
- `podman kube play` of the Kubernetes manifest: the pod becomes ready, `/healthz` answers 200, and `/` redirects to `/setup`.
- The app process does not run as UID 0 (compose and pod).
- Data survives a restart: complete setup, create a task, restart the stack (compose `down` without `-v`, then `up`), and the password and the task still exist.
- `reset-password` works through `exec` in both setups.
