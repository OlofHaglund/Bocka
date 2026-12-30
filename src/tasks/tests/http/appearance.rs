//! Tests for the theme (APP007), the settings page (APP005 to APP007) and the version
//! (APP009): the `theme` cookie to `data-theme` mapping on every page, the eight
//! sections of `/settings`, where the version is shown and where not, and the
//! stylesheet's colour tokens.

use crate::storage::file::Storage;
use axum::http::StatusCode;

use super::{
    Call, login,
    pages::{attr, markup, tags},
    send,
};
use crate::theme::Theme;

/// The cookie values that must give `system`, and what each valid value gives.
fn theme_cases() -> Vec<(String, &'static str)> {
    let mut cases: Vec<(String, &'static str)> = vec![
        ("theme=system".into(), "system"),
        ("theme=light".into(), "light"),
        ("theme=dark".into(), "dark"),
    ];
    for hostile in [
        "Dark",
        "LIGHT",
        "SYSTEM",
        "\"dark\"",
        "\"><script>alert(1)</script>",
        "dark\" onload=\"alert(1)",
        "javascript:alert(1)",
        "../../x",
        "",
        "1",
        "null",
        "%64ark",
        "dark%00",
    ] {
        cases.push((format!("theme={hostile}"), "system"));
    }
    cases.push((format!("theme={}", "a".repeat(3000)), "system"));
    cases.push((format!("theme=dark{}", "a".repeat(3000)), "system"));
    cases
}

/// The `data-theme` of the `<html>` tag of a page, and a check that nothing hostile
/// came along.
fn theme_of(html: &str) -> Option<String> {
    let html_tag = tags(html).into_iter().find(|t| t.starts_with("html"))?;
    attr(html_tag, "data-theme").map(str::to_owned)
}

/// APP007-A1: the cookie maps to one of the three fixed words on `/`, `/settings`,
/// `/login` and `/setup`, hostile values included, and no cookie text reaches the
/// markup.
#[tokio::test]
async fn the_theme_cookie_maps_to_a_fixed_word_on_every_page() {
    let storage = Storage::in_memory();
    let router = super::app(&storage);
    // `/setup` first: the instance is not set up yet.
    let mut pages: Vec<(&str, Option<String>)> = vec![("/setup", None)];
    for (cookie, want) in theme_cases() {
        let r = send(&router, Call::get("/setup").cookie(cookie.clone())).await;
        assert_eq!(r.status, StatusCode::OK, "/setup {:.30}", cookie);
        check_theme("/setup", &cookie, want, &r.body);
    }
    // No cookie.
    let r = send(&router, Call::get("/setup")).await;
    check_theme("/setup", "(none)", "system", &r.body);
    pages.clear();

    let token = login(&storage).await;
    for (path, session) in [
        ("/", Some(token.clone())),
        ("/settings", Some(token.clone())),
        ("/login", None),
    ] {
        let none = {
            let mut call = Call::get(path);
            if let Some(t) = &session {
                call = call.session(t);
            }
            send(&router, call).await
        };
        assert_eq!(none.status, StatusCode::OK, "{path}");
        check_theme(path, "(none)", "system", &none.body);
        for (cookie, want) in theme_cases() {
            let mut call = Call::get(path).cookie(cookie.clone());
            if let Some(t) = &session {
                call = call.session(t);
            }
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::OK, "{path} {:.30}", cookie);
            check_theme(path, &cookie, want, &r.body);
        }
    }
}

fn check_theme(path: &str, cookie: &str, want: &str, body: &str) {
    let html = markup(body);
    assert_eq!(
        theme_of(&html).as_deref(),
        Some(want),
        "{path} {:.40}",
        cookie
    );
    let value = cookie.strip_prefix("theme=").unwrap_or("");
    if value.contains('<') || value.contains("javascript") || value.len() > 100 {
        assert!(
            !body.contains(value),
            "{path}: the cookie text is in the page"
        );
    }
    assert!(!html.contains("<script>alert(1)"), "{path}");
}

