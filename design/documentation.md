# Documentation

The user guide in `docs/` is published in two places (DOC001):

| Where | Version |
|---|---|
| `/doc` on every installation | The version that is running |
| [bocka.olofhaglund.name](https://bocka.olofhaglund.name/) | The newest on `main`: GitHub Pages builds `docs/` with Jekyll (`docs/_config.yml`, theme just-the-docs) |

Both use the same Markdown files. The rest of this page is about `/doc`, and was chosen by the team.

## Pages

- `src/docs.rs` builds the files into the program with `include_str!`. No file is read while the server runs, and the image needs nothing extra.
- `PAGES` is the fixed list of pages, in the order of the menu. The order is the one of the public site (owner): by `nav_order`, numbers before words, then by title, with the pages of a `parent` under it. **A new file in `docs/` needs a line there**; a test fails without it.
- `docs/bocka.md` is `/doc`, `docs/tasks.md` is `/doc/tasks`, `docs/installation/index.md` is `/doc/installation` and `docs/installation/docker.md` is `/doc/installation/docker`. A slash at the end is ignored. Anything else is a 404 page with the menu, which does not repeat the name.
- The title comes from the front matter (`title:`). The app does not read the other fields; the order of `PAGES` has to follow them.

## Rendering

- The server turns the Markdown into HTML once and keeps it. The pages are plain HTML without scripts, so they work before the WebAssembly is loaded, or without it. They are not Leptos pages, so links to them need `rel="external"`.
- Raw HTML in the Markdown is shown as text. Jekyll features (`{% %}`, `{: }`) don't work here, so don't use them in `docs/`.
- Links between pages are written as relative file links (`../settings.md#backup-and-restore`), which work on GitHub and in Jekyll, and are changed to `/doc/…`. Headings get the same ids as in Jekyll: lowercase, only letters, digits, `-` and `_`, with `-` for spaces.
- `http`, `https` and `mailto` links are kept. Any other link becomes plain text.

## Access

- `/doc` needs a login, like the other pages: it shows the version, which is not shown to others ([settings.md](settings.md) "About"). Someone who can't log in has the public site.
- The answers are `private, no-store`, so an upgrade never shows an old page.
- The way there is the book icon at the bottom of the left pane, between templates and settings (owner, [Left-Pane.md](Left-Pane.md)), named "Documentation", and the link "Documentation for this version" under About in the settings.
- "Offline" means without the internet, not without the server: the installed app stores no pages ([pwa.md](pwa.md)).

## Later

After 0.4.0, `/doc` is to be built with Jekyll and Just the Docs too (owner, 2026-12-21), so both places have one engine.
