# Offline Documentation

## User Story

As a user I want to be able to reach the documentation for my version of the application. I want to be able to reach it on my local installation by going to `/doc`.

### User Story #2

As a repository maintainer I want to host the latest version of the documentation on GitHub Pages.

### Decisions
Design in [documentation.md](../design/documentation.md). Chosen by the team: `/doc` needs a login like the other pages, and the About section of the settings links to it. Owner: a button in the left pane leads there too ([Left-Pane.md](../design/Left-Pane.md)). User story #2 is already in place: GitHub Pages publishes `docs/` from `main`. Owner (2026-12-22): `/doc` is built with Jekyll and Just the Docs like the public site; GitHub Pages stays as it is.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### DOC001-A1 Reading files of the server through the page name
- **Actor:** Anyone who can send requests.
- **Target asset:** Files on the server, such as the environment with the database password.
- **Goal:** Get a file that is not documentation.
- **Abuse path:** 1) Ask for `/doc/../../etc/passwd`, `/doc/%2e%2e/…`, `/doc/../Cargo.toml`, an absolute path, a name with a NUL or a link that leads out of the folder. 2) If the name leads out of the guide's folder, the file is returned.
- **Impact:** H. **Likelihood:** L.

### DOC001-A2 Script through the documentation or the page name
- **Actor:** A contributor who changes `docs/`; a website that links to `/doc/<script>`.
- **Target asset:** The owner's session.
- **Goal:** Run script on Bocka's own address.
- **Abuse path:** 1) Put a `<script>`, an event handler or a `javascript:` link in a guide page (Jekyll keeps raw HTML), or send the owner a link with markup in the page name. 2) The page or the "not found" page runs it.
- **Impact:** H. **Likelihood:** L.

### DOC001-A3 The documentation tells which version is running
- **Actor:** Someone on the internet without the password.
- **Target asset:** The instance.
- **Goal:** Find out that an old version with a known hole is running (as APP009-A1).
- **Abuse path:** 1) Open `/doc` without logging in. 2) Read the version, or compare the text with the releases.
- **Impact:** M. **Likelihood:** L.

### DOC001-A4 Documentation for another version
- **Actor:** The app or the maintainer (mistake).
- **Target asset:** The owner's data.
- **Goal:** (Accidental) the owner follows instructions that don't fit the version, for example for restoring a backup.
- **Abuse path:** 1) The image is built without the guide, or with a guide of other files. 2) Or the browser shows a stored page from before an upgrade.
- **Impact:** M. **Likelihood:** M.

### DOC001-A5 A gem of the guide's build is changed or has a hole
- **Actor:** Someone who takes over a gem on rubygems.org, or its maintainer.
- **Target asset:** The image, and through the guide's script the owner's session.
- **Goal:** Get code into the image build or a script into the guide.
- **Abuse path:** 1) Publish a new version of Jekyll, the theme or one of their dependencies with harmful code. 2) The next image build installs it.
- **Impact:** H. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Only the guide's folder is served, by a file service that refuses `..`; paths with dot segments are 404 before that in the session layer. | Tests with hostile names and a file next to the folder. |
| A2 | The guide's Content-Security-Policy lets no inline script, event handler or `javascript:` link run, only the guide's own script files; inline styles only. The 404 is a fixed text. | Tests of the policy and the 404; review of pull requests to `docs/`. |
| A3 | `/doc` and everything under it needs a login, also for `HEAD`, whose answer has the length of the page. | Test that logged out requests get no documentation. |
| A4 | Built from the `docs/` of the same commit in the image build, which fails when the guide can't be built; `private, no-store`; the version is in the footer of every page. | The smoke test of the image opens the guide and checks its version; a check that every file in `docs/` is in the build. |
| A5 | Every gem is pinned with its checksum in `doc-build/Gemfile.lock` and installed frozen; Ruby is only in the build stage, not in the image. | Dependabot update pull requests with their changelogs; review of every change of the lock file. |

### Validation checks (tests)
- `/doc` leads to `/doc/`, the first page; every page of the guide, `/doc/installation/` and the search data answer 200 from a built guide, each page with "Documentation for Bocka version" and the version, and a link back to `/`.
- Every `.md` file under `docs/` has its page in the build; the image has the guide with the version of the image (smoke test).
- Logged out, `/doc`, `/doc/tasks.html` and `HEAD` on them lead to `/login`, before setup to `/setup`; the answer has no documentation and no version.
- Unknown names, `/doc/tasks.md`, a file next to the guide's folder, names with markup, a NUL, bytes that aren't text or more than the file system allows, and other methods than GET and HEAD are 404 with the fixed text, which doesn't repeat the name. Without a built guide every name is that 404. Dot segments (`/doc/../Cargo.toml`, encoded or not) are an empty 404 from the session layer.
- The answers are `private, no-store` and have the guide's policy: no `'unsafe-inline'` for scripts, `'unsafe-inline'` for styles, the other security headers as on every answer. The policy of the app's own pages is unchanged.
- The left pane and the settings link to `/doc` with `rel="external"`; in a browser the guide opens, its search finds a word, and "Back to Bocka" leads home.
