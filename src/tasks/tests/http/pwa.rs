//! Tests for the installed app (APP008, `design/pwa.md`): the manifest and its icons,
//! the `<head>` of every page, the routes open without a session and before setup,
//! the offline page, and the service worker.
//!
//! `public/sw.js` is checked by reading its source (there is no JavaScript engine
//! here), without comments and white space. The HTTP tests read the files from
//! `target/site`: build the site before running them (README.md).

use crate::auth::tests::data::add;
use crate::storage::file::Storage;
use axum::http::{Method, StatusCode, header};
use serde_json::Value;

use super::{
    Call, Reply,
    appearance::{css, strip_comments},
    login,
    pages::{attr, markup, tags},
    redirects_to, send,
};
use crate::{auth::middleware::page_redirect, theme::Theme};

/// The public files of the installed app with their content types.
const FILES: [(&str, &str); 10] = [
    ("/manifest.webmanifest", "application/manifest+json"),
    ("/icons/icon.svg", "image/svg+xml"),
    ("/icons/icon-192.png", "image/png"),
    ("/icons/icon-512.png", "image/png"),
    ("/icons/maskable-512.png", "image/png"),
    ("/icons/apple-touch-icon.png", "image/png"),
    ("/fonts/familjen-grotesk-latin.woff2", "font/woff2"),
    ("/fonts/familjen-grotesk-latin-ext.woff2", "font/woff2"),
    ("/offline.html", "text/html"),
    ("/offline.css", "text/css"),
];

/// Paths that look like an exempt file but are not.
const LOOK_ALIKES: [&str; 12] = [
    "/manifest.webmanifest/",
    "/manifest.webmanifest.bak",
    "/manifest.json",
    "/offline",
    "/offline.html/",
    "/offline.html/x",
    "/Offline.html",
    "/offline.css.map",
    "/icons",
    "/iconsx/icon.svg",
    "/x/icons/icon.svg",
    "/%69cons/icon.svg",
];

