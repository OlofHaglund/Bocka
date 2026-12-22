# Documentation

The user guide in `docs/` is published in two places (DOC001):

| Where | Version | Built by |
|---|---|---|
| `/doc` on every installation | The version that is running | Jekyll 4 and Just the Docs 0.12.0 from `doc-build/Gemfile.lock`, in the image build |
| [bocka.olofhaglund.name](https://bocka.olofhaglund.name/) | The newest on `main` | GitHub Pages itself, from `docs/_config.yml` (Jekyll 3.10, the same theme as a remote theme) |

Both use the same Markdown files and the same theme, so they look the same, have the same menu and search (owner, 2026-12-22: Jekyll for `/doc`, GitHub Pages unchanged). Small differences between the two Jekyll versions are accepted. The rest was chosen by the team.

## Building

- `doc-build/build.sh SRC OUT` builds `SRC/docs` into `OUT` with the locked gems: `docs/_config.yml` first, then `doc-build/_config.yml`, which only changes what the app needs. It sets `baseurl: /doc`, the local theme instead of the remote one, the plugins GitHub Pages adds by itself (relative links, the default layout), and "Back to Bocka" next to "Bocka on GitHub". It leaves out `CNAME`. The footer of every page says "Documentation for Bocka version X", from `Cargo.toml`.
- The image builds it in a stage of its own (`ruby:3.4-bookworm`) into `/app/site/doc`. Nothing of Ruby is in the image.
- Locally `scripts/docs.sh` runs the same script in a Ruby container and writes `public/doc` (git-ignored). `cargo leptos build` and `watch` copy it to `target/site/doc`. Without it `/doc` answers 404, and so does every page of it.
- Links between pages are relative file links (`../settings.md#backup-and-restore`), which work on GitHub, on Pages and here.
- `Gemfile.lock` has the checksum of every gem. Dependabot proposes updates (`bundler`, `/doc-build`).

## Serving

- `src/docs.rs` serves `<site root>/doc` with `tower_http`'s `ServeDir`: `/doc` leads to `/doc/`, a folder to its `index.html`. A name that isn't a file is one fixed 404 text that doesn't repeat it.
- The guide's own Content-Security-Policy is the app's, except `style-src 'self' 'unsafe-inline'`: Just the Docs marks the current page in the menu with a `<style>` in each page. Scripts are only the guide's own files (`just-the-docs.js`, `lunr.min.js`); the search reads `/doc/assets/js/search-data.json`.
- The guide follows the theme's light colours, not the app's theme.

## Access

- `/doc` needs a login, like the other pages: it shows the version, which is not shown to others ([settings.md](settings.md) "About"). Someone who can't log in has the public site. `HEAD` needs it too.
- The answers are `private, no-store`, so an upgrade never shows an old page.
- The way there is the book icon at the bottom of the left pane, between templates and settings (owner, [Left-Pane.md](Left-Pane.md)), named "Documentation", and the link "Documentation for this version" under About in the settings. The guide is not a page of the client-side router, so links to it need `rel="external"`.
- "Offline" means without the internet, not without the server: the installed app stores no pages ([pwa.md](pwa.md)).
- Just the Docs 0.12.0 throws an error in the console after a search, when the focus leaves the result list for nothing (`updateSearchFocus` in `just-the-docs.js`). The search works; the browser test reports it as a known bug until a new version of the theme fixes it.
