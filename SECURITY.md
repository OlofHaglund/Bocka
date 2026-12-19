# Security Policy

## Status

This project is in **alpha**. It is meant to be self-hosted by one owner and
protected by one password. Run it behind an HTTPS reverse proxy, keep regular
backups (Settings → Backup), and read the "Self-hosting" section of the
README before exposing it to the internet.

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
- known and accepted gaps listed in [known-gaps.md](known-gaps.md) — for
  example GAP-61: a fresh instance can be claimed by whoever opens `/setup`
  first, so complete setup before making it public,
- denial of service by volume: that limit belongs at the reverse proxy (the app
  itself only limits failed logins).

## Security design

Each feature is described as a user story with abuse cases and mitigations in
[`user-stories/`](user-stories/); shared rules are in
[`design/conventions.md`](design/conventions.md); every assumption and known
gap is in [`known-gaps.md`](known-gaps.md).
