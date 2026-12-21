//! The user guide of the running version at `/doc` (DOC001,
//! `design/documentation.md`).
//!
//! The Markdown files of `docs/` are built into the program and rendered to plain
//! HTML without scripts. A page name from a request is only compared with the fixed
//! list [`PAGES`]: it is never used as a file path (DOC001-A1) and never repeated in
//! an answer (DOC001-A2). The session layer requires a login and adds
//! `private, no-store`.

use std::sync::LazyLock;

use axum::{
    Router,
    extract::Path,
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use pulldown_cmark::{CowStr, Event, LinkType, Options, Parser, Tag, TagEnd, html};

use crate::{pages::markdown::allowed_href, theme::Theme};

/// One page of the guide.
pub struct Page {
    /// The file under `docs/`.
    pub file: &'static str,
    /// The name after `/doc/`; empty for the first page.
    pub name: &'static str,
    /// The file's text, front matter included.
    source: &'static str,
}

/// Builds a [`Page`] with the text of its file.
macro_rules! page {
    ($file:literal, $name:literal) => {
        Page {
            file: $file,
            name: $name,
            source: include_str!(concat!("../docs/", $file)),
        }
    };
}

/// Every page, in the order of the menu: the same as on the public site, which sorts by
/// `nav_order` (numbers, then words) and then by title. A new file in `docs/` is added here.
pub const PAGES: [Page; 12] = [
    page!("bocka.md", ""),
    page!("installation/index.md", "installation"),
    page!("installation/debian.md", "installation/debian"),
    page!("installation/docker.md", "installation/docker"),
    page!("installation/podman.md", "installation/podman"),
    page!("installation/build.md", "installation/build"),
    page!("installation/app.md", "installation/app"),
    page!("tasks.md", "tasks"),
    page!("views.md", "views"),
    page!("events.md", "events"),
    page!("templates.md", "templates"),
    page!("settings.md", "settings"),
];

/// The rendered text of every page, in the order of [`PAGES`].
static RENDERED: LazyLock<Vec<String>> = LazyLock::new(|| {
    PAGES
        .iter()
        .map(|page| render(page.file, front_matter(page.source).1))
        .collect()
});

impl Page {
    /// The address of the page: `/doc` or `/doc/<name>`.
    pub fn href(&self) -> String {
        if self.name.is_empty() {
            "/doc".to_owned()
        } else {
            format!("/doc/{}", self.name)
        }
    }

    /// The title from the front matter, or the file name without one.
    pub fn title(&self) -> &'static str {
        front_matter(self.source).0.unwrap_or(self.file)
    }
}

/// The routes, to be merged into the app router before the session layer is added.
pub fn router() -> Router {
    Router::new()
        .route("/doc", get(first_page))
        .route("/doc/", get(first_page))
        .route("/doc/{*name}", get(named_page))
}

/// `GET /doc`: the first page.
async fn first_page(headers: HeaderMap) -> Response {
    answer("", &headers)
}

/// `GET /doc/<name>`: the page with this name.
async fn named_page(Path(name): Path<String>, headers: HeaderMap) -> Response {
    answer(name.strip_suffix('/').unwrap_or(&name), &headers)
}

/// The page called `name`, or a 404 page with the menu. The colours follow the
/// `theme` cookie, as on every other page (APP007).
fn answer(name: &str, headers: &HeaderMap) -> Response {
    let cookies = headers.get_all(header::COOKIE).iter();
    let theme = Theme::from_cookies(cookies.filter_map(|value| value.to_str().ok()));
    match PAGES.iter().position(|page| page.name == name) {
        Some(at) => {
            let page = &PAGES[at];
            Html(document(page.title(), &RENDERED[at], Some(name), theme)).into_response()
        }
        None => {
            let text = "<h1>Page not found</h1>\n<p>The documentation has no such page.</p>\n";
            let html = document("Page not found", text, None, theme);
            (StatusCode::NOT_FOUND, Html(html)).into_response()
        }
    }
}

