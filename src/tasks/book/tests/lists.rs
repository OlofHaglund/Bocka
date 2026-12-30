//! The home page's lists of random data in several time zones, and autocomplete. The expected
//! values are what the version with Postgres gave for the same data.

use super::{
    super::{
        super::{
            api::{TaskList, TaskView},
            views::View,
        },
        Book,
        records::Tag,
        zone::Zone,
    },
    moment,
    world::{Random, TAG_NAMES, When, fill},
};

/// The places and local times to list at: an ordinary one, one second before and at midnight,
/// around the changes to and from summer time, and the last second of the accepted dates.
const PLACES: [(&str, &str); 8] = [
    ("UTC", "2026-11-08 12:00:00"),
    ("Europe/Stockholm", "2026-10-25 02:30:00"),
    ("Europe/Stockholm", "2027-03-28 23:59:59"),
    ("America/New_York", "2026-11-01 01:30:00"),
    ("Pacific/Kiritimati", "2028-02-29 23:59:59"),
    ("Pacific/Pago_Pago", "2026-11-09 00:00:00"),
    ("Asia/Kathmandu", "2026-11-08 23:59:59"),
    ("UTC", "2100-12-31 23:59:59"),
];

/// Rows of a list as one line of text: the number of the task, its dates, phase, parent and
/// finished subtasks, and the subtasks shown under it.
fn rows_text(rows: &[TaskView]) -> String {
    let row = |row: &TaskView| {
        let mut text = row.title.trim_start_matches("task ").to_owned();
        if let Some(day) = &row.due_date {
            text += &format!(" due {day}");
        }
        if let Some(day) = &row.start_date {
            text += &format!(" from {day}");
        }
        if let Some(phase) = &row.phase {
            text += &format!(" {phase}");
        }
        if let Some(parent) = &row.parent {
            text += &format!(" in {}", parent.title.trim_start_matches("task "));
        }
        if row.subtasks_total > 0 {
            text += &format!(" {}/{}", row.subtasks_done, row.subtasks_total);
        }
        if !row.subtasks.is_empty() {
            text += &format!(" [{}]", rows_text(&row.subtasks));
        }
        text
    };
    rows.iter().map(row).collect::<Vec<_>>().join(", ")
}

/// A list as text, with the name of its view.
fn list_text(view: &str, list: &TaskList) -> String {
    let mut text = format!("  {view}\n");
    for (part, rows) in [("open", &list.active), ("done", &list.completed)] {
        if !rows.is_empty() {
            text += &format!("    {part}: {}\n", rows_text(rows));
        }
    }
    let prefill = [&list.prefill.due_date, &list.prefill.start_date];
    if prefill.iter().any(|day| day.is_some()) {
        text += &format!("    new: {prefill:?}\n");
    }
    let sub_tags: Vec<&str> = list.sub_tags.iter().map(|tag| tag.name.as_str()).collect();
    if !sub_tags.is_empty() {
        text += &format!("    sub tags: {}\n", sub_tags.join(", "));
    }
    if view == "today" {
        let names: Vec<&str> = list
            .events
            .iter()
            .map(|event| event.name.as_str())
            .collect();
        text += &format!("    events: {}\n", names.join(", "));
        text += &format!("    pinned: {}\n", list.pinned.len());
    }
    text
}

/// Every list of random data at each of [`PLACES`], as in `lists.txt`. When a rule changes on
/// purpose, `lists.txt` gets the text that this test prints.
#[test]
fn every_list_shows_the_right_tasks() {
    let mut text = String::new();
    for (seed, (zone, local)) in PLACES.into_iter().enumerate() {
        text += &format!("{zone} {local}\n");
        let when = When::at(zone, local);
        let mut random = Random::new(100 + seed as u64);
        let book = fill(&mut random, &when, 24);
        let calendar = Zone::named(zone).unwrap();
        for (name, view) in views(&book) {
            let list = book.list(&view, moment(when.now, &calendar));
            assert_eq!(list.today, when.today.to_string());
            text += &list_text(&name, &list);
        }
    }
    let expected = include_str!("lists.txt");
    if text != expected {
        println!("{text}");
    }
    let mut place = "";
    for (line, expected) in text.lines().zip(expected.lines()) {
        if !line.starts_with("    ") {
            place = line;
        }
        assert_eq!(line, expected, "{place}");
    }
    assert_eq!(text.len(), expected.len());
}

