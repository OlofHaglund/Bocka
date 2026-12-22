//! HTTP tests for the task lines of event templates on the Templates page (EV002
//! update, `design/templates.md` "Listing the task lines"): under each template a
//! `<details>` with the summary "N tasks", open with at most five top-level lines,
//! the lines grouped by phase in phase order with their days text, subtask lines
//! indented under their task, nothing for a template without lines, and hostile
//! text shown as text. The due dates of the create-event dialog are in
//! `../template_lines.rs` (rule) and `scripts/browser-test.py` (`template_lines`).

use axum::http::StatusCode;
use sqlx::PgPool;

use super::{
    Call, login,
    pages::{attr, markup, tag_with, tags},
    send,
};
use crate::tasks::{
    template_store as ts,
    templates::EventTemplateForm,
    tests::{NOW, insert_tag},
};

/// An event template saved directly with the length `length` (one minute
/// apart, outside the rate). Returns its handle.
async fn template(
    pool: &PgPool,
    name: &str,
    length: &str,
    tags: &str,
    lines: &str,
    k: i64,
) -> String {
    ts::save_event_template(
        pool,
        "",
        &EventTemplateForm {
            name,
            length,
            tags,
            pauses: "",
            tasks: lines,
        },
        Some(NOW - 100_000 + 61 * k),
    )
    .await
    .unwrap()
    .id
}

/// The text a reader sees: tags and comments left out, whitespace collapsed.
fn visible(html: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in html.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The markup of one template's entry: from its name to the next entry.
fn entry<'a>(html: &'a str, id: &str) -> &'a str {
    let at = html
        .find(&format!("id=\"et-{id}\""))
        .unwrap_or_else(|| panic!("no entry {id}"));
    let start = html[..at].rfind("<li class=\"template-item\"").unwrap();
    let end = html[at..]
        .find("<li class=\"template-item\"")
        .map_or(html.len(), |e| at + e);
    &html[start..end]
}

/// One shown line: its text (tags without `#`), its muted "when" text, and
/// whether it is a subtask line.
type Line = (String, Option<String>, bool);

/// The phases of an entry's list: each phase name with its lines, in order.
fn phases(entry: &str) -> Vec<(String, Vec<Line>)> {
    entry
        .split("<div class=\"template-phase\">")
        .skip(1)
        .map(|part| {
            let marker = "template-phase-name\">";
            let name_at = part.find(marker).unwrap() + marker.len();
            let name = visible(&part[name_at..part[name_at..].find("</p>").unwrap() + name_at]);
            let lines = part
                .split("<li")
                .skip(1)
                .map(|li| {
                    let li = &li[..li.find("</li>").unwrap()];
                    let sub = li.starts_with(" class=\"template-subline\"");
                    let (text, when) = match li.find("<span class=\"muted\">") {
                        Some(m) => (&li[..m], Some(visible(&li[m..]))),
                        None => (li, None),
                    };
                    let text = visible(&format!("<li{text}"));
                    (text, when, sub)
                })
                .collect();
            (name, lines)
        })
        .collect()
}

/// A shown line.
fn l(text: &str, when: Option<&str>, sub: bool) -> Line {
    (text.to_owned(), when.map(str::to_owned), sub)
}

