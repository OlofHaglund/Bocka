//! Rendering and stylesheet tests of the mobile layout and the date popover
//! (AS-64): the hamburger menu (VL001 "Mobile", `design/Home-Screen.md`), the
//! "+" button of the create form (TK001 "Browser behaviour",
//! `design/TK001-create-task.md` "Mobile") and the closed date popover in the
//! server HTML. Press outside, Escape and focus run only in the browser and are
//! review checks.

use axum::http::StatusCode;
use sqlx::PgPool;

use super::{
    Call,
    appearance::{css, strip_comments},
    login,
    pages::{attr, markup, tag_with, tags},
    send,
};

/// The logged-in markup of `path`.
async fn page(pool: &PgPool, path: &str) -> String {
    let token = login(pool).await;
    let reply = send(&super::app(pool), Call::get(path).session(&token)).await;
    assert_eq!(reply.status, StatusCode::OK, "{path}");
    markup(&reply.body)
}

/// The class list of a tag, split on spaces.
fn classes(tag: &str) -> Vec<&str> {
    attr(tag, "class")
        .unwrap_or("")
        .split_whitespace()
        .collect()
}

/// The text from the opening tag that contains `marker` to its matching closing
/// tag (same element name, nesting counted).
fn element<'a>(html: &'a str, marker: &str) -> &'a str {
    let at = html.find(marker).unwrap_or_else(|| panic!("no {marker}"));
    let start = html[..at].rfind('<').unwrap();
    let name: String = html[start + 1..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    let (open, close) = (format!("<{name}"), format!("</{name}>"));
    let mut depth = 0usize;
    let mut i = start;
    loop {
        let next_open = html[i..].find(&open).map(|p| p + i);
        let next_close = html[i..].find(&close).map(|p| p + i).expect("closing tag");
        match next_open {
            Some(o) if o < next_close => {
                depth += 1;
                i = o + open.len();
            }
            _ => {
                depth -= 1;
                i = next_close + close.len();
                if depth == 0 {
                    return &html[start..i];
                }
            }
        }
    }
}

/// The tags of the direct children of the element `outer` (its own markup), with
/// Leptos markers and comments skipped.
fn children(outer: &str) -> Vec<&str> {
    const VOID: [&str; 5] = ["input", "br", "img", "hr", "meta"];
    let mut depth = 0usize;
    let mut kids = Vec::new();
    for t in tags(outer) {
        if t.starts_with('!') {
            continue;
        }
        if t.starts_with('/') {
            depth -= 1;
            continue;
        }
        if depth == 1 {
            kids.push(t);
        }
        let name: String = t
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if !VOID.contains(&name.as_str()) && !t.ends_with('/') {
            depth += 1;
        }
    }
    kids
}

/// Leptos streams a `<Transition>` as its fallback in the page and the resolved
/// content in a `<template>` after `</html>` that replaces it. The two parts.
fn parts(html: &str) -> (&str, &str) {
    match html.find("<template") {
        Some(at) => (&html[..at], &html[at..]),
        None => (html, ""),
    }
}

/// The part as the browser shows it once loaded: the streamed content if it has
/// `needle`, else the page.
fn resolved<'a>(html: &'a str, needle: &str) -> &'a str {
    let (page, streamed) = parts(html);
    if streamed.contains(needle) {
        streamed
    } else {
        page
    }
}

/// Exactly one element with `id` is shown at a time: at most one in the page (the
/// fallback) and at most one in the streamed content, at least one in all.
fn unique_id(html: &str, id: &str) {
    let needle = format!("id=\"{id}\"");
    let (page, streamed) = parts(html);
    let (a, b) = (
        page.matches(&needle).count(),
        streamed.matches(&needle).count(),
    );
    assert!(
        a <= 1 && b <= 1 && a + b >= 1,
        "{id}: {a} in the page, {b} streamed"
    );
}

// ------------------------------------------------------------ hamburger menu

