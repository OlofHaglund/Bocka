//! EV001 phases in backups (`design/backup-format.md`, `design/events.md`
//! "Phases", abuse case EV001-A7 path 3): an event's optional `phases` list and an
//! event template line's optional `phase` are exported and restored; a file
//! without them restores everything as Before; a phase for a task not in the file
//! is `backup_refs`, an unknown word or a task listed twice `backup_values`, and
//! nothing changes on a refusal.

use crate::storage::file::Storage;
use serde_json::{Value, json};

use super::*;
use crate::backup::{check::check, format};

/// "Now" for direct calls of the checker: 2030-03-17, after every fixture instant.
const CHECK_NOW: i64 = 1_900_000_000;

/// The checker's error (code, position) for a file, or `None` when it passes.
fn check_error(file: &Value) -> Option<(String, String)> {
    let parsed = match format::parse(&bytes(file)) {
        Ok(parsed) => parsed,
        Err(e) => return Some((e.code.to_owned(), e.at)),
    };
    check(&parsed, CHECK_NOW)
        .err()
        .map(|e| (e.code.to_owned(), e.at))
}

/// Every stored phase row as (event id, task id, phase), sorted.
async fn rows(storage: &Storage) -> Vec<(String, String, String)> {
    let mut rows = Vec::new();
    for (task, record) in data::tasks(storage).await {
        for (event, phase) in record.phases {
            rows.push((event, task.clone(), phase.as_str().to_owned()));
        }
    }
    rows.sort();
    rows
}

/// The task lines of the only event template: text, days and phase.
async fn template_lines(storage: &Storage) -> Vec<(String, Option<i32>, String)> {
    data::look(storage, |book| {
        let (_, template) = book.event_templates.iter().next().expect("a template");
        let lines = template.lines.iter();
        lines
            .map(|line| {
                (
                    line.text.clone(),
                    line.days_before,
                    line.phase.as_str().to_owned(),
                )
            })
            .collect()
    })
    .await
}

/// The rich fixture with phases in the Conference event (tags Work, Urgent):
/// "Weekly report" During, "Plain with everything" After; and an event template
/// whose lines have every phase (one without a `phase` field).
fn with_phases() -> Value {
    let mut f = rich();
    f["events"][1]["phases"] = json!([
        { "task": id(101), "phase": "during" },
        { "task": id(110), "phase": "after" }
    ]);
    set(
        &mut f,
        "event_templates",
        json!([{
            "id": id(600), "name": "Vacation", "length_days": 7,
            "tags": [id(4)], "pauses": [],
            "tasks": [
                { "text": "Pack", "days_before": 3 },
                { "text": "Arrive", "days_before": 0, "phase": "start_day" },
                { "text": "Swim", "days_before": 2, "phase": "during" },
                { "text": "Unpack", "days_before": 0, "phase": "after" },
                { "text": "Souvenirs", "days_before": null, "phase": "start_day" }
            ],
            "created_at": "2026-04-03T09:00:00Z"
        }]),
    );
    f
}

/// Posts `file` and asserts the error `want`, and that nothing changed.
async fn refused(router: &axum::Router, token: &str, before: &Value, file: &Value, want: &str) {
    let reply = restore(router, Restore::new(token, bytes(file))).await;
    assert_eq!(error_code(&reply), want);
    assert_eq!(&exported(router, token).await, before, "data changed");
}