/// APP007: a repeated `theme` cookie uses the first; other cookies do not matter;
/// the parser is exact (pure).
#[test]
fn theme_parsing_is_exact() {
    assert_eq!(Theme::parse("light"), Theme::Light);
    assert_eq!(Theme::parse("dark"), Theme::Dark);
    assert_eq!(Theme::parse("system"), Theme::System);
    for bad in ["", "Dark", "dark ", "light\n", "x", "dar", "darkk", "0"] {
        assert_eq!(Theme::parse(bad), Theme::System, "{bad:?}");
    }
    assert_eq!(Theme::parse(&"dark".repeat(1000)), Theme::System);
    assert_eq!(Theme::from_cookies(["a=b; theme=dark"]), Theme::Dark);
    assert_eq!(
        Theme::from_cookies(["theme=light", "theme=dark"]),
        Theme::Light
    );
    assert_eq!(Theme::from_cookies(["session=x"]), Theme::System);
    assert_eq!(Theme::from_cookies(["xtheme=dark"]), Theme::System);
    assert_eq!(Theme::from_cookies(Vec::<&str>::new()), Theme::System);
    assert_eq!(Theme::ALL.map(Theme::as_str), ["system", "light", "dark"]);
}

/// The h2 texts of the settings content (after `<h1>Settings</h1>`) and the markup
/// of that part.
fn settings_part(html: &str) -> &str {
    html.split("<h1>Settings</h1>").nth(1).unwrap()
}

/// APP005 to APP007, APP009, EV005, TK016: `/settings` has ten sections in order, the notifications switch
/// and the three theme radios with the current choice selected.
#[tokio::test]
async fn settings_has_ten_sections_the_switch_and_the_theme_radios() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = super::app(&storage);
    for (cookie, checked) in [
        (None, "system"),
        (Some("theme=light"), "light"),
        (Some("theme=dark"), "dark"),
        (Some("theme=\"><b>"), "system"),
    ] {
        let mut call = Call::get("/settings").session(&token);
        if let Some(c) = cookie {
            call = call.cookie(c);
        }
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::OK);
        let html = markup(&r.body);
        let part = settings_part(&html);
        // The headings of the sections have an id, those of the dialogs have none.
        let headings: Vec<&str> = part
            .split("<h2 id=")
            .skip(1)
            .take(10)
            .map(|h| h.split_once('>').unwrap().1.split("</h2>").next().unwrap())
            .collect();
        assert_eq!(
            headings,
            [
                "Where your tasks are",
                "Backup",
                "Restore",
                "Change password",
                "Notifications on this device",
                "Appearance",
                "Old events",
                "Completed tasks",
                "Log out",
                "About"
            ]
        );
        assert_eq!(part.matches("<section").count(), 10);
        // The notifications switch.
        let switch = tags(part)
            .into_iter()
            .find(|t| attr(t, "id") == Some("notifications-switch"))
            .expect("the switch");
        assert_eq!(attr(switch, "type"), Some("checkbox"), "{switch}");
        assert_eq!(attr(switch, "role"), Some("switch"), "{switch}");
        assert!(part.contains("for=\"notifications-switch\""));
        // The radios.
        let radios: Vec<&str> = tags(part)
            .into_iter()
            .filter(|t| {
                t.starts_with("input")
                    && attr(t, "type") == Some("radio")
                    && attr(t, "name") == Some("theme")
            })
            .collect();
        let values: Vec<&str> = radios.iter().map(|t| attr(t, "value").unwrap()).collect();
        assert_eq!(values, ["system", "light", "dark"]);
        assert!(radios.iter().all(|t| attr(t, "name") == Some("theme")));
        let on: Vec<&str> = radios
            .iter()
            .filter(|t| t.contains(" checked") || t.contains("checked="))
            .map(|t| attr(t, "value").unwrap())
            .collect();
        assert_eq!(on, [checked], "{cookie:?}");
        for label in ["System", "Light", "Dark"] {
            assert!(part.contains(label), "{label}");
        }
    }
    // Without a session the page is not shown.
    let r = send(&router, Call::get("/settings")).await;
    assert!(r.status.is_redirection(), "{}", r.status);
}