/// Checks the hamburger and the pane of one page's markup.
fn check_menu(path: &str, page: &str) {
    for id in ["menu-button", "menu-close", "left-pane"] {
        unique_id(page, id);
    }
    // The server HTML has no `data-js`: the stylesheet hides nothing before
    // hydration.
    let layout = tag_with(page, "class=\"home-layout\"").expect("layout");
    assert!(!layout.contains("data-js"), "{path}: {layout}");
    assert!(!page.contains("data-js"), "{path}");
    // The bar and the pane are looked up where the loaded page has them: on `/`
    // both are streamed, on `/settings` only the pane is (the bar is in the page).
    let html = resolved(page, "id=\"menu-button\"");
    let pane_html = resolved(page, "id=\"menu-close\"");
    // The button: id, class, label, the pane it controls, closed, type button.
    let button = tag_with(html, "id=\"menu-button\"").unwrap_or_else(|| panic!("{path}: {html}"));
    assert!(button.starts_with("button "), "{path}: {button}");
    assert_eq!(attr(button, "type"), Some("button"), "{path}");
    assert_eq!(attr(button, "aria-label"), Some("Menu"), "{path}");
    assert_eq!(attr(button, "aria-expanded"), Some("false"), "{path}");
    assert!(classes(button).contains(&"menu-button"), "{path}");
    let pane_id = attr(button, "aria-controls").expect("aria-controls");
    assert_eq!(pane_id, "left-pane", "{path}");
    // The element with that id is the pane: closed, with the label.
    let nav = tag_with(pane_html, &format!("id=\"{pane_id}\"")).unwrap();
    assert!(nav.starts_with("nav "), "{path}: {nav}");
    assert_eq!(
        classes(nav),
        vec!["left-pane"],
        "{path}: closed pane: {nav}"
    );
    assert_eq!(attr(nav, "aria-label"), Some("Views"), "{path}");
    assert!(
        !nav.contains(" hidden"),
        "{path}: the pane is not hidden: {nav}"
    );
    // The no-script link to the pane, with the same name.
    let link = tag_with(html, "class=\"menu-link\"").expect("no-script link");
    assert!(link.starts_with("a "), "{path}: {link}");
    assert_eq!(attr(link, "href"), Some("#left-pane"), "{path}");
    assert_eq!(attr(link, "aria-label"), Some("Menu"), "{path}");
    // Both are in the bar at the top of the right pane, button first.
    let bar = element(html, "class=\"pane-bar\"");
    let kids = children(bar);
    assert_eq!(kids.len(), 2, "{path}: {kids:?}");
    assert!(kids[0].contains("id=\"menu-button\""), "{path}: {kids:?}");
    assert!(kids[1].contains("class=\"menu-link\""), "{path}: {kids:?}");
    let task_page = element(html, "task-page");
    assert!(
        task_page.contains("class=\"pane-bar\""),
        "{path}: bar in the right pane"
    );
    assert!(
        children(task_page)[0].contains("class=\"pane-bar\""),
        "{path}: the bar is first in the right pane"
    );
    // The pane: the close button first, then the full content.
    let pane = element(pane_html, &format!("id=\"{pane_id}\""));
    let first = children(pane)[0];
    assert!(first.starts_with("button "), "{path}: {first}");
    assert_eq!(attr(first, "id"), Some("menu-close"), "{path}");
    assert_eq!(attr(first, "type"), Some("button"), "{path}");
    assert_eq!(attr(first, "aria-label"), Some("Close menu"), "{path}");
    assert!(classes(first).contains(&"menu-close"), "{path}");
    for needle in [
        "href=\"/?view=today\"",
        "href=\"/?view=tomorrow\"",
        "href=\"/?view=all\"",
        "href=\"/settings\"",
        "Create new View",
        "Create new Event",
        "Pinned Views",
    ] {
        assert!(pane.contains(needle), "{path}: the pane keeps {needle}");
    }
}