/// EV001-A7 check 8: a backup round trip keeps the phases (event phases and
/// template line phases); the export lists only non-Before phases and leaves the
/// `phase` of Before lines out; export, restore, export is stable.
#[tokio::test]
async fn phases_round_trip_through_a_backup() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&with_phases()))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(
        rows(&storage).await,
        [
            (id(402), id(101), "during".into()),
            (id(402), id(110), "after".into())
        ]
    );
    let first = exported(&router, &token).await;
    assert_eq!(
        first["events"][1]["phases"],
        with_phases()["events"][1]["phases"]
    );
    assert!(
        first["events"][0].get("phases").is_none(),
        "an event without phases leaves the list out: {}",
        first["events"][0]
    );
    let lines = &first["event_templates"][0]["tasks"];
    assert!(
        lines[0].get("phase").is_none(),
        "before is left out: {lines}"
    );
    assert_eq!(lines[1]["phase"], "start_day");
    assert_eq!(lines[2]["phase"], "during");
    assert_eq!(lines[3]["phase"], "after");
    assert_eq!(lines[4]["phase"], "start_day");
    assert_eq!(lines[4]["days_before"], Value::Null);
    let stored = template_lines(&storage).await;
    assert_eq!(stored[0], ("Pack".into(), Some(3), "before".into()));
    assert_eq!(stored[2], ("Swim".into(), Some(2), "during".into()));
    let reply = restore(&router, Restore::new(&token, bytes(&first))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(exported(&router, &token).await, first);
    assert_eq!(rows(&storage).await.len(), 2);
}

/// A phase set in the app is exported and restored.
#[tokio::test]
async fn phases_set_in_the_app_are_exported() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&rich()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    data::change(&storage, |book| {
        book.set_phase(&id(110), &id(402), "start_day").unwrap();
    })
    .await;
    let first = exported(&router, &token).await;
    assert_eq!(
        first["events"][1]["phases"],
        json!([{ "task": id(110), "phase": "start_day" }])
    );
    // Wipe the phase, restore the export: it comes back.
    data::edit_tasks(&storage, |task| task.phases.clear()).await;
    let reply = restore(&router, Restore::new(&token, bytes(&first))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(
        rows(&storage).await,
        [(id(402), id(110), "start_day".into())]
    );
}

/// A file without `phases` (and template lines without `phase`) restores every
/// task as Before (no rows) and every line as `before`; it replaces stored phases.
#[tokio::test]
async fn a_file_without_phases_restores_all_as_before() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&with_phases()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(rows(&storage).await.len(), 2);
    let mut plain = with_phases();
    plain["events"][1].as_object_mut().unwrap().remove("phases");
    for line in plain["event_templates"][0]["tasks"].as_array_mut().unwrap() {
        line.as_object_mut().unwrap().remove("phase");
    }
    // Without phases, "Swim" 2 is a Before line; the start_day null line too.
    let reply = restore(&router, Restore::new(&token, bytes(&plain))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert!(rows(&storage).await.is_empty());
    let lines = template_lines(&storage).await;
    assert_eq!(lines.len(), 5);
    assert!(lines.iter().all(|line| line.2 == "before"), "{lines:?}");
    // An empty list and `null` are the same as no list.
    for empty in [json!([]), Value::Null] {
        let mut f = with_phases();
        f["events"][1]["phases"] = empty.clone();
        assert_eq!(check_error(&f), None, "{empty}");
    }
}