/// The HTML document around `text` (rendered HTML), with the menu, where the page
/// `current` is marked, the version and a link back to the app.
fn document(title: &str, text: &str, current: Option<&str>, theme: Theme) -> String {
    let menu: String = PAGES
        .iter()
        .map(|page| {
            let marked = if current == Some(page.name) {
                " aria-current=\"page\""
            } else {
                ""
            };
            let class = if page.name.contains('/') {
                " class=\"doc-sub-page\""
            } else {
                ""
            };
            let (href, title) = (page.href(), escape(page.title()));
            format!("<li{class}><a href=\"{href}\"{marked}>{title}</a></li>\n")
        })
        .collect();
    format!(
        r##"<!DOCTYPE html>
<html lang="en" data-theme="{theme}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} – Bocka documentation</title>
<link rel="manifest" href="/manifest.webmanifest">
<link rel="icon" type="image/svg+xml" href="/icons/icon.svg">
<link rel="stylesheet" href="/pkg/bocka.css">
</head>
<body>
<div class="doc-layout">
<nav id="doc-menu" class="doc-menu" aria-label="Documentation">
<ul class="pane-list">
{menu}</ul>
</nav>
<main>
<p class="doc-bar"><a href="/">Back to Bocka</a> <a class="doc-menu-link" href="#doc-menu">All pages</a></p>
<article class="doc-text">
{text}</article>
<p class="muted">Documentation for Bocka version {version}</p>
</main>
</div>
</body>
</html>
"##,
        theme = theme.as_str(),
        title = escape(title),
        version = env!("CARGO_PKG_VERSION"),
    )
}

/// Escapes text for use between tags.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// Splits a file into the `title` of its front matter and the Markdown after it.
fn front_matter(source: &str) -> (Option<&str>, &str) {
    let Some((head, body)) = source
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
    else {
        return (None, source);
    };
    let title = head.lines().find_map(|line| line.strip_prefix("title:"));
    (title.map(str::trim), body)
}

/// Renders the Markdown of `file` to HTML: raw HTML becomes text, headings get an
/// id, links to other files of the guide become links to their pages, and links with
/// a scheme that is not allowed become plain text.
pub fn render(file: &str, markdown: &str) -> String {
    let mut events: Vec<Event<'_>> = Vec::new();
    // Whether each open link is kept; links never nest, images can stand inside them.
    let mut kept = Vec::new();
    let mut heading = None;
    for event in Parser::new_ext(markdown, Options::ENABLE_TABLES) {
        match event {
            Event::Html(raw) | Event::InlineHtml(raw) => events.push(Event::Text(raw)),
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let href = link_target(file, link_type, &dest_url);
                kept.push(href.is_some());
                if let Some(href) = href {
                    events.push(Event::Start(Tag::Link {
                        // The address is complete, also for an email autolink.
                        link_type: LinkType::Inline,
                        dest_url: href.into(),
                        title,
                        id,
                    }));
                }
            }
            Event::End(TagEnd::Link) => {
                if kept.pop() == Some(true) {
                    events.push(Event::End(TagEnd::Link));
                }
            }
            // The guide has no pictures; one would be shown as its description.
            Event::Start(Tag::Image { .. }) | Event::End(TagEnd::Image) => {}
            Event::Start(Tag::Heading { .. }) => {
                heading = Some(events.len());
                events.push(event);
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(start) = heading.take() {
                    let slug = heading_id(&events[start + 1..]);
                    if let Event::Start(Tag::Heading { id, .. }) = &mut events[start] {
                        *id = Some(CowStr::from(slug));
                    }
                }
                events.push(event);
            }
            other => events.push(other),
        }
    }
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    out
}

/// The id of a heading with this content, the same as Jekyll's on the public site:
/// lowercase letters, digits, `_` and `-`, with `-` for a space.
fn heading_id(content: &[Event<'_>]) -> String {
    let text: String = content
        .iter()
        .filter_map(|event| match event {
            Event::Text(text) | Event::Code(text) => Some(text.as_ref()),
            _ => None,
        })
        .collect();
    text.to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || matches!(c, '-' | '_') => Some(c),
            _ => None,
        })
        .collect()
}

/// Where a link in `file` leads: a heading on the same page, another page of the
/// guide (written as a relative file link), or an allowed web or mail address.
/// `None` for anything else.
fn link_target(file: &str, link_type: LinkType, dest: &str) -> Option<String> {
    if link_type == LinkType::Email {
        return Some(format!("mailto:{dest}"));
    }
    if dest.starts_with('#') {
        return Some(dest.to_owned());
    }
    if let Some(href) = allowed_href(dest) {
        return Some(href);
    }
    let (path, heading) = match dest.split_once('#') {
        Some((path, heading)) => (path, format!("#{heading}")),
        None => (dest, String::new()),
    };
    let mut parts: Vec<&str> = file.split('/').collect();
    parts.pop();
    for part in path.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    let target = parts.join("/");
    let page = PAGES.iter().find(|page| page.file == target)?;
    Some(page.href() + &heading)
}

#[cfg(test)]
mod tests;