/// VL001 Mobile: `/` (every default view) has the hamburger button controlling
/// the closed left pane, the close button in the pane, all pane links, and the
/// no-script link; nothing is set for JavaScript in the server HTML.
#[sqlx::test]
async fn home_has_the_hamburger_and_the_full_pane(pool: PgPool) {
    for path in ["/", "/?view=today", "/?view=tomorrow", "/?view=all"] {
        let html = page(&pool, path).await;
        check_menu(path, &html);
    }
}

/// Home-Screen.md Mobile: the settings page has the same hamburger and pane (and
/// no "+": it has no create form).
#[sqlx::test]
async fn settings_has_the_hamburger_and_no_create_toggle(pool: PgPool) {
    let html = page(&pool, "/settings").await;
    check_menu("/settings", &html);
    assert!(!html.contains("create-toggle"), "{html}");
    assert!(!html.contains("create-area"), "{html}");
}

/// The hamburger and the "+" carry no user text and no handles: their attributes
/// are fixed words, also when the page has a hostile view value.
#[sqlx::test]
async fn mobile_controls_have_fixed_attributes_for_hostile_views(pool: PgPool) {
    let html = page(&pool, "/?view=%22%3E%3Cscript%3Ezzz").await;
    for id in ["menu-button", "menu-close", "create-toggle"] {
        let t = tag_with(&html, &format!("id=\"{id}\"")).expect(id);
        assert!(!t.contains("zzz") && !t.contains("script"), "{t}");
    }
    assert!(!html.contains("zzz"));
}

// ------------------------------------------------------------- "+" button

/// TK001 Browser behaviour: the home page has the "+" button as the first child of
/// the layout, labelled "Create new task", controlling the create area, closed; the
/// create form (title field and all) is inside that area, which is shown in the
/// server HTML (no `open`, no `hidden`), so the form works without JavaScript.
#[sqlx::test]
async fn home_has_the_create_toggle_and_the_form_in_its_area(pool: PgPool) {
    for path in ["/", "/?view=tomorrow", "/?view=all"] {
        let page_html = page(&pool, path).await;
        for id in ["create-toggle", "create-area"] {
            unique_id(&page_html, id);
        }
        let toggle =
            tag_with(&page_html, "id=\"create-toggle\"").unwrap_or_else(|| panic!("{path}"));
        assert!(toggle.starts_with("button "), "{toggle}");
        assert_eq!(attr(toggle, "type"), Some("button"));
        assert_eq!(attr(toggle, "aria-label"), Some("Create new task"));
        assert_eq!(attr(toggle, "aria-expanded"), Some("false"));
        assert_eq!(classes(toggle), vec!["create-toggle"]);
        assert!(
            page_html.contains(">+</button>"),
            "{path}: the button shows +"
        );
        let area_id = attr(toggle, "aria-controls").expect("aria-controls");
        assert_eq!(area_id, "create-area");
        // The "+" is outside the streamed part: the first child of the layout.
        let layout = element(&page_html, "class=\"home-layout\"");
        assert!(
            children(layout)[0].contains("id=\"create-toggle\""),
            "{path}: {:?}",
            children(layout)
        );
        let html = resolved(&page_html, "id=\"create-area\"");
        let area_tag = tag_with(html, &format!("id=\"{area_id}\"")).unwrap();
        assert_eq!(classes(area_tag), vec!["create-area"], "{area_tag}");
        assert!(!area_tag.contains(" hidden"), "{area_tag}");
        // The whole form is inside the area.
        let area = element(html, &format!("id=\"{area_id}\""));
        for needle in [
            "<form",
            "name=\"title\"",
            "id=\"date-popover\"",
            "name=\"due_date\"",
            "name=\"start_date\"",
            "type=\"submit\"",
        ] {
            assert!(area.contains(needle), "{path}: area has {needle}");
        }
        // And the task list is not.
        assert!(!area.contains("class=\"task-list\""));
    }
}

