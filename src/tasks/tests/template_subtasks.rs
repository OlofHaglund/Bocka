//! Tests for subtasks in templates (TK015), written from
//! `user-stories/TK015-Subtasks-In-Templates.md` and `design/templates.md`
//! "Subtasks in templates": the line rules, saving and editing both kinds,
//! "Save as template" from a task and from an event, using both kinds (linked, in
//! order, open, all or nothing at every limit) and templates
//! without subtasks. HTTP checks are in `http/template_subtasks.rs`, backups
//! in `backup/tests/template_subtasks.rs`.

use super::{
    NOW, UNKNOWN, app,
    app::{create, create_event, create_event_from},
    link, names_on, snapshot,
    subtasks::sub,
    templates::{LONG_AGO, code, et, ev, old_tag, save_et, save_tt, tags_at, world},
};
use crate::auth::tests::data::{
    add_many, add_task, complete_at, day, edit_rows, edit_tasks, look, phases, remove_rows,
    remove_tasks, tasks, time,
};
use crate::clock::{MINUTE, SECOND};
use crate::tasks::book::records::Task;
use crate::{
    storage::file::Storage,
    tasks::{
        book::create::NewTask,
        phases::Phase,
        templates::{
            MAX_TEMPLATE_SUBTASKS, TaskTemplateForm, parse_lines, parse_subtasks, validate_line,
        },
    },
};

/// A task template form with a text and subtasks (one per line).
fn with_subs<'a>(text: &'a str, subtasks: &'a str) -> TaskTemplateForm<'a> {
    TaskTemplateForm {
        text,
        subtasks,
        ..Default::default()
    }
}

