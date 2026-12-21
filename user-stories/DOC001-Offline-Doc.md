# Offline Documentation

## User Story

As a user I want to be able to reach the documentation for my version of the application. I want to be able to reach it on my local installation by going to `/doc`.

### User Story #2

As a repository maintainer I want to host the latest version of the documentation on GitHub Pages.

### Decisions
Design in [documentation.md](../design/documentation.md). Chosen by the team: `/doc` needs a login like the other pages, and the About section of the settings links to it. Owner: a button in the left pane leads there too ([Left-Pane.md](../design/Left-Pane.md)). User story #2 is already in place: GitHub Pages publishes `docs/` from `main`.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### DOC001-A1 Reading files of the server through the page name
- **Actor:** Anyone who can send requests.
- **Target asset:** Files on the server, such as the environment with the database password.
- **Goal:** Get a file that is not documentation.
- **Abuse path:** 1) Ask for `/doc/../../etc/passwd`, `/doc/%2e%2e/…`, `/doc/tasks.md`, an absolute path or a name with a NUL. 2) If the name is used as a file path, the file is returned.
- **Impact:** H. **Likelihood:** L.

### DOC001-A2 Script through the documentation or the page name
- **Actor:** A contributor who changes `docs/`; a website that links to `/doc/<script>`.
- **Target asset:** The owner's session.
- **Goal:** Run script on Bocka's own address.
- **Abuse path:** 1) Put raw HTML or a `javascript:` link in a guide page, or send the owner a link with markup in the page name. 2) The page or the "not found" page shows it as HTML.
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
- **Abuse path:** 1) A page is added to `docs/` but not to the app, or a link between pages is broken. 2) Or the browser shows a stored page from before an upgrade.
- **Impact:** M. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | The pages are built into the program; the name is only compared with a fixed list and never used as a path. Paths with dot segments are 404 before that. | Tests with hostile names. |
| A2 | Raw HTML is shown as text and only `http`, `https`, `mailto` and links within the guide become links. The page name is never repeated in an answer. The Content-Security-Policy without a nonce lets no inline script run. | Tests of the renderer and of the "not found" page; review of pull requests. |
| A3 | `/doc` and everything under it needs a login, also for `HEAD`, whose answer has the length of the page. | Test that logged out requests get no documentation. |
| A4 | Built from the `docs/` of the same commit; `private, no-store`; the version is shown on every page. | Tests that every file in `docs/` is a page and that every link inside the guide leads to an existing page and heading. |

### Validation checks (tests)
- `/doc` shows the first page, `/doc/<page>` every other page, each with the version, the list of all pages with the current one marked, and a link back to `/`.
- Every `.md` file under `docs/` is a page, and the list has no other pages.
- Every relative link in the guide leads to an existing page, and its `#heading` exists there. No page has the same heading id twice.
- Logged out, `/doc` and `/doc/tasks` lead to `/login`, before setup to `/setup`; the answer has no documentation and no version.
- Unknown names, `/doc/tasks.md`, `/doc/../settings`, encoded dot segments, and names with markup or a NUL are 404 and don't repeat the name.
- Raw HTML and `javascript:` links in a page are not rendered as HTML or links.
- The answers are `private, no-store`, have the security headers and use the theme of the cookie.
- The settings page links to `/doc` in About, and the left pane between the templates and settings icons on every page that has the pane.