/// The title field is the target of the "+" button's focus move (`id="title"`):
/// exactly one element has that id on the page.
#[sqlx::test]
async fn the_title_field_has_a_unique_id(pool: PgPool) {
    let html = page(&pool, "/").await;
    unique_id(&html, "title");
    let input = tag_with(resolved(&html, "id=\"title\""), "id=\"title\"").unwrap();
    assert!(input.starts_with("input "), "{input}");
    assert_eq!(attr(input, "name"), Some("title"));
}

// ----------------------------------------------------------- date popover

/// TK001 Browser behaviour (server part): the calendar button has its own id,
/// controls the popover and is closed; the popover is hidden in the server HTML and
/// every date field's calendar is closed too. Exactly one element has each id that
/// the focus return and `aria-controls` rely on.
#[sqlx::test]
async fn the_date_popover_is_closed_and_named_by_its_button(pool: PgPool) {
    let page_html = page(&pool, "/").await;
    for id in [
        "date-popover-button",
        "date-popover",
        "due_date_button",
        "start_date_button",
    ] {
        unique_id(&page_html, id);
    }
    let html = resolved(&page_html, "id=\"date-popover\"");
    let button = tag_with(html, "id=\"date-popover-button\"").expect("calendar button");
    assert!(button.starts_with("button "), "{button}");
    assert_eq!(attr(button, "type"), Some("button"));
    assert_eq!(attr(button, "aria-controls"), Some("date-popover"));
    assert_eq!(attr(button, "aria-expanded"), Some("false"));
    assert_eq!(
        attr(button, "aria-label"),
        Some("Set due date and start date")
    );
    let popover = tag_with(html, "id=\"date-popover\"").unwrap();
    assert!(popover.contains(" hidden"), "closed popover: {popover}");
    // The date fields inside: their calendar buttons are closed as well.
    let area = element(html, "id=\"date-popover\"");
    for field in ["due_date_button", "start_date_button"] {
        let t = tag_with(area, &format!("id=\"{field}\"")).expect(field);
        if let Some(expanded) = attr(t, "aria-expanded") {
            assert_eq!(expanded, "false", "{field}");
        }
    }
    // The fields keep their wrapper (the press-outside boundary of a calendar).
    assert_eq!(area.matches("class=\"date-field\"").count(), 2, "{area}");
}

// -------------------------------------------------------------- stylesheet

/// The body of the first `@media (max-width: 700px)` block (comments removed).
fn mobile_block(css: &str) -> String {
    let start = css
        .find("@media (max-width: 700px)")
        .expect("@media (max-width: 700px)");
    let open = css[start..].find('{').unwrap() + start;
    let mut depth = 0usize;
    for (i, c) in css[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return css[open + 1..open + i].to_owned();
                }
            }
            _ => {}
        }
    }
    panic!("unclosed @media block");
}

/// The declarations of the rule with exactly this selector in `css`.
fn rule<'a>(css: &'a str, selector: &str) -> &'a str {
    let needle = format!("{selector} {{");
    let mut from = 0;
    while let Some(at) = css[from..].find(&needle).map(|p| p + from) {
        // The selector must start the rule (not be the tail of another selector).
        let before = css[..at].trim_end();
        if before.is_empty() || before.ends_with('}') || before.ends_with('{') {
            let body = at + needle.len();
            let end = css[body..].find('}').unwrap() + body;
            return &css[body..end];
        }
        from = at + needle.len();
    }
    panic!("no rule {selector}");
}

