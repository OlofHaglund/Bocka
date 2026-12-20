# Release: building and publishing the image

How GitHub Actions builds and publishes the app image (PB001). The image itself
is described in [deployment.md](deployment.md) "Image".

## Files

| Path | Purpose |
|---|---|
| `.github/workflows/container-image.yml` | Run the checks, then build, smoke test and publish. |
| `.github/workflows/checks.yml` | Formatting, clippy and the test suite; for pull requests, and called by the release workflow. |
| `.github/workflows/audit.yml` | `cargo audit`: known security problems in the libraries. |
| `.github/dependabot.yml` | Weekly update pull requests for the pinned actions (`github-actions` ecosystem). |
| `scripts/image-tags.sh` | Prints the image tags for a git ref, one per line, or fails. The workflow's only place for tag logic. |
| `scripts/browser-test.py` | Browser regression test, run by hand before tagging (not in the workflow). |
| `scripts/check-workflow.sh` | Static checks of the workflows (PB001 validation checks), including `actionlint`. |

## Triggers and tags

| Event | Image tags | Registries |
|---|---|---|
| Push to `main` (a merge) | `main`, `main-<7-char sha>` | GHCR and Docker Hub |
| Push of tag `vX.Y.Z` | `vX.Y.Z`, `latest` | GHCR and Docker Hub |
| Push of tag `vX.Y.Z-<pre>` (for example `-rc.1`) | `vX.Y.Z-<pre>` only | GHCR and Docker Hub |
| Pull request | nothing (only the checks run) | none |
| Any other tag or branch | nothing (the workflow does not run, or `image-tags.sh` fails) | none |

- Tag pattern: `^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?$`, at most 64 characters. The image tag is the git tag unchanged (Docker tags allow `[A-Za-z0-9_.-]`, so the pattern fits).
- `latest` is lowercase: it is the tag a pull without a tag uses.
- `main` and `latest` move; `main-<sha>` and version tags are never pushed twice on purpose (re-running a tag's run pushes the same tags again, from the same commit).

## Image names

- GHCR: `ghcr.io/<repository owner, lowercased>/bocka`, logged in with the run's `GITHUB_TOKEN`. A new GHCR package is private; the owner makes it public once (package settings).
- Docker Hub: `docker.io/<DOCKERHUB_NAMESPACE>/bocka`. `DOCKERHUB_NAMESPACE` is a repository (or environment) variable; `DOCKERHUB_USERNAME` and `DOCKERHUB_TOKEN` are secrets of the `release` environment. The token is a Docker Hub personal access token with the Read & Write scope. A personal token covers all repositories of the account; only an organisation access token can be limited to one repository, so a leaked token can also change the owner's other repositories. Accepted; use an organisation token if the account holds other images.
- If the Docker Hub variable or secrets are missing, the publish job fails before pushing anything (no silent half-release).

## Checks

`checks.yml` has two jobs that run side by side:

- `lint`: `cargo fmt --check` and clippy for the server and the browser, where a warning is an error.
- `tests`: `cargo leptos build`, then `scripts/db.sh test`. `cargo-leptos` is cached between runs (same version as in the `Containerfile`).

The release workflow calls it as the job `checks`, and `image` needs that job, so nothing is published when a check fails. Pull requests run it directly. It is a file of its own so that the release workflow never has a pull-request trigger: the checks run code nobody has reviewed yet, so they get no secrets, no environment and only `contents: read`. Nothing they build or cache is used in the image.

The toolchain is `stable`, so a new Rust version can bring new warnings that stop a release until they are fixed.

## Library warnings

`audit.yml` runs `cargo audit` for pull requests, on every push to `main` and every Monday, because a new warning can appear without a change here. The run turns red when a library has a known security problem, and GitHub mails the owner. It is a workflow of its own and blocks nothing: the release may be the one that fixes the problem. So don't make it a required check. It follows the rules of `checks.yml`: no secrets and only `contents: read`.

When it is red: update the library (`cargo update -p <name>`), or add the warning to `.cargo/audit.toml` with the reason why it doesn't matter here.

## Job layout

After the checks, one job, `image`, on `ubuntu-24.04`, because the image that is tested must be the image that is pushed:

1. Checkout (no credentials kept: `persist-credentials: false`).
2. `scripts/image-tags.sh "$GITHUB_REF" "$GITHUB_SHA"` → tags; fails the run for a ref that is not a release.
3. `podman build -f Containerfile` with OCI labels: `org.opencontainers.image.source` (repository URL), `.revision` (commit SHA), `.version` (first tag), `.created`, `.title=bocka`; `.licenses=GPL-3.0-only` is set in the `Containerfile`, so local builds have it too.
4. `scripts/smoke-deploy.sh --skip-build --image <local tag>`. Compose is skipped if the runner has no compose tool; image and kube checks must pass. The kube part also uses the app and then searches the logs of both containers for every password, session token, hash and task text it used (AU002-A5, AU006-A6, AU007-A5).
5. Log in to both registries (only now: no secret exists during the build).
6. `podman push` every tag to both registries; the digest of the pushed image is recorded (`--digestfile`).
7. `actions/attest-build-provenance` for both image names on that digest (`push-to-registry: true`).

Settings:

- Top-level `permissions: contents: read`. The `image` job: `contents: read`, `packages: write`, `id-token: write`, `attestations: write`.
- `environment: release` on the job (holds the Docker Hub secrets; the owner can limit it to `main` and `v*` tags and add reviewers).
- `concurrency: { group: container-image-${{ github.ref }}, cancel-in-progress: false }`.
- `timeout-minutes: 60`.
- Every `uses:` pinned to a full commit SHA with the version in a comment.
- `${{ }}` expressions only in `env:`, `with:`, `if:` and job settings, never inside `run:` scripts.

## Owner setup

These settings live on GitHub, so no check in the repository can see them. The owner confirmed on 2026-12-20 that they are in place; look at them again when the repository moves or gets a new owner.

- Create the `release` environment with `DOCKERHUB_USERNAME`, `DOCKERHUB_TOKEN`; set the `DOCKERHUB_NAMESPACE` variable.
- Rulesets: protect `main` (pull requests, no force push) and `v*` tags (only the owner may create; no deletion or update).
- After the first publish, make the GHCR package public.
- Before tagging: `scripts/browser-test.py --build` on the commit to release (needs Firefox and the dev Postgres, `scripts/db.sh up`). No line may say FAIL; a KNOWN BUG line is a decision of the maintainer.
- Before tagging: the tests that need a real device or another browser, README "Tests by hand".
- Release: `git tag v1.2.3 && git push origin v1.2.3`.
- Verify: `gh attestation verify oci://ghcr.io/<owner>/bocka:v1.2.3 --owner <owner>`.

## Details

- Attestations use `create-storage-record: false`, because the default of v4 needs a permission this workflow does not give.
- Each registry has a digest and an attestation of its own; all tags of one registry share a digest. The version label is the first tag.