/// With more tasks than a list shows (500 rows, subtasks included) the first ones are shown.
#[test]
fn long_lists_are_cut_off() {
    let when = When::at("UTC", "2026-11-08 12:00:00");
    let book = fill(&mut Random::new(7), &when, 2000);
    let zone = Zone::or_utc(None);
    for (name, view) in views(&book) {
        let list = book.list(&view, moment(when.now, &zone));
        let shown = [&list.active, &list.completed]
            .map(|rows| rows.iter().map(|row| 1 + row.subtasks.len()).sum::<usize>());
        assert!(shown.iter().all(|count| *count <= 500), "{name} {shown:?}");
        if view == View::All {
            assert_eq!(shown, [500, 500]);
        }
    }
}

/// The views of the data by name: the default ones, each custom view and event, and each tag.
fn views(book: &Book) -> Vec<(String, View)> {
    let views = book.views.iter();
    let views = views.map(|(id, view)| (view.name.clone(), View::Custom(id.into())));
    let events = book.events.iter();
    let events = events.map(|(id, event)| (event.name.clone(), View::Event(id.into())));
    let tags = book.tags.iter();
    let tags = tags.map(|(id, tag)| (format!("tag {}", tag.name), View::Tag(id.into())));
    let mut named: Vec<(String, View)> = views.chain(events).chain(tags).collect();
    named.sort_by_key(|(name, _)| name.clone());
    let defaults = View::DEFAULTS.map(|view| (view.to_value(), view));
    defaults.into_iter().chain(named).collect()
}

/// Autocomplete with tags that are easily mixed up: by the start of the whole name or of the
/// own name of a sub tag, ignoring case, at most eight.
#[test]
fn autocomplete_finds_the_right_tags() {
    let mut book = Book::empty();
    let mut random = Random::new(1);
    for (at, name) in (0..).zip(TAG_NAMES) {
        let tag = Tag {
            name: name.into(),
            created_at: at,
            pinned_at: None,
        };
        book.tags.insert(&random.handle(), tag);
    }
    let long = "ö".repeat(31);
    let expected: [(&str, &[&str]); 21] = [
        ("", &["-y", "9", "_x", "a", "a-b", "a/b", "a/b/c", "a/b/ö"]),
        ("/", &[]),
        (
            "a",
            &["a", "a-b", "a/b", "a/b/c", "a/b/ö", "a/B_c", "a/bc", "a0"],
        ),
        ("a/", &["a/b", "a/b/c", "a/b/ö", "a/B_c", "a/bc"]),
        (
            "A",
            &["a", "a-b", "a/b", "a/b/c", "a/b/ö", "a/B_c", "a/bc", "a0"],
        ),
        ("a/b", &["a/b", "a/b/c", "a/b/ö", "a/B_c", "a/bc"]),
        ("a/b/", &["a/b/c", "a/b/ö"]),
        ("a/b/c/d", &[]),
        ("%", &[]),
        ("a%", &[]),
        ("_", &["_x"]),
        ("a b", &[]),
        ("#a", &[]),
        ("ö", &["Öl", "öl/Ål", "ÖLA"]),
        ("Ö", &["Öl", "öl/Ål", "ÖLA"]),
        ("ΟΔΟ", &["ΟΔΟΣ", "οδος/α"]),
        ("日", &["日本/東京"]),
        ("zzz", &[]),
        ("Str", &["Straße"]),
        ("STRASSE", &[]),
        (" a", &[]),
    ];
    for (prefix, expected) in expected {
        let found = book.search_tags(prefix);
        let found: Vec<&str> = found.iter().map(|tag| tag.name.as_str()).collect();
        assert_eq!(found, expected, "{prefix}");
    }
    assert!(book.search_tags(&long).is_empty());
}
