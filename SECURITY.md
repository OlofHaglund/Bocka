# Security Policy

## Status

This project is in **alpha**. It is meant to be self-hosted by one owner and
protected by one password. Run it behind an HTTPS reverse proxy, keep regular
backups (Settings → Backup), and read the
[installation guide](docs/installation/index.md) before exposing it to the
internet.

## Supported versions

| Version | Supported |
|---|---|
| Latest release | ✅ |
| Older releases | ❌ (please upgrade) |

During the alpha only the latest release receives security fixes.

## Reporting a vulnerability

**Please do not open a public issue for security problems.**

Report vulnerabilities privately through
[GitHub Security Advisories](../../security/advisories/new)
("Report a vulnerability" on the repository's Security tab)
<!-- OWNER: or add a contact address here, e.g. security@<your-domain>, and
     optionally a PGP key fingerprint. -->.

Please include:

- the version or commit you tested,
- how the instance was deployed (compose, Kubernetes, binary),
- steps to reproduce, and the impact you expect,
- whether you want to be credited, and under which name.

## What to expect

<!-- OWNER: adjust these times to what you can actually commit to. -->

- Acknowledgement within **7 days**.
- An assessment and, if confirmed, a planned fix within **30 days**.
- A coordinated disclosure: we agree on a publication date with you; the fix
  and an advisory are published together, crediting you if you wish.

## Scope

In scope: this repository's code, its container image, `compose.yaml` and the
Kubernetes manifests in `deploy/`.

Out of scope:

- issues that need a stolen session cookie or the owner's password (the app
  has one owner by design),
- the reverse proxy, TLS, and the host or cluster configuration,
- the known limits below,
- denial of service by volume: that limit belongs at the reverse proxy (the app
  itself only limits failed logins).

## Known limits

These are accepted for an app with one owner. Know them before you put an
instance on the internet.

**Logging in**

- A new instance, or one after `bocka reset-password`, belongs to whoever opens
  `/setup` first. After a reset that person also sees all existing data. Finish
  setup before the instance is public.
- There is one password and no two-factor login.
- Failed logins are limited per IP address and in total. An attacker with many
  addresses, or behind the same address as others, is only slowed down.
- The total limit (100 failed logins per hour) also means that an attacker can
  keep you from logging in on a new device for a while. Devices that are already
  logged in keep working.
- A session is not tied to a device or an address: whoever has the cookie is
  logged in. Log out all other devices under Settings if one is lost.
- Don't host anything you don't trust on a sibling subdomain: cookies and the
  `SameSite` rule don't separate it from Bocka.

**Data**

- Backup files are not encrypted, and Bocka makes none by itself. Anyone with the
  file can read all tasks.
- The text of a deleted task stays in the data file for up to 60 seconds, so that
  it can be undone, and in copies of the file made during that time.

**Tasks on the devices**

- Every device that is logged in has a readable copy of all tasks in the browser, so that it
  works without a connection. Anyone with access to the device's user account can read it,
  also after the session has expired, and so can scripts from other apps on the same address
  (scheme, host and port): give Bocka an address of its own.
- Logging out deletes the copy. A device that is logged out from elsewhere ("Log out on all
  other devices", a new password, `bocka reset-password`) deletes it the next time Bocka is
  opened there and reaches the server. A device that never connects again keeps it, and so
  does one whose session had already expired before (after 90 days without use).
- Deleting is done by the browser; traces can stay on the disk for a while.

**Without a server's data (`LOCAL_ONLY`)**

- The same goes for the tasks on the device, and there is no password at all.
- There is no copy anywhere else. Clearing the browser's data deletes the tasks.
- Whoever runs the server delivers the code that reads the tasks, so only use an instance
  you trust.

**Images and libraries**

- The container images are pinned to a major version, not to a digest, and compose
  and Kubernetes don't verify them. You can pin digests (`@sha256:`) yourself, and
  check the app image with `gh attestation verify`.
- Some library warnings from `cargo audit` are ignored because the affected code is
  not used or can't be reached. Each one has its reason in
  [`.cargo/audit.toml`](.cargo/audit.toml).

## Security design

Each feature is described as a user story with abuse cases and mitigations in
[`user-stories/`](user-stories/); shared rules are in
[`design/conventions.md`](design/conventions.md).