/// VL001 Mobile, TK001 Browser behaviour: at most 700px the pane is hidden unless
/// open and the form unless opened, only once hydrated (`data-js`); the hamburger
/// button shows only once hydrated and the no-script link only before; the "+" is
/// a fixed round button of at least 3.5rem in the bottom right, lifted above the
/// undo toast; the page does not scroll behind the open menu.
#[test]
fn the_mobile_rules_are_in_the_700px_block() {
    let css = strip_comments(&css());
    let block = mobile_block(&css);
    for (selector, decl) in [
        (
            ".home-layout[data-js] .left-pane:not(.open)",
            "display: none",
        ),
        (
            ".home-layout[data-js] .create-area:not(.open)",
            "display: none",
        ),
        (".home-layout:not([data-js]) .menu-button", "display: none"),
        (".home-layout[data-js] .menu-link", "display: none"),
        ("body:has(.left-pane.open)", "overflow: hidden"),
        ("body:has(.undo-banner) .create-toggle", "bottom: 5rem"),
        ("body:has(.left-pane.open) .create-toggle", "display: none"),
    ] {
        assert!(rule(&block, selector).contains(decl), "{selector}: {decl}");
    }
    let toggle = rule(&block, ".home-layout[data-js] .create-toggle");
    for decl in [
        "display: flex",
        "position: fixed",
        "right: 1rem",
        "bottom: 1rem",
        "width: 3.5rem",
        "height: 3.5rem",
        "border-radius: 50%",
    ] {
        assert!(toggle.contains(decl), "create-toggle: {decl}: {toggle}");
    }
    // The open menu fills the screen above the page.
    let open = rule(&block, ".left-pane.open");
    for decl in [
        "position: fixed",
        "inset: 0",
        "overflow-y: auto",
        "background: var(--bg)",
    ] {
        assert!(open.contains(decl), ".left-pane.open: {decl}");
    }
    assert!(rule(&block, ".left-pane.open .menu-close").contains("display: inline-flex"));
    // The pane follows the list without JavaScript.
    assert!(rule(&block, ".left-pane").contains("order: 2"));
    // Nothing in the block hides the create form or the pane without `data-js`.
    for selector in [".create-area", ".left-pane", ".task-page"] {
        if let Some(r) = block
            .split('}')
            .find(|r| r.trim_start().starts_with(&format!("{selector} {{")))
        {
            assert!(!r.contains("display: none"), "{selector}: {r}");
        }
    }
    // The "+" is above the undo toast and the open menu above the page; the menu
    // stays below the "+" only while the "+" is hidden.
    assert!(toggle.contains("z-index"));
    assert!(open.contains("z-index"));
}

/// Above 700px nothing changes: the bar, the "+" and the close button are hidden
/// outside the media query; the old 40rem breakpoint is gone; the breakpoint
/// is the same for the menu and the "+".
#[test]
fn the_controls_are_hidden_above_700px() {
    let css = strip_comments(&css());
    let top = rule(&css, ".pane-bar, .create-toggle, .left-pane .menu-close");
    assert!(top.contains("display: none"), "{top}");
    let at = css
        .find(".pane-bar, .create-toggle, .left-pane .menu-close {")
        .unwrap();
    let before = &css[..at];
    assert_eq!(
        before.matches('{').count(),
        before.matches('}').count(),
        "top level"
    );
    // The top-level rule comes before the media block, so the block wins.
    assert!(at < css.find("@media (max-width: 700px)").unwrap());
    assert!(!css.contains("max-width: 40rem"));
    assert_eq!(css.matches("@media (max-width: 700px)").count(), 1);
    // No other width breakpoint shows or hides the mobile controls.
    for (i, _) in css.match_indices("@media") {
        let head = &css[i..i + css[i..].find('{').unwrap()];
        if head.contains("width") {
            assert!(head.contains("max-width: 700px"), "{head}");
        }
    }
}

/// The touch targets of the mobile controls are at least 2.75rem (44px).
#[test]
fn mobile_touch_targets_are_large_enough() {
    let css = strip_comments(&css());
    let block = mobile_block(&css);
    let bar = rule(&block, ".pane-bar .menu-button, .pane-bar .menu-link");
    assert!(
        bar.contains("width: 2.75rem") && bar.contains("min-height: 2.75rem"),
        "{bar}"
    );
    let close = rule(&block, ".left-pane.open .menu-close");
    assert!(close.contains("width: 2.75rem"), "{close}");
}