/// EV001-A7 path 3: hostile phases are refused with their code at the event's
/// position, and nothing changes: a task not in the file or malformed
/// (`backup_refs`), an unknown or missing word or a task listed twice
/// (`backup_values`). `before` is accepted and not stored.
#[tokio::test]
async fn hostile_phases_are_refused() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&with_phases()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let before = exported(&router, &token).await;
    let long = "d".repeat(10_000);
    let cases: Vec<(&str, Value, &str)> = vec![
        (
            "unknown task",
            json!([{ "task": id(199), "phase": "during" }]),
            "backup_refs",
        ),
        (
            "tag as task",
            json!([{ "task": id(1), "phase": "during" }]),
            "backup_refs",
        ),
        (
            "event as task",
            json!([{ "task": id(401), "phase": "during" }]),
            "backup_refs",
        ),
        (
            "malformed task",
            json!([{ "task": "zzz", "phase": "during" }]),
            "backup_refs",
        ),
        (
            "empty task",
            json!([{ "task": "", "phase": "during" }]),
            "backup_refs",
        ),
        ("no task", json!([{ "phase": "during" }]), "backup_refs"),
        (
            "number task",
            json!([{ "task": 101, "phase": "during" }]),
            "backup_values",
        ),
        (
            "DURING",
            json!([{ "task": id(101), "phase": "DURING" }]),
            "backup_values",
        ),
        (
            "empty word",
            json!([{ "task": id(101), "phase": "" }]),
            "backup_values",
        ),
        (
            "number word",
            json!([{ "task": id(101), "phase": 1 }]),
            "backup_values",
        ),
        (
            "long word",
            json!([{ "task": id(101), "phase": long }]),
            "backup_values",
        ),
        ("no word", json!([{ "task": id(101) }]), "backup_values"),
        (
            "twice",
            json!([
                { "task": id(101), "phase": "during" },
                { "task": id(101), "phase": "after" }
            ]),
            "backup_values",
        ),
        (
            "twice, once before",
            json!([
                { "task": id(101), "phase": "before" },
                { "task": id(101), "phase": "after" }
            ]),
            "backup_values",
        ),
        (
            "not a list",
            json!({ "task": id(101), "phase": "during" }),
            "backup_values",
        ),
    ];
    for (what, phases, want) in &cases {
        let mut file = with_phases();
        file["events"][1]["phases"] = phases.clone();
        let got = check_error(&file);
        assert_eq!(
            got.as_ref().map(|(c, _)| c.as_str()),
            Some(*want),
            "{what}: {got:?}"
        );
        // Parse-level errors carry no record position.
        if got.as_ref().is_some_and(|(c, _)| c == "backup_refs") {
            assert_eq!(got.unwrap().1, "events[1]", "{what}");
        }
        refused(&router, &token, &before, &file, want).await;
    }
    // A task of the file that is not part of the event is accepted (the row has
    // no effect, as in the app), and `before` writes no row.
    let mut file = with_phases();
    file["events"][0]["phases"] = json!([
        { "task": id(111), "phase": "after" },
        { "task": id(110), "phase": "before" }
    ]);
    assert_eq!(check_error(&file), None);
    let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let stored = rows(&storage).await;
    assert!(stored.contains(&(id(401), id(111), "after".into())));
    assert!(!stored.iter().any(|r| r.0 == id(401) && r.1 == id(110)));
}

/// EV002 lines in a backup: an unknown phase word is `backup_values`, a
/// `during` line with days ≥ the length and a `start_day` line with days other
/// than 0 or none are `template_offset`, at the template's position; nothing
/// changes.
#[tokio::test]
async fn hostile_template_line_phases_are_refused() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&with_phases()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let before = exported(&router, &token).await;
    let cases: Vec<(&str, Value, &str)> = vec![
        (
            "DURING",
            json!({ "text": "x", "days_before": 1, "phase": "DURING" }),
            "backup_values",
        ),
        (
            "empty",
            json!({ "text": "x", "days_before": 1, "phase": "" }),
            "backup_values",
        ),
        (
            "number",
            json!({ "text": "x", "days_before": 1, "phase": 2 }),
            "backup_values",
        ),
        (
            "during = length",
            json!({ "text": "x", "days_before": 7, "phase": "during" }),
            "template_offset",
        ),
        (
            "start_day 1",
            json!({ "text": "x", "days_before": 1, "phase": "start_day" }),
            "template_offset",
        ),
        (
            "after 366",
            json!({ "text": "x", "days_before": 366, "phase": "after" }),
            "template_offset",
        ),
    ];
    for (what, line, want) in &cases {
        let mut file = with_phases();
        file["event_templates"][0]["tasks"][0] = line.clone();
        let got = check_error(&file);
        assert_eq!(
            got.as_ref().map(|(c, _)| c.as_str()),
            Some(*want),
            "{what}: {got:?}"
        );
        if *want != "backup_values" || got.as_ref().is_some_and(|(_, at)| !at.is_empty()) {
            assert_eq!(got.unwrap().1, "event_templates[0]", "{what}");
        }
        refused(&router, &token, &before, &file, want).await;
    }
    // during = length − 1 is accepted.
    let mut file = with_phases();
    file["event_templates"][0]["tasks"][0] =
        json!({ "text": "x", "days_before": 6, "phase": "during" });
    assert_eq!(check_error(&file), None);
}