/// The bytes of `public/<path>`.
pub(super) fn public(path: &str) -> Vec<u8> {
    let file = format!("{}/public{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&file).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// The text of `public/<path>`.
fn public_text(path: &str) -> String {
    String::from_utf8(public(path)).unwrap()
}

/// Width and height of a PNG file, from its IHDR chunk.
fn png_size(path: &str) -> (u32, u32) {
    let bytes = public(path);
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "{path}");
    assert_eq!(&bytes[12..16], b"IHDR", "{path}");
    let number = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    (number(16), number(20))
}

/// The content type of a reply without its parameters.
fn media_type(reply: &Reply) -> &str {
    let value = reply.headers.get(header::CONTENT_TYPE);
    let value = value.map_or("", |v| v.to_str().unwrap());
    value.split(';').next().unwrap()
}

/// Asserts that every public file is served as itself with its type.
async fn check_files_are_served(router: &axum::Router, state: &str) {
    for (path, kind) in FILES {
        let r = send(router, Call::get(path)).await;
        let status = r.status;
        assert_eq!(
            status,
            StatusCode::OK,
            "{state} {path} (target/site built?)"
        );
        assert_eq!(media_type(&r), kind, "{state} {path}");
        assert!(r.set_cookies().is_empty(), "{state} {path}");
        assert!(
            r.body == String::from_utf8_lossy(&public(path)),
            "{state} {path}: differs from public/ (target/site out of date?)"
        );
    }
}

// ---------------------------------------------------------------------------
// Manifest and icons
// ---------------------------------------------------------------------------

/// The manifest has the name, start address, scope and display mode, the 192 and 512
/// pixel icons and a maskable one, and every icon is a served file of the stated size.
#[test]
fn the_manifest_describes_the_app_and_its_icons_exist() {
    let manifest: Value = serde_json::from_slice(&public("/manifest.webmanifest")).unwrap();
    for (key, want) in [
        ("id", "/"),
        ("name", "Bocka"),
        ("short_name", "Bocka"),
        ("start_url", "/"),
        ("scope", "/"),
        ("display", "standalone"),
    ] {
        assert_eq!(manifest[key], want, "{key}");
    }
    let mut seen = Vec::new();
    for icon in manifest["icons"].as_array().unwrap() {
        let text = |key: &str| icon[key].as_str().unwrap();
        let (src, sizes, kind) = (text("src"), text("sizes"), text("type"));
        assert!(FILES.contains(&(src, kind)), "{src} {kind}");
        if kind == "image/png" {
            let (width, height) = png_size(src);
            assert_eq!(sizes, format!("{width}x{height}"), "{src}");
        } else {
            assert_eq!(sizes, "any", "{src}");
            assert!(public_text(src).starts_with("<svg"), "{src}");
        }
        seen.push((sizes, text("purpose")));
    }
    for want in [
        ("192x192", "any"),
        ("512x512", "any"),
        ("512x512", "maskable"),
    ] {
        assert!(seen.contains(&want), "{want:?} in {seen:?}");
    }
    assert_eq!(png_size("/icons/apple-touch-icon.png"), (180, 180));
}

// ---------------------------------------------------------------------------
// Head of the pages
// ---------------------------------------------------------------------------

/// The value of `--bg` in the first block of `css` after `selector`.
fn background(css: &str, selector: &str) -> String {
    let start = css.find(selector).unwrap_or_else(|| panic!("{selector}"));
    let block = css[start..].split('}').next().unwrap();
    let value = block.split("--bg:").nth(1).unwrap();
    value.split(';').next().unwrap().trim().to_owned()
}

/// The bar colours are `--bg` of the theme shown, in every block of the stylesheet;
/// the offline page has the same backgrounds.
#[test]
fn the_bar_colours_are_the_page_backgrounds() {
    let css = strip_comments(&css());
    let light = background(&css, ":root {");
    let dark = background(&css, ":root[data-theme=\"dark\"] {");
    assert_ne!(light, dark);
    assert_eq!(background(&css, ":root:not([data-theme=\"light\"])"), dark);
    let (light, dark) = (light.as_str(), dark.as_str());
    assert_eq!(Theme::System.bar_colours(), (light, dark));
    assert_eq!(Theme::Light.bar_colours(), (light, light));
    assert_eq!(Theme::Dark.bar_colours(), (dark, dark));

    let offline = strip_comments(&public_text("/offline.css"));
    assert_eq!(background(&offline, ":root {"), light);
    let media = offline.find("prefers-color-scheme: dark").unwrap();
    assert_eq!(background(&offline[media..], ":root {"), dark);
}

/// Asserts the manifest link, the icon links and the two `theme-color` tags.
fn check_head(label: &str, body: &str, theme: Theme) {
    let html = markup(body);
    let head = html.split("</head>").next().unwrap();
    let tags = tags(head);
    let links = |rel: &str| -> Vec<&str> {
        tags.iter()
            .filter(|t| t.starts_with("link") && attr(t, "rel") == Some(rel))
            .map(|t| attr(t, "href").unwrap())
            .collect()
    };
    assert_eq!(links("manifest"), ["/manifest.webmanifest"], "{label}");
    assert_eq!(links("icon"), ["/icons/icon.svg"], "{label}");
    let touch = links("apple-touch-icon");
    assert_eq!(touch, ["/icons/apple-touch-icon.png"], "{label}");
    let bars: Vec<_> = tags
        .iter()
        .filter(|t| attr(t, "name") == Some("theme-color"))
        .map(|t| (attr(t, "media").unwrap(), attr(t, "content").unwrap()))
        .collect();
    let (light, dark) = theme.bar_colours();
    let want = [
        ("(prefers-color-scheme: light)", light),
        ("(prefers-color-scheme: dark)", dark),
    ];
    assert_eq!(bars, want, "{label}");
}

/// Every page links the manifest and icons and has the bar colours of the chosen theme;
/// a hostile cookie gives the system colours. A1: the pages stay `private, no-store`.
#[tokio::test]
async fn every_page_has_the_app_links_and_the_bar_colours() {
    let storage = Storage::in_memory();
    let router = super::app(&storage);
    let cookies = [
        (None, Theme::System),
        (Some("theme=system"), Theme::System),
        (Some("theme=light"), Theme::Light),
        (Some("theme=dark"), Theme::Dark),
        (Some("theme=#ff0000"), Theme::System),
        (
            Some("theme=dark\"><script>alert(1)</script>"),
            Theme::System,
        ),
    ];
    let mut token = None;
    for path in ["/setup", "/login", "/", "/settings"] {
        if path == "/login" {
            token = Some(login(&storage).await);
        }
        for (cookie, theme) in cookies {
            let mut call = Call::get(path);
            if let Some(token) = token.as_deref().filter(|_| path != "/login") {
                call = call.session(token);
            }
            if let Some(cookie) = cookie {
                call = call.cookie(cookie);
            }
            let label = format!("{path} {cookie:?}");
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::OK, "{label}");
            let cache = &r.headers[header::CACHE_CONTROL];
            assert_eq!(cache, "private, no-store", "{label}");
            check_head(&label, &r.body, theme);
            assert!(!r.body.contains("#ff0000"), "{label}");
            assert!(!r.body.contains("<script>alert(1)"), "{label}");
        }
    }
}