/// The version of the package, as a release sets it.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// True when `text` names the running version: the words "Bocka version" or the
/// version as a number of its own. `10.3.0` or `0.3.0.1` do not count as `0.3.0`, and
/// a hash or nonce has no dots, so there are no chance hits.
fn names_version(text: &str) -> bool {
    text.contains("Bocka version")
        || text.match_indices(VERSION).any(|(at, _)| {
            let before = text[..at].trim_end_matches('.');
            let after = text[at + VERSION.len()..].trim_start_matches('.');
            !before.ends_with(|c: char| c.is_ascii_digit())
                && !after.starts_with(|c: char| c.is_ascii_digit())
        })
}

/// APP009-A2: the last section of `/settings`, "About", shows the version of the
/// package, and nothing else on the page does.
#[tokio::test]
async fn the_about_section_shows_the_version_of_the_package() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let r = send(
        &super::app(&storage),
        Call::get("/settings").session(&token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let html = markup(&r.body);
    let (before, about) = html.rsplit_once("<section").unwrap();
    assert!(about.contains(">About</h2>"), "{about}");
    assert!(
        about.contains(&format!(">Bocka version {VERSION}</p>")),
        "{about}"
    );
    assert!(!names_version(before));
}

/// APP009-A1: without a login nothing tells the version: not the login and setup
/// pages, `/healthz`, an unknown address or the redirect from `/settings`. No response
/// header has it either, also not for the owner.
#[tokio::test]
async fn the_version_is_only_shown_behind_the_login() {
    let storage = Storage::in_memory();
    // The check itself works.
    for hit in [
        VERSION.to_owned(),
        format!("bocka/{VERSION}."),
        "Bocka version".into(),
    ] {
        assert!(names_version(&hit), "{hit}");
    }
    for miss in [format!("1{VERSION}"), format!("{VERSION}.1"), String::new()] {
        assert!(!names_version(&miss), "{miss}");
    }

    let router = super::app(&storage);
    let mut replies = Vec::new();
    for (path, status) in [("/setup", 200), ("/healthz", 200)] {
        replies.push((path, status, send(&router, Call::get(path)).await));
    }
    let token = login(&storage).await;
    for (path, status) in [
        ("/login", 200),
        ("/login?error=x", 200),
        ("/healthz", 200),
        ("/settings", 307),
        ("/no-such-page", 404),
        ("/pkg/no-such-file", 404),
    ] {
        replies.push((path, status, send(&router, Call::get(path)).await));
    }
    for (path, status, r) in &replies {
        assert_eq!(r.status.as_u16(), *status, "{path}");
        assert!(!names_version(&r.body), "{path}: {}", r.body);
    }
    for path in ["/", "/settings", "/settings/backup.json"] {
        let r = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        replies.push((path, 200, r));
    }
    for (path, _, r) in &replies {
        for (name, value) in &r.headers {
            let line = format!("{name}: {}", String::from_utf8_lossy(value.as_bytes()));
            assert!(!names_version(&line), "{path}: {line}");
        }
    }
}

/// The stylesheet.
pub(super) fn css() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/style/main.css")).unwrap()
}