/// EV002 update check 1: each event template's lines grouped by phase in phase
/// order (whatever the order of the lines), with the days text of the phase,
/// nothing for a line without days, subtask lines under their task; the
/// `<details>` summary counts the top-level lines and is open with at most five;
/// a template without lines shows no list.
#[sqlx::test]
async fn templates_page_lists_the_lines_by_phase(pool: PgPool) {
    let token = login(&pool).await;
    let (_, trip) = insert_tag(&pool, "T").await;
    let five = template(
        &pool,
        "Beach",
        "3",
        &trip,
        "during\t2\tSwim #beach\nsub\t\tTowel\nbefore\t3\tPack\nbefore\t1\tCall\nafter\t0\tUnpack\nstart_day\t0\tArrive",
        1,
    )
    .await;
    let six = template(
        &pool,
        "Camp",
        "",
        &trip,
        "after\t6\tPhotos\nbefore\t\tSomeday\nsub\t\tFirst\nsub\t\tSecond\nbefore\t0\tLast check\nduring\t1\tHike\nstart_day\t\tLook around\nduring\t300\tFar",
        2,
    )
    .await;
    let empty = template(&pool, "Empty", "2", &trip, "", 3).await;
    let r = send(&super::app(&pool), Call::get("/templates").session(&token)).await;
    assert_eq!(r.status, StatusCode::OK);
    let html = markup(&r.body);

    let beach = entry(&html, &five);
    let details = tag_with(beach, "details").expect("a details element");
    assert_eq!(attr(details, "class"), Some("template-lines"));
    assert!(details.contains(" open"), "{details}");
    assert_eq!(
        visible(&beach[beach.find("<summary").unwrap()..beach.find("</summary>").unwrap()]),
        "5 tasks"
    );
    assert_eq!(
        phases(beach),
        [
            (
                "Before".to_owned(),
                vec![
                    l("Pack", Some("3 days before the start"), false),
                    l("Call", Some("1 day before the start"), false),
                ]
            ),
            (
                "On the start day".to_owned(),
                vec![l("Arrive", Some("On the start day"), false)]
            ),
            (
                "During".to_owned(),
                vec![
                    l("Swim beach", Some("2 days after the start"), false),
                    l("Towel", None, true),
                ]
            ),
            (
                "After".to_owned(),
                vec![l("Unpack", Some("The day after the end"), false)]
            ),
        ]
    );

    let camp = entry(&html, &six);
    let details = tag_with(camp, "details").expect("a details element");
    assert!(!details.contains(" open"), "six lines: closed {details}");
    assert_eq!(
        visible(&camp[camp.find("<summary").unwrap()..camp.find("</summary>").unwrap()]),
        "6 tasks"
    );
    assert_eq!(
        phases(camp),
        [
            (
                "Before".to_owned(),
                vec![
                    l("Someday", None, false),
                    l("First", None, true),
                    l("Second", None, true),
                    l("Last check", Some("On the start day"), false),
                ]
            ),
            (
                "On the start day".to_owned(),
                vec![l("Look around", None, false)]
            ),
            (
                "During".to_owned(),
                vec![
                    l("Hike", Some("1 day after the start"), false),
                    l("Far", Some("300 days after the start"), false),
                ]
            ),
            (
                "After".to_owned(),
                vec![l("Photos", Some("7 days after the end"), false)]
            ),
        ]
    );
    // A phase without lines is left out.
    let only = template(&pool, "Only after", "2", &trip, "after\t1\tLater", 4).await;
    let r = send(&super::app(&pool), Call::get("/templates").session(&token)).await;
    let html = markup(&r.body);
    assert_eq!(
        phases(entry(&html, &only)),
        [(
            "After".to_owned(),
            vec![l("Later", Some("2 days after the end"), false)]
        )]
    );
    let summary = visible(entry(&html, &only));
    assert!(summary.contains("1 task"), "{summary}");

    let none = entry(&html, &empty);
    assert!(!none.contains("<details"), "{none}");
    assert!(!none.contains("template-phase"), "{none}");
}

/// EV002 update check 1, EV002-A3: hostile line texts are text nodes in the list,
/// in no tag or attribute.
#[sqlx::test]
async fn templates_page_lines_escape_hostile_text(pool: PgPool) {
    let token = login(&pool).await;
    let (_, trip) = insert_tag(&pool, "T").await;
    let id = template(
        &pool,
        "Trip",
        "3",
        &trip,
        "1\t<img src=x onerror=alert(1)> #t\nsub\t\t<script>alert(2)</script>\nduring\t1\t\"q\" & 'a'",
        1,
    )
    .await;
    let r = send(&super::app(&pool), Call::get("/templates").session(&token)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.body.contains("<img src=x"), "raw markup in the body");
    assert!(
        !r.body.contains("<script>alert(2)"),
        "raw script in the body"
    );
    let html = markup(&r.body);
    let e = entry(&html, &id);
    assert!(e.contains("&lt;img src=x onerror=alert(1)&gt;"), "{e}");
    assert!(e.contains("&lt;script&gt;alert(2)&lt;/script&gt;"), "{e}");
    for t in tags(e) {
        assert!(!t.contains("onerror") && !t.contains("alert("), "{t}");
    }
    let shown = phases(e);
    assert_eq!(shown[0].1[0].0, "&lt;img src=x onerror=alert(1)&gt; t");
    assert_eq!(shown[0].1[1].0, "&lt;script&gt;alert(2)&lt;/script&gt;");
}
