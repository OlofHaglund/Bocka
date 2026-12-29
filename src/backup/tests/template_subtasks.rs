//! TK015 in backups (`design/backup-format.md`, subtasks in templates): a task
//! template's optional `subtasks` and an event template line's optional
//! `subtask` are exported and restored, left out when there are none, a file
//! without them restores as before, and hostile values are refused with the app's
//! codes at the template's position while nothing changes.

use crate::storage::file::Storage;
use serde_json::{Value, json};

use super::{
    templates::{check_error, refused, with_templates},
    *,
};
use crate::tasks::templates::{EventTemplateForm, TaskTemplateForm};

/// [`with_templates`] with two subtasks on the first task template and a subtask
/// line under each task line of the event template.
fn with_subtasks() -> Value {
    let mut f = with_templates();
    // In byte order, so the round trip does not depend on the export's order bug
    // (see `the_export_keeps_the_order_of_subtasks`).
    f["task_templates"][0]["subtasks"] = json!(["<b>Bath</b>", "Kitchen #wet"]);
    f["event_templates"][0]["tasks"] = json!([
        { "text": "Pack #travel", "days_before": 1 },
        { "text": "Socks", "subtask": true },
        { "text": "Passport #docs", "subtask": true },
        { "text": "Swim", "days_before": 2, "phase": "during" },
        { "text": "Towel", "subtask": true }
    ]);
    f
}

/// Task template subtask rows and event template subtask lines.
async fn subtask_counts(storage: &Storage) -> (usize, usize) {
    data::look(storage, |book| {
        let templates = book.task_templates.iter();
        let events = book.event_templates.iter();
        let lines = events.flat_map(|(_, template)| &template.lines);
        (
            templates.map(|(_, template)| template.subtasks.len()).sum(),
            lines.filter(|line| line.subtask).count(),
        )
    })
    .await
}

/// TK015 "Backup": subtasks are restored in order and exported unchanged
/// (export, restore, export is stable); the export leaves both fields out where
/// there are none.
#[tokio::test]
async fn template_subtasks_round_trip_through_a_backup() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let file = with_subtasks();
    assert_eq!(check_error(&file), None);
    let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(subtask_counts(&storage).await, (2, 3));
    let list = templates_of(&storage).await;
    let water = list.tasks.iter().find(|t| t.id == id(500)).unwrap();
    assert_eq!(water.subtasks, ["<b>Bath</b>", "Kitchen #wet"]);
    let plain = list.tasks.iter().find(|t| t.id == id(501)).unwrap();
    assert!(plain.subtasks.is_empty());
    let flags: Vec<(&str, bool)> = list.events[0]
        .tasks
        .iter()
        .map(|l| (l.text.as_str(), l.subtask))
        .collect();
    assert_eq!(
        flags,
        [
            ("Pack #travel", false),
            ("Socks", true),
            ("Passport #docs", true),
            ("Swim", false),
            ("Towel", true)
        ]
    );
    let first = exported(&router, &token).await;
    assert_eq!(
        first["task_templates"][0]["subtasks"],
        file["task_templates"][0]["subtasks"]
    );
    assert!(
        first["task_templates"][1].get("subtasks").is_none(),
        "{}",
        first["task_templates"][1]
    );
    let lines = &first["event_templates"][0]["tasks"];
    assert_eq!(
        lines[1],
        json!({ "text": "Socks", "days_before": null, "subtask": true })
    );
    assert!(lines[0].get("subtask").is_none(), "{lines}");
    assert!(lines[3].get("subtask").is_none(), "{lines}");
    let reply = restore(&router, Restore::new(&token, bytes(&first))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(exported(&router, &token).await, first);
    // A restored template creates its subtasks.
    let made = use_template(&storage, &id(500)).await;
    let subtasks = data::look(&storage, move |book| book.subtasks_of(&made).len());
    assert_eq!(subtasks.await, 2);
}