// ---------------------------------------------------------------------------
// Public files and the setup redirect (A4)
// ---------------------------------------------------------------------------

/// A4: the route table exempts exactly the public files; look-alikes go to `/setup`.
#[test]
fn only_the_exact_files_are_exempt_from_the_setup_redirect() {
    let get = |path, set_up| page_redirect(&Method::GET, path, set_up, false);
    for (path, _) in FILES {
        assert_eq!(get(path, false), None, "{path}");
        assert_eq!(get(path, true), None, "{path}");
    }
    for path in LOOK_ALIKES {
        assert_eq!(get(path, false), Some("/setup"), "{path}");
    }
}

/// A4: the files are served without a session, before and after setup, always with the
/// fixed content of `public/`; look-alikes redirect to `/setup`.
#[tokio::test]
async fn the_files_are_public_and_look_alikes_redirect() {
    let storage = Storage::in_memory();
    let router = super::app(&storage);
    check_files_are_served(&router, "before setup").await;
    for path in LOOK_ALIKES {
        let r = send(&router, Call::get(path)).await;
        assert!(redirects_to(&r, "/setup"), "{path}: {}", r.status);
    }
    login(&storage).await;
    check_files_are_served(&router, "after setup").await;
}

/// A4: the exempt `/icons/` prefix leads to no page for unknown names, and dot segments
/// reach no task text and no file outside the site.
#[tokio::test]
async fn the_icons_prefix_reaches_no_page_data_or_other_file() {
    let storage = Storage::in_memory();
    let router = super::app(&storage);
    for set_up in [false, true] {
        if set_up {
            login(&storage).await;
            add(&storage, "TOPSECRET-TITLE", None, None).await;
        }
        for path in [
            "/icons/nothing.png",
            "/icons/settings",
            "/icons/..%2fsettings",
        ] {
            let r = send(&router, Call::get(path)).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND, "{path} {set_up}");
            assert!(r.body.contains("Page not found."), "{path} {set_up}");
            assert!(!r.body.contains("<form"), "{path} {set_up}");
        }
        for path in [
            "/icons/../",
            "/icons/../?view=all",
            "/icons/../settings",
            "/icons/../../../Cargo.toml",
            "/icons/%2e%2e/%2e%2e/%2e%2e/Cargo.toml",
        ] {
            let r = send(&router, Call::get(path)).await;
            assert_ne!(r.status, StatusCode::OK, "{path} {set_up}");
            for text in ["TOPSECRET", "[dependencies]"] {
                assert!(!r.body.contains(text), "{path} {set_up} {text}");
            }
        }
    }
}

/// A4: dot segments after the exempt prefix do not lead to a page.
#[tokio::test]
async fn dot_segments_after_icons_lead_to_no_page() {
    let storage = Storage::in_memory();
    let router = super::app(&storage);
    for set_up in [false, true] {
        if set_up {
            login(&storage).await;
        }
        for path in [
            "/icons/../",
            "/icons/../settings",
            "/icons/%2e%2e/settings",
            "/icons/../login",
            "/icons/../setup",
        ] {
            let r = send(&router, Call::get(path)).await;
            assert!(!r.body.contains("<form"), "{path} {set_up}: {}", r.status);
        }
    }
}

// ---------------------------------------------------------------------------
// Offline page
// ---------------------------------------------------------------------------