/// `n` subtask texts `s1` … `sn`, one per line.
fn subs(n: usize) -> String {
    (1..=n)
        .map(|i| format!("s{i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The tag names on a task, sorted ignoring case.
async fn tags_on(storage: &Storage, handle: &str) -> Vec<String> {
    let mut names = names_on(storage, handle).await;
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// One task as read back: title, parent title, due date, completed, handle.
type Made = (String, Option<String>, Option<String>, bool, String);

/// Every task in creation order: title, parent's title, due, completed,
/// handle.
async fn made(storage: &Storage) -> Vec<Made> {
    let tasks = tasks(storage).await;
    let title_of = |id: &String| {
        let parent = tasks.iter().find(|(task, _)| task == id).unwrap();
        parent.1.title.clone()
    };
    let row = |(id, task): &(String, Task)| {
        let due = task.due.map(|day| day.to_string());
        let parent = task.parent.as_ref().map(title_of);
        (
            task.title.clone(),
            parent,
            due,
            task.completed_at.is_some(),
            id.clone(),
        )
    };
    tasks.iter().map(row).collect()
}

/// (title, parent title) of every task in creation order.
fn shape(rows: &[Made]) -> Vec<(&str, Option<&str>)> {
    rows.iter()
        .map(|r| (r.0.as_str(), r.1.as_deref()))
        .collect()
}

/// Adds a task made `k` minutes after 2026-01-01, with an optional parent and due date;
/// returns its handle.
async fn task_at(
    storage: &Storage,
    title: &str,
    parent: Option<&str>,
    due: Option<&str>,
    k: i64,
) -> String {
    let task = Task {
        title: title.into(),
        parent: parent.map(str::to_owned),
        due: due.map(day),
        created_at: time("2026-01-01 00:00Z") + k * MINUTE,
        ..Task::default()
    };
    add_task(storage, task).await
}

/// Adds `n` tasks made at `at` (Unix seconds).
async fn seed_at(storage: &Storage, n: i64, at: i64, completed: bool) {
    let make = move |i| Task {
        title: format!("seed {i}"),
        created_at: at * SECOND,
        completed_at: completed.then(|| time("2020-01-02 00:00Z")),
        ..Task::default()
    };
    add_many(storage, n, make).await;
}

/// The (text, days, phase, subtask) of every line of an event template as listed.
fn lines_of(t: &crate::tasks::template_api::EventTemplate) -> Vec<(&str, Option<i32>, &str, bool)> {
    t.tasks
        .iter()
        .map(|l| (l.text.as_str(), l.days_before, l.phase.as_str(), l.subtask))
        .collect()
}

// ---------------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------------

/// TK015 "A subtask line": `sub` with empty days is a subtask line with phase
/// `before` and no days; with days, or first, it is `template_subtask`.
#[test]
fn subtask_lines_are_parsed_as_documented() {
    let line = validate_line("Pack #x", "sub", "").unwrap();
    assert!(line.subtask);
    assert_eq!(
        (line.text.as_str(), line.days_before, line.phase),
        ("Pack #x", None, Phase::Before)
    );
    assert!(validate_line("Pack", "sub", "  ").unwrap().subtask);
    for days in ["0", "3", "x"] {
        assert_eq!(
            validate_line("Pack", "sub", days).map_err(|e| e.code()),
            Err("template_subtask"),
            "{days}"
        );
    }
    let lines = parse_lines("1\tA\nsub\t\ta1\nsub\t\ta2\nduring\t2\tB\nsub\t\tb1").unwrap();
    let got: Vec<(&str, bool)> = lines.iter().map(|l| (l.text.as_str(), l.subtask)).collect();
    assert_eq!(
        got,
        [
            ("A", false),
            ("a1", true),
            ("a2", true),
            ("B", false),
            ("b1", true)
        ]
    );
    for bad in [
        "sub\t\ta",
        "sub\t\ta\nsub\t\tb",
        "sub\t\ta\n1\tB",
        "1\tA\nsub\t0\tb",
        "1\tA\nsub\t2\tb",
    ] {
        assert_eq!(
            parse_lines(bad).map_err(|e| e.code()),
            Err("template_subtask"),
            "{bad:?}"
        );
    }
    // A subtask line with the text rules of every line.
    for (bad, want) in [
        ("1\tA\nsub\t\t", "title_empty"),
        ("1\tA\nsub\t\ta\u{7}b", "title_chars"),
        ("1\tA\nsub\t\ta\u{202e}b", "title_chars"),
        (
            "1\tA\nsub\t\tt #a #b #c #d #e #f #g #h #i #j #k",
            "tag_count",
        ),
    ] {
        assert_eq!(parse_lines(bad).map_err(|e| e.code()), Err(want), "{bad:?}");
    }
    // 50 lines in all, subtasks counted.
    let fifty = format!("1\tA{}", "\nsub\t\ts".repeat(49));
    assert_eq!(parse_lines(&fifty).unwrap().len(), 50);
    let fifty_one = format!("{fifty}\nsub\t\ts");
    assert_eq!(
        parse_lines(&fifty_one).map_err(|e| e.code()),
        Err("template_tasks")
    );
}

/// TK015 "Task template": up to 50 subtasks, each with the text rules.
#[test]
fn task_template_subtasks_are_parsed_as_documented() {
    assert_eq!(parse_subtasks("").map_err(|e| e.code()), Ok(vec![]));
    assert_eq!(
        parse_subtasks("a #x\n b ").unwrap(),
        ["a #x".to_owned(), "b".to_owned()]
    );
    assert_eq!(MAX_TEMPLATE_SUBTASKS, 50);
    assert_eq!(parse_subtasks(&subs(50)).unwrap().len(), 50);
    assert_eq!(
        parse_subtasks(&subs(51)).map_err(|e| e.code()),
        Err("template_subtasks")
    );
    assert_eq!(
        parse_subtasks(&subs(10_000)).map_err(|e| e.code()),
        Err("template_subtasks")
    );
    for (bad, want) in [
        ("a\n\nb", "title_empty"),
        ("a\n", "title_empty"),
        ("a\rb", "title_chars"),
        ("a\u{0}b", "title_chars"),
        ("a\u{202e}b", "title_chars"),
        (&"x".repeat(201), "title_long"),
        ("t #a #b #c #d #e #f #g #h #i #j #k", "tag_count"),
    ] {
        assert_eq!(
            parse_subtasks(bad).map_err(|e| e.code()),
            Err(want),
            "{bad:?}"
        );
    }
    // A carriage return at the end of a line is trimmed like a space.
    assert_eq!(
        parse_subtasks("a\r\nb").unwrap(),
        ["a".to_owned(), "b".to_owned()]
    );
    // Markup is text.
    assert_eq!(
        parse_subtasks("<img src=x onerror=alert(1)>").unwrap(),
        ["<img src=x onerror=alert(1)>".to_owned()]
    );
}

// ---------------------------------------------------------------------------
// Task templates
// ---------------------------------------------------------------------------

/// TK015 "Edit": subtasks round-trip through the list in order; an edit changes,
/// adds and removes them; an empty field removes them all.
#[tokio::test]
async fn task_template_subtasks_round_trip_and_edit() {
    let storage = Storage::in_memory();
    let t = save_tt(
        &storage,
        with_subs("Clean #home", "Kitchen #wet\nBath\n<b>Hall</b>"),
    )
    .await
    .unwrap();
    assert_eq!(t.subtasks, ["Kitchen #wet", "Bath", "<b>Hall</b>"]);
    assert_eq!(
        app::templates(&storage).await.unwrap().tasks,
        vec![t.clone()]
    );
    let form = TaskTemplateForm {
        text: "Clean #home",
        subtasks: "Bath\nAttic #dust",
        ..Default::default()
    };
    let edited = app::save_task_template(&storage, &t.id, &form, Some(NOW))
        .await
        .unwrap();
    assert_eq!(edited.subtasks, ["Bath", "Attic #dust"]);
    assert_eq!(
        app::templates(&storage).await.unwrap().tasks[0].subtasks,
        ["Bath", "Attic #dust"]
    );
    let none = app::save_task_template(&storage, &t.id, &with_subs("Clean", ""), Some(NOW + 1))
        .await
        .unwrap();
    assert!(none.subtasks.is_empty());
    // Deleting the template deletes its subtasks.
    let again =
        app::save_task_template(&storage, &t.id, &with_subs("Clean", "a\nb"), Some(NOW + 2))
            .await
            .unwrap();
    assert_eq!(again.subtasks.len(), 2);
    app::delete_template(&storage, &t.id).await.unwrap();
    let left = look(&storage, |book| book.task_templates.len()).await;
    assert_eq!(left, 0);
}

/// TK015-A1, A2: 50 subtasks are saved; 51 and every bad value give their code and
/// write nothing, for a new template and for an edit (the old subtasks stay).
#[tokio::test]
async fn bad_task_template_subtasks_write_nothing() {
    let storage = Storage::in_memory();
    let fifty = subs(50);
    let t = save_tt(&storage, with_subs("Big", &fifty)).await.unwrap();
    assert_eq!(t.subtasks.len(), 50);
    let kept = save_tt(&storage, with_subs("Kept", "one\ntwo"))
        .await
        .unwrap();
    let before = world(&storage).await;
    let long = "x".repeat(201);
    let cases: Vec<(String, &str)> = vec![
        (subs(51), "template_subtasks"),
        ("a\n\nb".into(), "title_empty"),
        ("a\nb\u{7}".into(), "title_chars"),
        ("a\u{202e}".into(), "title_chars"),
        ("a\rb".into(), "title_chars"),
        (long, "title_long"),
        ("t #a #b #c #d #e #f #g #h #i #j #k".into(), "tag_count"),
        (format!("t #{}", "x".repeat(31)), "tag_long"),
    ];
    for (subtasks, want) in &cases {
        let r = save_tt(&storage, with_subs("New", subtasks)).await;
        assert_eq!(code(&r), *want, "new {subtasks:?}");
        let r =
            app::save_task_template(&storage, &kept.id, &with_subs("Kept", subtasks), Some(NOW))
                .await;
        assert_eq!(code(&r), *want, "edit {subtasks:?}");
    }
    // An unknown handle with subtasks is template_gone.
    let r = app::save_task_template(&storage, UNKNOWN, &with_subs("X", "a"), Some(NOW)).await;
    assert_eq!(code(&r), "template_gone");
    assert_eq!(world(&storage).await, before);
}

/// TK015 "Use": the parent and its subtasks are created, linked, in order, open,
/// without dates; the subtasks get their own tags only; the template is unchanged.
#[tokio::test]
async fn using_a_task_template_creates_its_subtasks() {
    let storage = Storage::in_memory();
    let t = save_tt(
        &storage,
        TaskTemplateForm {
            text: "Clean #home",
            due_offset: "2",
            subtasks: "Kitchen #wet\nBath\n<b>Hall</b> #home",
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let id = app::create_task_from_template(&storage, &t.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let rows = made(&storage).await;
    assert_eq!(
        shape(&rows),
        [
            ("Clean", None),
            ("Kitchen", Some("Clean")),
            ("Bath", Some("Clean")),
            ("<b>Hall</b>", Some("Clean")),
        ]
    );
    assert_eq!(id, rows[0].4);
    assert_eq!(rows[0].2.as_deref(), Some("2026-11-10"));
    for r in &rows[1..] {
        assert_eq!((r.2.as_deref(), r.3), (None, false), "{}", r.0);
    }
    assert_eq!(tags_on(&storage, &rows[0].4).await, ["home"]);
    assert_eq!(tags_on(&storage, &rows[1].4).await, ["wet"]);
    assert!(tags_on(&storage, &rows[2].4).await.is_empty());
    assert_eq!(tags_on(&storage, &rows[3].4).await, ["home"]);
    // The detail of the parent lists them in that order.
    let detail = app::get_detail(&storage, &rows[0].4).await.unwrap();
    let listed: Vec<&str> = detail.subtasks.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(listed, ["Kitchen", "Bath", "<b>Hall</b>"]);
    assert_eq!(app::templates(&storage).await.unwrap().tasks, vec![t]);
}

/// TK015-A1, A3: a use is checked once against `task_rate` (a full minute refuses it)
/// and counts every created task towards `task_limit` and `task_total`; a limit reached at a subtask, a new tag of a
/// subtask over `tag_limit` and a stored subtask with 11 tags write nothing.
#[tokio::test]
async fn using_a_task_template_is_all_or_nothing() {
    let storage = Storage::in_memory();
    let t = save_tt(&storage, with_subs("Parent", "a\nb\nc #brandnew"))
        .await
        .unwrap();
    let attempt = |now: i64| app::create_task_from_template(&storage, &t.id, "UTC", Some(now));
    // task_rate: 20 in the last minute, so the minute is full.
    seed_at(&storage, 20, NOW - 10, false).await;
    let before = world(&storage).await;
    assert_eq!(code(&attempt(NOW).await), "task_rate");
    assert_eq!(world(&storage).await, before, "task_rate");
    remove_tasks(&storage).await;
    // 19 leave room for the use, subtasks and all.
    seed_at(&storage, 19, NOW - 10, false).await;
    assert_eq!(code(&attempt(NOW).await), "ok");
    remove_tasks(&storage).await;
    remove_rows(&storage, |book| &mut book.tags, |_| true).await;
    let later = NOW + 3600;
    // task_limit: 497 active; the third subtask would be the 501st.
    seed_at(&storage, 497, NOW - 100_000, false).await;
    let before = world(&storage).await;
    assert_eq!(code(&attempt(later).await), "task_limit");
    assert_eq!(world(&storage).await, before, "task_limit");
    // task_total: 1997 in all, none active.
    edit_tasks(&storage, |task| task.completed_at = Some(time(LONG_AGO))).await;
    seed_at(&storage, 1500, NOW - 100_000, true).await;
    let before = world(&storage).await;
    assert_eq!(code(&attempt(later).await), "task_total");
    assert_eq!(world(&storage).await, before, "task_total");
    remove_tasks(&storage).await;
    // tag_limit: 100 tags; only the last subtask names a new one.
    tags_at(&storage, 100, "g", time(LONG_AGO)).await;
    let before = world(&storage).await;
    assert_eq!(code(&attempt(later).await), "tag_limit");
    assert_eq!(world(&storage).await, before, "tag_limit");
    remove_rows(&storage, |book| &mut book.tags, |_| true).await;
    // A stored template the rules would refuse is checked again at use.
    edit_rows(
        &storage,
        |book| &mut book.task_templates,
        |template| {
            template.subtasks[1] = "t #a #b #c #d #e #f #g #h #i #j #k".into();
        },
    )
    .await;
    let before = world(&storage).await;
    assert_eq!(code(&attempt(later).await), "tag_count");
    assert_eq!(world(&storage).await, before, "tag_count");
}

/// TK015 "Limits: 50 subtasks work": a saved template with 50 subtasks (which
/// "Save as template" also makes from a task with 50 subtasks) can be used.
#[tokio::test]
async fn a_task_template_with_50_subtasks_can_be_used() {
    let storage = Storage::in_memory();
    let t = save_tt(&storage, with_subs("Big", &subs(50)))
        .await
        .unwrap();
    let r = app::create_task_from_template(&storage, &t.id, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "ok");
    let all = tasks(&storage).await;
    let n = all.iter().filter(|(_, task)| task.parent.is_some()).count();
    assert_eq!(n, 50);
}

/// The use is checked once against `task_rate` (the task itself), and its tasks count
/// in the window: a 20-subtask template works in an empty minute, the next use in the
/// same minute is `task_rate` and writes nothing.
#[tokio::test]
async fn a_task_template_use_fits_in_the_task_rate() {
    let storage = Storage::in_memory();
    let small = save_tt(&storage, with_subs("Nineteen", &subs(19)))
        .await
        .unwrap();
    let big = save_tt(&storage, with_subs("Twenty", &subs(20)))
        .await
        .unwrap();
    let r = app::create_task_from_template(&storage, &big.id, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "ok");
    assert_eq!(made(&storage).await.len(), 21);
    let before = world(&storage).await;
    let r = app::create_task_from_template(&storage, &small.id, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "task_rate");
    assert_eq!(world(&storage).await, before);
}

/// TK015 "Save as template" from a task: all its subtasks, checked ones too, in
/// their order, with their tags; the task and its subtasks are unchanged; using it
/// gives open subtasks.
#[tokio::test]
async fn save_task_as_template_takes_its_subtasks() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "Trip #travel",
        ..NewTask::default()
    };
    let parent = create(&storage, &new, Some(NOW - 5000)).await.unwrap();
    // Inserted out of their creation order.
    let third = sub(&storage, &parent, "Charger", 30).await;
    let first_h = sub(&storage, &parent, "Passport", 10).await;
    let second = sub(&storage, &parent, "Socks", 20).await;
    let zoo = old_tag(&storage, "Zoo").await;
    let apple = old_tag(&storage, "apple").await;
    link(&storage, &first_h, &zoo).await;
    link(&storage, &first_h, &apple).await;
    complete_at(&storage, &second, "now").await;
    let _ = third;
    let h = parent;
    let snaps = (
        snapshot(&storage, &h).await,
        snapshot(&storage, &first_h).await,
    );
    let tasks_before = made(&storage).await;
    let saved = app::save_task_as_template(&storage, &h, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(saved.text, "Trip #travel");
    assert_eq!(saved.subtasks, ["Passport #apple #Zoo", "Socks", "Charger"]);
    assert_eq!(
        (
            snapshot(&storage, &h).await,
            snapshot(&storage, &first_h).await
        ),
        snaps
    );
    assert_eq!(made(&storage).await, tasks_before);
    // Using it: the checked one comes back open.
    app::create_task_from_template(&storage, &saved.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let rows = made(&storage).await;
    let old = |row: &Made| tasks_before.iter().any(|before| before.4 == row.4);
    let new_rows: Vec<Made> = rows.into_iter().filter(|row| !old(row)).collect();
    assert_eq!(
        shape(&new_rows),
        [
            ("Trip", None),
            ("Passport", Some("Trip")),
            ("Socks", Some("Trip")),
            ("Charger", Some("Trip")),
        ]
    );
    assert!(new_rows.iter().all(|r| !r.3));
    assert_eq!(tags_on(&storage, &new_rows[1].4).await, ["apple", "Zoo"]);
}

/// TK015 "Save as template": a subtask whose composed text passes 200 characters
/// is `template_text_long` and nothing is saved; a subtask itself has no
/// subtasks; 50 subtasks are saved.
#[tokio::test]
async fn save_task_as_template_with_subtask_limits() {
    let storage = Storage::in_memory();
    let parent = task_at(&storage, "Parent", None, None, 1).await;
    let long = sub(&storage, &parent, &"x".repeat(195), 1).await;
    let short = sub(&storage, &parent, "Short", 2).await;
    let tag = old_tag(&storage, "abcdef").await;
    link(&storage, &long, &tag).await;
    let h = parent;
    let before = world(&storage).await;
    let r = app::save_task_as_template(&storage, &h, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "template_text_long");
    assert_eq!(world(&storage).await, before);
    // From the subtask itself: a template without subtasks.
    let saved = app::save_task_as_template(&storage, &short, "UTC", Some(NOW))
        .await
        .unwrap();
    assert!(saved.subtasks.is_empty());
    // 50 subtasks.
    let other = task_at(&storage, "Fifty", None, None, 2).await;
    super::subtasks::seed_subs(&storage, &other, 50, "s").await;
    let saved = app::save_task_as_template(&storage, &other, "UTC", Some(NOW + 61))
        .await
        .unwrap();
    assert_eq!(saved.subtasks.len(), 50);
    assert_eq!(saved.subtasks[0], "s 1");
    assert_eq!(saved.subtasks[49], "s 50");
}

/// TK015 "Choose tasks": every active task comes with the texts of its subtasks,
/// checked ones too, oldest first; a subtask has none of its own.
#[tokio::test]
async fn task_choices_bring_their_subtasks() {
    let storage = Storage::in_memory();
    let parent = task_at(&storage, "Pack", None, None, 1).await;
    let a = task_at(&storage, "Socks", Some(&parent), None, 3).await;
    task_at(&storage, "Passport", Some(&parent), None, 2).await;
    let tag = old_tag(&storage, "Bag").await;
    link(&storage, &a, &tag).await;
    complete_at(&storage, &a, "now").await;
    let got: Vec<(String, Vec<String>)> = app::task_choices(&storage)
        .await
        .unwrap()
        .into_iter()
        .map(|c| (c.text, c.subtasks))
        .collect();
    assert_eq!(
        got,
        [
            ("Passport".to_owned(), vec![]),
            (
                "Pack".to_owned(),
                vec!["Passport".to_owned(), "Socks #Bag".to_owned()]
            ),
        ]
    );
}

// ---------------------------------------------------------------------------
// Event templates
// ---------------------------------------------------------------------------

/// TK015 "Edit": subtask lines round-trip through the list under their task; an
/// edit that leaves out a task line and its subtasks removes them.
#[tokio::test]
async fn event_template_subtask_lines_round_trip() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    let t = save_et(
        &storage,
        et(
            "Trip",
            "5",
            &trip,
            "",
            "3\tPack\nsub\t\tSocks #bag\nsub\t\t<i>Passport</i>\nduring\t1\tSwim\nsub\t\tTowel",
        ),
    )
    .await
    .unwrap();
    let want = [
        ("Pack", Some(3), "before", false),
        ("Socks #bag", None, "before", true),
        ("<i>Passport</i>", None, "before", true),
        ("Swim", Some(1), "during", false),
        ("Towel", None, "before", true),
    ];
    assert_eq!(lines_of(&t), want);
    assert_eq!(
        lines_of(&app::templates(&storage).await.unwrap().events[0]),
        want
    );
    let form = et(
        "Trip",
        "5",
        &trip,
        "",
        "during\t1\tSwim\nsub\t\tTowel\nsub\t\tGoggles",
    );
    let edited = app::save_event_template(&storage, &t.id, &form, Some(NOW))
        .await
        .unwrap();
    assert_eq!(
        lines_of(&edited),
        [
            ("Swim", Some(1), "during", false),
            ("Towel", None, "before", true),
            ("Goggles", None, "before", true),
        ]
    );
}

/// TK015-A1, A2: every bad subtask line gives its code and writes nothing, new or
/// edited; 50 lines with subtasks are saved, 51 are `template_tasks`.
#[tokio::test]
async fn bad_subtask_lines_write_nothing() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    let fifty = format!("1\tA{}", "\nsub\t\ts".repeat(49));
    let big = save_et(&storage, et("Big", "3", &trip, "", &fifty))
        .await
        .unwrap();
    assert_eq!(big.tasks.len(), 50);
    let kept = save_et(&storage, et("Kept", "3", &trip, "", "1\tA\nsub\t\tb"))
        .await
        .unwrap();
    let before = world(&storage).await;
    let cases: Vec<(String, &str)> = vec![
        ("sub\t\tfirst".into(), "template_subtask"),
        ("sub\t\tfirst\n1\tA".into(), "template_subtask"),
        ("1\tA\nsub\t2\tdays".into(), "template_subtask"),
        ("1\tA\nsub\t0\tzero".into(), "template_subtask"),
        (format!("{fifty}\nsub\t\ts"), "template_tasks"),
        ("1\tA\nsub\t\t".into(), "title_empty"),
        ("1\tA\nsub\t\ta\u{1b}b".into(), "title_chars"),
        ("1\tA\nsub\t\ta\u{2066}b".into(), "title_chars"),
        (
            "1\tA\nsub\t\tt #a #b #c #d #e #f #g #h #i #j #k".into(),
            "tag_count",
        ),
        (format!("1\tA\nsub\t\t{}", "x".repeat(201)), "title_long"),
        ("1\tA\nSUB\t\tb".into(), "event_phase"),
    ];
    for (lines, want) in &cases {
        let r = save_et(&storage, et("New", "3", &trip, "", lines)).await;
        assert_eq!(code(&r), *want, "new {lines:?}");
        let r = app::save_event_template(
            &storage,
            &kept.id,
            &et("Kept", "3", &trip, "", lines),
            Some(NOW),
        )
        .await;
        assert_eq!(code(&r), *want, "edit {lines:?}");
    }
    assert_eq!(world(&storage).await, before);
}

/// TK015 "Use": each subtask line becomes a subtask of the task line before it, in
/// order, with the event's tags and its own, no due date and no phase row.
#[tokio::test]
async fn using_an_event_template_creates_the_subtasks() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    let t = save_et(
        &storage,
        et(
            "Trip",
            "7",
            &trip,
            "",
            "3\tPack\nsub\t\tSocks #bag\nsub\t\tPassport\nduring\t1\tSwim\nsub\t\tTowel\n\tLast",
        ),
    )
    .await
    .unwrap();
    let event = create_event_from(
        &storage,
        &ev("Trip", "2026-12-20", "2026-12-26", &trip, ""),
        Some(&t.id),
        Some(NOW),
    )
    .await
    .unwrap();
    let rows = made(&storage).await;
    assert_eq!(
        shape(&rows),
        [
            ("Pack", None),
            ("Socks", Some("Pack")),
            ("Passport", Some("Pack")),
            ("Swim", None),
            ("Towel", Some("Swim")),
            ("Last", None),
        ]
    );
    let dues: Vec<Option<&str>> = rows.iter().map(|r| r.2.as_deref()).collect();
    assert_eq!(
        dues,
        [
            Some("2026-12-17"),
            None,
            None,
            Some("2026-12-21"),
            None,
            None
        ]
    );
    assert!(rows.iter().all(|r| !r.3));
    assert_eq!(tags_on(&storage, &rows[1].4).await, ["bag", "Trip"]);
    assert_eq!(tags_on(&storage, &rows[2].4).await, ["Trip"]);
    assert_eq!(tags_on(&storage, &rows[4].4).await, ["Trip"]);
    // Phases: only Swim's (during); none for a subtask.
    let phases = phases(&storage).await;
    assert_eq!(
        phases,
        [(event.id.clone(), rows[3].4.clone(), "during".into())]
    );
    // The event lists them all.
    let listed = app::list(
        &storage,
        crate::tasks::views::View::Event(event.id.clone()),
        "UTC",
        Some(NOW),
    )
    .await
    .unwrap();
    assert!(!listed.active.is_empty());
}

/// TK015-A3: with `task_limit`, `task_total`, `tag_limit` or `tag_count` reached at
/// a subtask line, nothing is written: no event, no task, no tag. 49 subtasks under
/// one task line work (the task rate does not apply to event templates).
#[tokio::test]
async fn using_an_event_template_with_subtasks_is_all_or_nothing() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    let mut handles = vec![trip.clone()];
    for i in 0..4 {
        handles.push(old_tag(&storage, &format!("ev{i}")).await);
    }
    let five = handles.join(" ");
    let t = save_et(
        &storage,
        et("T", "3", &trip, "", "1\tParent\nsub\t\ta\nsub\t\tb #newtag"),
    )
    .await
    .unwrap();
    let many = save_et(
        &storage,
        et(
            "Many",
            "3",
            &five,
            "",
            "1\tParent\nsub\t\tok\nsub\t\tt #a #b #c #d #e #f",
        ),
    )
    .await
    .unwrap();
    let form = ev("T", "2026-12-01", "2026-12-03", &trip, "");
    let later = NOW + 10_000;
    let attempt = |now: i64| create_event_from(&storage, &form, Some(t.id.as_str()), Some(now));
    // task_limit: 498 active; `b` would be the 501st.
    seed_at(&storage, 498, NOW - 100_000, false).await;
    let before = world(&storage).await;
    assert_eq!(code(&attempt(later).await), "task_limit");
    assert_eq!(world(&storage).await, before, "task_limit");
    // task_total: 1998 in all.
    edit_tasks(&storage, |task| task.completed_at = Some(time(LONG_AGO))).await;
    seed_at(&storage, 1500, NOW - 100_000, true).await;
    let before = world(&storage).await;
    assert_eq!(code(&attempt(later).await), "task_total");
    assert_eq!(world(&storage).await, before, "task_total");
    remove_tasks(&storage).await;
    // tag_limit: 100 tags with the event's; only `b` names a new one.
    tags_at(&storage, 95, "g", time(LONG_AGO)).await;
    let before = world(&storage).await;
    assert_eq!(code(&attempt(later).await), "tag_limit");
    assert_eq!(world(&storage).await, before, "tag_limit");
    remove_rows(&storage, |book| &mut book.tags, |t| t.name.starts_with('g')).await;
    // tag_count: 5 event tags and 6 of the subtask's own.
    let before = world(&storage).await;
    let r = create_event_from(
        &storage,
        &ev("Many", "2026-12-01", "2026-12-03", &five, ""),
        Some(&many.id),
        Some(later),
    )
    .await;
    assert_eq!(code(&r), "tag_count");
    assert_eq!(world(&storage).await, before, "tag_count");
    // With room it works; 49 subtasks under one line as well.
    assert_eq!(code(&attempt(later).await), "ok");
    let fifty = format!("1\tA{}", "\nsub\t\ts".repeat(49));
    let big = save_et(&storage, et("Big", "3", &trip, "", &fifty))
        .await
        .unwrap();
    let r = create_event_from(
        &storage,
        &ev("Big", "2026-12-05", "2026-12-07", &trip, ""),
        Some(&big.id),
        Some(later + 61),
    )
    .await;
    assert_eq!(code(&r), "ok");
    let all = made(&storage).await;
    let n = all
        .iter()
        .filter(|row| row.1.as_deref() == Some("A"))
        .count();
    assert_eq!(n, 49);
}

/// TK015 "Save as template" from an event: each task is followed by all its
/// subtasks (checked ones too, without the event's tags); a subtask that is part
/// of the event is saved only under its parent; one whose parent isn't part of the
/// event is a task line of its own. Nothing about the tasks changes.
#[tokio::test]
async fn save_event_as_template_takes_the_subtasks() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    let docs = old_tag(&storage, "Docs").await;
    let event = create_event(
        &storage,
        &ev("Holiday", "2026-12-20", "2026-12-26", &trip, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    let pack = task_at(&storage, "Pack", None, Some("2026-12-17"), 1).await;
    let garden = task_at(&storage, "Garden", None, None, 2).await;
    let hotel = task_at(&storage, "Book hotel", None, None, 3).await;
    let passport = task_at(&storage, "Passport", Some(&pack), None, 10).await;
    let socks = task_at(&storage, "Socks", Some(&pack), None, 11).await;
    let charger = task_at(&storage, "Charger", Some(&pack), None, 12).await;
    let water = task_at(&storage, "Water plants", Some(&garden), None, 13).await;
    for id in [&pack, &hotel, &passport, &charger, &water] {
        link(&storage, id, &trip).await;
    }
    link(&storage, &passport, &docs).await;
    complete_at(&storage, &socks, "now").await;
    let before = made(&storage).await;
    let saved = app::save_event_as_template(&storage, &event.id, Some(NOW + 1))
        .await
        .unwrap();
    assert_eq!(
        lines_of(&saved),
        [
            ("Water plants", None, "before", false),
            ("Book hotel", None, "before", false),
            ("Pack", Some(3), "before", false),
            ("Passport #Docs", None, "before", true),
            ("Socks", None, "before", true),
            ("Charger", None, "before", true),
        ]
    );
    assert_eq!(made(&storage).await, before);
    // Using it again rebuilds the same shape.
    let r = create_event_from(
        &storage,
        &ev("Again", "2027-01-10", "2027-01-16", &trip, ""),
        Some(&saved.id),
        Some(NOW + 61),
    )
    .await;
    assert_eq!(code(&r), "ok");
    let rows = made(&storage).await;
    assert_eq!(
        shape(&rows[before.len()..]),
        [
            ("Water plants", None),
            ("Book hotel", None),
            ("Pack", None),
            ("Passport", Some("Pack")),
            ("Socks", Some("Pack")),
            ("Charger", Some("Pack")),
        ]
    );
}

/// TK015-A1 "Save as template" from an event: 50 lines with subtasks are saved,
/// 51 are `template_tasks` and nothing is written.
#[tokio::test]
async fn save_event_as_template_counts_subtasks_in_the_limit() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    let event = create_event(
        &storage,
        &ev("Holiday", "2026-12-20", "2026-12-26", &trip, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    for i in 0..10 {
        let parent = task_at(&storage, &format!("p{i}"), None, None, i).await;
        link(&storage, &parent, &trip).await;
        for j in 0..4 {
            task_at(
                &storage,
                &format!("p{i} s{j}"),
                Some(&parent),
                None,
                100 + i * 10 + j,
            )
            .await;
        }
    }
    let extra = task_at(&storage, "one too many", None, None, 50).await;
    task_at(&storage, "extra sub", Some(&extra), None, 500).await;
    let before = world(&storage).await;
    // The extra task has no Trip tag: its subtask isn't part of the event either.
    let saved = app::save_event_as_template(&storage, &event.id, Some(NOW + 1)).await;
    assert_eq!(code(&saved), "ok");
    assert_eq!(saved.unwrap().tasks.len(), 50);
    app::delete_template(
        &storage,
        &app::templates(&storage).await.unwrap().events[0].id.clone(),
    )
    .await
    .unwrap();
    assert_eq!(world(&storage).await, before);
    link(&storage, &extra, &trip).await;
    let before = world(&storage).await;
    let r = app::save_event_as_template(&storage, &event.id, Some(NOW + 100)).await;
    assert_eq!(code(&r), "template_tasks");
    assert_eq!(world(&storage).await, before);
}

// ---------------------------------------------------------------------------
// Templates without subtasks
// ---------------------------------------------------------------------------

/// TK015: templates without subtasks have none in the list and make none when used.
#[tokio::test]
async fn templates_without_subtasks_make_none() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    save_tt(&storage, with_subs("Old #x", "")).await.unwrap();
    let lines = "\tline 0\n\tline 1";
    save_et(&storage, et("Old trip", "3", &trip, "", lines))
        .await
        .unwrap();
    let list = app::templates(&storage).await.unwrap();
    assert!(list.tasks[0].subtasks.is_empty());
    assert!(list.events[0].tasks.iter().all(|l| !l.subtask));
    app::create_task_from_template(&storage, &list.tasks[0].id, "UTC", Some(NOW))
        .await
        .unwrap();
    create_event_from(
        &storage,
        &ev("Old trip", "2026-12-01", "2026-12-03", &trip, ""),
        Some(&list.events[0].id),
        Some(NOW),
    )
    .await
    .unwrap();
    assert_eq!(
        shape(&made(&storage).await),
        [("Old", None), ("line 0", None), ("line 1", None)]
    );
}