/// TK015 "Backup": the subtasks of a task template keep their order through
/// export and restore.
#[tokio::test]
async fn the_export_keeps_the_order_of_subtasks() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let mut file = with_templates();
    file["task_templates"][0]["subtasks"] = json!(["Pack", "Drive", "Arrive"]);
    let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let list = templates_of(&storage).await;
    let water = list.tasks.iter().find(|t| t.id == id(500)).unwrap();
    assert_eq!(water.subtasks, ["Pack", "Drive", "Arrive"]);
    let out = exported(&router, &token).await;
    assert_eq!(
        out["task_templates"][0]["subtasks"],
        json!(["Pack", "Drive", "Arrive"])
    );
}

/// TK015 "Backup": templates made in the app with subtasks survive export and
/// restore unchanged.
#[tokio::test]
async fn app_made_template_subtasks_survive_export_and_restore() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&rich()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let fifty: String = (1..=50)
        .map(|i| format!("s{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    data::save_task_template(
        &storage,
        &TaskTemplateForm {
            text: "Big",
            subtasks: &fifty,
            ..Default::default()
        },
    )
    .await;
    let lines = format!("1\tA{}", "\nsub\t\tline".repeat(49));
    data::save_event_template(
        &storage,
        &EventTemplateForm {
            name: "Trip",
            length: "3",
            tags: &id(4),
            pauses: "",
            tasks: &lines,
        },
    )
    .await;
    let before = templates_of(&storage).await;
    let file = exported(&router, &token).await;
    let reply = restore(&router, Restore::new(&token, bytes(&small()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(subtask_counts(&storage).await, (0, 0));
    let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(templates_of(&storage).await, before);
    assert_eq!(subtask_counts(&storage).await, (50, 49));
    assert_eq!(exported(&router, &token).await, file);
}

/// TK015 "Backup": a file without the fields (as made before this change), or
/// with `null`, `[]` and `false`, restores with no subtasks; a file with subtasks
/// replaced by one without leaves none behind.
#[tokio::test]
async fn files_without_the_fields_restore_without_subtasks() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let mut explicit = with_templates();
    explicit["task_templates"][0]["subtasks"] = Value::Null;
    explicit["task_templates"][1]["subtasks"] = json!([]);
    explicit["event_templates"][0]["tasks"][1]["subtask"] = json!(false);
    explicit["event_templates"][0]["tasks"][0]["subtask"] = Value::Null;
    for file in [with_templates(), explicit] {
        let reply = restore(&router, Restore::new(&token, bytes(&with_subtasks()))).await;
        assert!(reply.location().starts_with("/settings?notice=restored"));
        assert_eq!(subtask_counts(&storage).await, (2, 3));
        let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
        assert!(
            reply.location().starts_with("/settings?notice=restored"),
            "{}",
            reply.location()
        );
        assert_eq!(subtask_counts(&storage).await, (0, 0));
        let list = templates_of(&storage).await;
        assert!(list.tasks.iter().all(|t| t.subtasks.is_empty()));
        assert!(list.events[0].tasks.iter().all(|l| !l.subtask));
        let out = exported(&router, &token).await;
        assert_eq!(out["task_templates"], with_templates()["task_templates"]);
    }
}

/// TK015-A2: hostile subtask values in a backup are refused with the app's code at
/// the template's position, and nothing changes.
#[tokio::test]
async fn hostile_template_subtasks_are_refused() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&with_subtasks()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let before = exported(&router, &token).await;
    let fifty_one: Vec<String> = (1..=51).map(|i| format!("s{i}")).collect();
    type Mutation = Box<dyn Fn(&mut Value)>;
    let line = |v: Value| -> Mutation {
        Box::new(move |f: &mut Value| f["event_templates"][0]["tasks"][1] = v.clone())
    };
    let subs = |v: Value| -> Mutation {
        Box::new(move |f: &mut Value| f["task_templates"][1]["subtasks"] = v.clone())
    };
    let tt = "task_templates[1]";
    let et = "event_templates[0]";
    let cases: Vec<(&str, Mutation, &str, &str)> = vec![
        (
            "51 subtasks",
            subs(json!(fifty_one)),
            "template_subtasks",
            tt,
        ),
        (
            "line feed in a subtask",
            subs(json!(["a\nb"])),
            "title_chars",
            tt,
        ),
        ("carriage return", subs(json!(["a\rb"])), "title_chars", tt),
        ("bell", subs(json!(["a\u{7}b"])), "title_chars", tt),
        ("bidi", subs(json!(["a\u{202e}b"])), "title_chars", tt),
        ("empty subtask", subs(json!([""])), "title_empty", tt),
        ("blank subtask", subs(json!(["   "])), "title_empty", tt),
        (
            "long subtask",
            subs(json!(["x".repeat(201)])),
            "title_long",
            tt,
        ),
        (
            "11 tags",
            subs(json!(["t #a #b #c #d #e #f #g #h #i #j #k"])),
            "tag_count",
            tt,
        ),
        ("subtasks not a list", subs(json!("a")), "backup_values", ""),
        ("subtask not text", subs(json!([1])), "backup_values", ""),
        ("null subtask", subs(json!([null])), "backup_values", ""),
        (
            "first line a subtask",
            Box::new(|f: &mut Value| {
                f["event_templates"][0]["tasks"][0] = json!({ "text": "Pack", "subtask": true });
            }),
            "template_subtask",
            et,
        ),
        (
            "subtask with days",
            line(json!({ "text": "Socks", "days_before": 2, "subtask": true })),
            "template_subtask",
            et,
        ),
        (
            "subtask with days 0",
            line(json!({ "text": "Socks", "days_before": 0, "subtask": true })),
            "template_subtask",
            et,
        ),
        (
            "subtask with a phase",
            line(json!({ "text": "Socks", "phase": "during", "subtask": true })),
            "template_subtask",
            et,
        ),
        (
            "subtask with a bad phase",
            line(json!({ "text": "Socks", "phase": "sub", "subtask": true })),
            "backup_values",
            et,
        ),
        (
            "phase sub without the flag",
            line(json!({ "text": "Socks", "phase": "sub" })),
            "backup_values",
            et,
        ),
        (
            "subtask flag not a boolean",
            line(json!({ "text": "Socks", "subtask": "yes" })),
            "backup_values",
            "",
        ),
        (
            "line feed in a subtask line",
            line(json!({ "text": "a\nb", "subtask": true })),
            "title_chars",
            et,
        ),
        (
            "markup and 11 tags in a subtask line",
            line(json!({ "text": "<b>t</b> #a #b #c #d #e #f #g #h #i #j #k", "subtask": true })),
            "tag_count",
            et,
        ),
        (
            "51 lines with subtasks",
            Box::new(|f: &mut Value| {
                let mut lines = vec![json!({ "text": "A" })];
                lines.extend(vec![json!({ "text": "s", "subtask": true }); 50]);
                f["event_templates"][0]["tasks"] = json!(lines);
            }),
            "template_tasks",
            et,
        ),
    ];
    for (what, mutate, want, at) in &cases {
        let mut file = with_subtasks();
        mutate(&mut file);
        let got = check_error(&file);
        assert_eq!(
            got.as_ref().map(|(c, _)| c.as_str()),
            Some(*want),
            "{what}: {got:?}"
        );
        if !at.is_empty() {
            assert_eq!(got.unwrap().1, *at, "{what}");
        }
        refused(&router, &token, &before, bytes(&file), want, what).await;
    }
    assert_eq!(subtask_counts(&storage).await, (2, 3));
}

/// TK015-A2 boundaries: 50 subtasks, 50 lines with subtasks, markup and 200
/// characters are accepted (rendered as text only).
#[tokio::test]
async fn template_subtask_boundaries_are_accepted() {
    let storage = Storage::in_memory();
    let mut file = with_subtasks();
    file["task_templates"][1]["subtasks"] = json!(
        (0..50)
            .map(|i| format!("<script>{i}</script>{}", "x".repeat(150)))
            .collect::<Vec<_>>()
    );
    let mut lines = vec![json!({ "text": "A", "days_before": 3 })];
    lines.extend(vec![
        json!({ "text": "x".repeat(200), "subtask": true, "phase": "before" });
        49
    ]);
    file["event_templates"][0]["tasks"] = json!(lines);
    assert_eq!(check_error(&file), None);
    let (router, token) = owner(&storage).await;
    let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(subtask_counts(&storage).await, (52, 49));
}