/// The offline page works under the security policy (no script, no inline style, nothing
/// from another origin) and loads only its stylesheet, the one file stored with it.
#[test]
fn the_offline_page_needs_nothing_but_its_stylesheet() {
    let html = public_text("/offline.html");
    let css = public_text("/offline.css");
    assert!(html.contains("You are offline") && html.contains("Try again"));
    let lower = html.to_ascii_lowercase();
    for tag in tags(&lower) {
        for name in ["script", "style", "iframe", "img", "form", "base", "object"] {
            assert!(!tag.starts_with(name), "{tag}");
        }
        // Inline styles and event handlers.
        assert!(!tag.contains(" style=") && !tag.contains(" on"), "{tag}");
        for name in ["href", "src"] {
            let Some(link) = attr(tag, name) else {
                continue;
            };
            assert!(["", "/offline.css"].contains(&link), "{tag}");
        }
    }
    assert_eq!(lower.matches("/offline.css").count(), 1);
    for text in [&lower, &css.to_ascii_lowercase()] {
        for outside in ["://", "\"//", "javascript:", "url(", "@import"] {
            assert!(!text.contains(outside), "{outside}");
        }
    }
}

// ---------------------------------------------------------------------------
// Service worker
// ---------------------------------------------------------------------------

/// The source of the worker `public/<file>` without comment lines and white space, so that
/// its formatting does not matter.
pub(super) fn worker(file: &str) -> String {
    public_text(file)
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(str::chars)
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// The part of the worker from `start` up to the next event listener or function.
pub(super) fn part<'a>(code: &'a str, start: &str) -> &'a str {
    let at = code.find(start).unwrap_or_else(|| panic!("no {start}"));
    let rest = &code[at + start.len()..];
    let end = [
        "self.addEventListener(",
        "functionstoredName(",
        "asyncfunctionanswer(",
    ]
    .iter()
    .filter_map(|next| rest.find(next))
    .min();
    &rest[..end.unwrap_or(rest.len())]
}

/// Asserts that the texts occur in `code` in this order.
pub(super) fn in_order(code: &str, texts: &[&str]) {
    let mut rest = code;
    for text in texts {
        let at = rest
            .find(text)
            .unwrap_or_else(|| panic!("no {text} (in this order) in {code}"));
        rest = &rest[at + text.len()..];
    }
}

/// A1, A2: the worker of a server stores, answers and deletes nothing itself: all of that is in
/// `sw-local.js`, which it includes and which [`super::pwa_local`] checks.
#[test]
fn the_worker_leaves_the_files_to_the_other_one() {
    let code = worker("/sw.js");
    assert_eq!(code.matches("importScripts(").count(), 1);
    assert!(code.starts_with("'usestrict';importScripts('/sw-local.js');"));
    let listeners = code.split("self.addEventListener('").skip(1);
    let listeners: Vec<&str> = listeners
        .map(|rest| rest.split('\'').next().unwrap())
        .collect();
    assert_eq!(listeners, ["push", "notificationclick"]);
    for other in [
        "caches",
        "cache.",
        "fetch",
        "respondWith",
        "indexedDB",
        "localStorage",
        "navigator.storage",
    ] {
        assert!(!code.contains(other), "{other}");
    }
}

/// A3: the path the workers leave alone is the one where the server answers with the backup.
/// The settings page makes its file in the browser and has no link to it.
#[tokio::test]
async fn the_excluded_path_is_the_backup_download() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = super::app(&storage);
    let page = send(&router, Call::get("/settings").session(&token)).await;
    let html = markup(&page.body);
    let is_download = |tag: &&str| tag.starts_with("a ") && tag.contains(" download");
    assert_eq!(tags(&html).iter().filter(|tag| is_download(tag)).count(), 0);
    let rule = "if(url.pathname==='/settings/backup.json')returnnull;";
    assert!(worker("/sw-local.js").contains(rule));
    let backup = send(&router, Call::get("/settings/backup.json").session(&token)).await;
    assert_eq!(backup.status, StatusCode::OK);
    assert_eq!(media_type(&backup), "application/json");
}

/// A2: `/sw.js` and the offline files are revalidated on every use (`no-cache`), so an
/// upgrade reaches the installed app.
#[tokio::test]
async fn the_worker_is_served_with_no_cache() {
    let storage = Storage::in_memory();
    let router = super::app(&storage);
    for path in ["/sw.js", "/sw-local.js", "/offline.html", "/offline.css"] {
        let r = send(&router, Call::get(path)).await;
        assert_eq!(r.status, StatusCode::OK, "{path} (target/site built?)");
        assert_eq!(r.headers[header::CACHE_CONTROL], "no-cache", "{path}");
    }
}