/// The CSS without comments.
pub(super) fn strip_comments(css: &str) -> String {
    let mut out = String::new();
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = match rest[start..].find("*/") {
            Some(end) => &rest[start + end + 2..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// True when the declaration text has a colour literal: `#hex` (3, 4, 6 or 8
/// digits), `rgb(`, `rgba(`, `hsl(` or `hsla(`.
fn has_colour_literal(decl: &str) -> bool {
    let lower = decl.to_ascii_lowercase();
    if [
        "rgb(", "rgba(", "hsl(", "hsla(", "hwb(", "lab(", "lch(", "oklch(", "oklab(",
    ]
    .iter()
    .any(|f| lower.contains(f))
    {
        return true;
    }
    let bytes = lower.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'#' {
            let run = bytes[i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_hexdigit())
                .count();
            let next = bytes.get(i + 1 + run).copied().unwrap_or(b' ');
            if [3, 4, 6, 8].contains(&run)
                && !next.is_ascii_alphanumeric()
                && next != b'-'
                && next != b'_'
            {
                return true;
            }
        }
    }
    false
}

/// Every declaration outside the token blocks: (selector, declaration text).
/// A token block is a block whose selector starts with `:root`.
fn declarations_outside_tokens(css: &str) -> Vec<(String, String)> {
    let css = strip_comments(css);
    let mut stack: Vec<String> = Vec::new();
    let mut out = Vec::new();
    let mut text = String::new();
    let mut in_string = None;
    for c in css.chars() {
        if let Some(q) = in_string {
            text.push(c);
            if c == q {
                in_string = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                in_string = Some(c);
                text.push(c);
            }
            '{' => {
                stack.push(text.trim().to_owned());
                text.clear();
            }
            ';' | '}' => {
                let decl = text.trim().to_owned();
                if !decl.is_empty() && !stack.is_empty() {
                    let selector = stack.last().unwrap().clone();
                    if !selector.starts_with(":root") {
                        out.push((selector, decl));
                    }
                }
                text.clear();
                if c == '}' {
                    stack.pop();
                }
            }
            _ => text.push(c),
        }
    }
    out
}

/// APP007-A2: colour literals (`#hex`, `rgb(`, `hsl(`) appear only inside the token
/// blocks of the stylesheet.
#[test]
fn colour_literals_are_only_in_the_token_blocks() {
    let css = css();
    let outside = declarations_outside_tokens(&css);
    assert!(
        outside.len() > 50,
        "the scan sees the rules: {}",
        outside.len()
    );
    let bad: Vec<_> = outside
        .iter()
        .filter(|(_, decl)| has_colour_literal(decl))
        .collect();
    assert!(bad.is_empty(), "hard-coded colours: {bad:#?}");
    // The scan itself works: a literal inside a normal rule is found.
    assert!(
        declarations_outside_tokens("a { color: #abc; } :root { --x: #fff; }")
            .iter()
            .any(|(_, d)| has_colour_literal(d))
    );
    assert!(
        !declarations_outside_tokens(":root { --x: #fff; }")
            .iter()
            .any(|_| true)
    );
    assert!(has_colour_literal("color: rgba(0,0,0,.5)") && has_colour_literal("x: #FFF"));
    assert!(!has_colour_literal("color: var(--text)") && !has_colour_literal("x: #abcdefg"));
}

/// APP007-A2: no named colours (`white`, `black`, `red`, ...) outside the token blocks
/// either, only `var(--token)`, `transparent`, `inherit` and `currentColor`.
#[test]
fn no_named_colours_outside_the_token_blocks() {
    const NAMED: [&str; 12] = [
        "white", "black", "red", "blue", "green", "gray", "grey", "yellow", "orange", "silver",
        "navy", "purple",
    ];
    let css = css();
    let mut bad = Vec::new();
    for (selector, decl) in declarations_outside_tokens(&css) {
        let Some((prop, value)) = decl.split_once(':') else {
            continue;
        };
        let prop = prop.trim();
        if !(prop.contains("color")
            || prop == "background"
            || prop == "border"
            || prop.starts_with("border-")
            || prop == "outline"
            || prop == "box-shadow"
            || prop == "text-shadow"
            || prop == "fill"
            || prop == "stroke")
        {
            continue;
        }
        let words: Vec<String> = value
            .split(|c: char| !c.is_ascii_alphabetic() && c != '-')
            .map(str::to_ascii_lowercase)
            .collect();
        if words.iter().any(|w| NAMED.contains(&w.as_str())) {
            bad.push((selector, decl));
        }
    }
    assert!(bad.is_empty(), "named colours: {bad:#?}");
}

/// The `--name: value` pairs of the block whose selector contains `selector`.
pub(super) fn tokens_of(css: &str, selector: &str) -> Vec<(String, String)> {
    let css = strip_comments(css);
    let start = css
        .find(selector)
        .unwrap_or_else(|| panic!("no block {selector}"));
    let body_start = css[start..].find('{').unwrap() + start + 1;
    let body_end = css[body_start..].find('}').unwrap() + body_start;
    css[body_start..body_end]
        .split(';')
        .filter_map(|d| d.split_once(':'))
        .filter(|(k, _)| k.trim().starts_with("--"))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect()
}

/// APP007: the stylesheet defines the same colour tokens for the light set, the
/// system dark set (media query) and the forced dark set.
#[test]
fn the_stylesheet_defines_the_tokens_for_both_themes() {
    let css = css();
    let light = tokens_of(&css, ":root {");
    let system_dark = tokens_of(&css, ":root:not([data-theme=\"light\"])");
    let dark = tokens_of(&css, ":root[data-theme=\"dark\"]");
    assert!(css.contains("prefers-color-scheme: dark"));
    assert!(light.len() >= 10, "{light:?}");
    let names = |t: &[(String, String)]| t.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>();
    let colour_names: Vec<String> = names(&light);
    let mut a = names(&system_dark);
    let mut b = names(&dark);
    let mut l = colour_names.clone();
    for v in [&mut a, &mut b, &mut l] {
        v.sort();
    }
    assert_eq!(a, l, "system-dark tokens equal the light tokens");
    assert_eq!(b, l, "dark tokens equal the light tokens");
    assert_eq!(system_dark, dark, "both dark sets have the same values");
    assert_ne!(light, dark);
    // The media query covers the dark set only when the page is not forced light.
    assert!(css.contains(":root:not([data-theme=\"light\"])"));
    // Every `var(--x)` used refers to a defined token.
    let mut rest = css.as_str();
    while let Some(i) = rest.find("var(--") {
        let name: String = rest[i + 4..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        assert!(
            colour_names.contains(&name)
                || ["--radius", "--gap"].contains(&name.as_str())
                || css.contains(&format!("{name}:")),
            "undefined token {name}"
        );
        rest = &rest[i + 6..];
    }
}

/// The relative luminance of `#rrggbb`.
fn luminance(hex: &str) -> f64 {
    let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap();
    let lin = |c: u32| {
        let c = f64::from(c) / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(v >> 16) + 0.7152 * lin((v >> 8) & 255) + 0.0722 * lin(v & 255)
}

pub(super) fn contrast(a: &str, b: &str) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// APP007-A2: text colours have a contrast of at least 4.5:1 on the surfaces they
/// sit on, in both sets. The hover rules of the left pane use the token tested here.
#[test]
fn text_tokens_have_enough_contrast_in_both_sets() {
    let css = css();
    for selector in [".pane-list a:hover", ".left-pane .settings-icon:hover"] {
        let rule = css.split(&format!("\n{selector} {{")).nth(1);
        let rule = rule.and_then(|rest| rest.split('}').next());
        assert!(
            rule.is_some_and(|r| r.contains("background: var(--pane-hover);")),
            "{selector}: {rule:?}"
        );
    }
    for (set, selector) in [("light", ":root {"), ("dark", ":root[data-theme=\"dark\"]")] {
        let t = tokens_of(&css, selector);
        let get = |name: &str| {
            t.iter()
                .find(|(k, _)| k == name)
                .unwrap_or_else(|| panic!("{set}: no {name}"))
                .1
                .clone()
        };
        for (fg, bg) in [
            ("--text", "--bg"),
            ("--text", "--surface"),
            ("--muted", "--bg"),
            ("--muted", "--surface"),
            ("--primary", "--bg"),
            ("--primary", "--surface"),
            ("--text", "--pane-hover"),
            ("--muted", "--pane-hover"),
            ("--primary", "--pane-hover"),
            ("--on-primary", "--primary"),
            ("--on-primary", "--primary-hover"),
            ("--error", "--error-bg"),
            ("--error", "--surface"),
            ("--notice", "--notice-bg"),
            ("--notice", "--surface"),
        ] {
            let ratio = contrast(&get(fg), &get(bg));
            assert!(ratio >= 4.5, "{set}: {fg} on {bg} is {ratio:.2}:1");
        }
    }
}
