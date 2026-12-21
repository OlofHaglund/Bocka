//! Database tests for subtasks in templates (TK015), written from
//! `user-stories/TK015-Subtasks-In-Templates.md` and `design/templates.md`
//! "Subtasks in templates": the line rules, saving and editing both kinds,
//! "Save as template" from a task and from an event, using both kinds (linked, in
//! order, open, all or nothing at every limit), the database `CHECK`s and templates
//! saved before the change. HTTP checks are in `http/template_subtasks.rs`, backups
//! in `backup/tests/template_subtasks.rs`.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, link, names_on, snapshot,
    subtasks::sub,
    templates::{code, et, ev, handle_of, old_tag, save_et, save_tt, world},
};
use crate::tasks::{
    event_store::create_event,
    event_store::create_event_from,
    phases::Phase,
    service::{NewTask, create},
    template_store as ts,
    templates::{
        MAX_TEMPLATE_SUBTASKS, TaskTemplateForm, parse_lines, parse_subtasks, validate_line,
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

/// [`world`] plus the subtask rows of task templates, the subtask flags of event
/// template lines and every task's parent: proves that a call wrote nothing.
async fn sworld(pool: &PgPool) -> String {
    let subs: Vec<(i64, i32, String)> = sqlx::query_as(
        "SELECT template_id, position, text FROM task_template_subtasks
          ORDER BY template_id, position",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let flags: Vec<(i64, i32, bool, String)> = sqlx::query_as(
        "SELECT template_id, position, subtask, phase FROM event_template_tasks
          ORDER BY template_id, position",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let parents: Vec<(i64, Option<i64>)> =
        sqlx::query_as("SELECT id, parent_id FROM tasks ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap();
    format!("{} {subs:?} {flags:?} {parents:?}", world(pool).await)
}

/// The tag names on a task, sorted ignoring case.
async fn tags_on(pool: &PgPool, handle: &str) -> Vec<String> {
    let mut names = names_on(pool, handle).await;
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// One task as read back: title, parent title, due date, completed, handle.
type Made = (String, Option<String>, Option<String>, bool, String);

/// Every task in creation order (id): title, parent's title, due, completed,
/// handle.
async fn made(pool: &PgPool) -> Vec<Made> {
    sqlx::query_as(
        "SELECT t.title, p.title, t.due_date::text, t.completed_at IS NOT NULL,
                t.public_id::text
           FROM tasks t LEFT JOIN tasks p ON p.id = t.parent_id ORDER BY t.id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// (title, parent title) of every task in creation order.
fn shape(rows: &[Made]) -> Vec<(&str, Option<&str>)> {
    rows.iter()
        .map(|r| (r.0.as_str(), r.1.as_deref()))
        .collect()
}

/// Inserts a task directly, created `k` minutes after 2026-01-01, with an optional
/// parent and due date; returns its id.
async fn task_at(
    pool: &PgPool,
    title: &str,
    parent: Option<i64>,
    due: Option<&str>,
    k: i32,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO tasks (title, parent_id, due_date, created_at)
         VALUES ($1, $2, $3::date, '2026-01-01'::timestamptz + $4 * interval '1 minute')
         RETURNING id",
    )
    .bind(title)
    .bind(parent)
    .bind(due)
    .bind(k)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Inserts `n` tasks directly with `created_at` = `at` (Unix seconds).
async fn seed_at(pool: &PgPool, n: i64, at: i64, completed: bool) {
    sqlx::query(
        "INSERT INTO tasks (title, created_at, completed_at)
         SELECT 'seed ' || g, to_timestamp($2::bigint),
                CASE WHEN $3 THEN '2020-01-02'::timestamptz END
           FROM generate_series(1, $1::bigint) g",
    )
    .bind(n)
    .bind(at)
    .bind(completed)
    .execute(pool)
    .await
    .unwrap();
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
#[sqlx::test]
async fn task_template_subtasks_round_trip_and_edit(pool: PgPool) {
    let t = save_tt(
        &pool,
        with_subs("Clean #home", "Kitchen #wet\nBath\n<b>Hall</b>"),
    )
    .await
    .unwrap();
    assert_eq!(t.subtasks, ["Kitchen #wet", "Bath", "<b>Hall</b>"]);
    assert_eq!(ts::list(&pool).await.unwrap().tasks, vec![t.clone()]);
    let form = TaskTemplateForm {
        text: "Clean #home",
        subtasks: "Bath\nAttic #dust",
        ..Default::default()
    };
    let edited = ts::save_task_template(&pool, &t.id, &form, Some(NOW))
        .await
        .unwrap();
    assert_eq!(edited.subtasks, ["Bath", "Attic #dust"]);
    assert_eq!(
        ts::list(&pool).await.unwrap().tasks[0].subtasks,
        ["Bath", "Attic #dust"]
    );
    let none = ts::save_task_template(&pool, &t.id, &with_subs("Clean", ""), Some(NOW + 1))
        .await
        .unwrap();
    assert!(none.subtasks.is_empty());
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM task_template_subtasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    // Deleting the template deletes its subtask rows.
    let again = ts::save_task_template(&pool, &t.id, &with_subs("Clean", "a\nb"), Some(NOW + 2))
        .await
        .unwrap();
    assert_eq!(again.subtasks.len(), 2);
    ts::delete_template(&pool, &t.id).await.unwrap();
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM task_template_subtasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
}

/// TK015-A1, A2: 50 subtasks are saved; 51 and every bad value give their code and
/// write nothing, for a new template and for an edit (the old subtasks stay).
#[sqlx::test]
async fn bad_task_template_subtasks_write_nothing(pool: PgPool) {
    let fifty = subs(50);
    let t = save_tt(&pool, with_subs("Big", &fifty)).await.unwrap();
    assert_eq!(t.subtasks.len(), 50);
    let kept = save_tt(&pool, with_subs("Kept", "one\ntwo")).await.unwrap();
    let before = sworld(&pool).await;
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
        let r = save_tt(&pool, with_subs("New", subtasks)).await;
        assert_eq!(code(&r), *want, "new {subtasks:?}");
        let r =
            ts::save_task_template(&pool, &kept.id, &with_subs("Kept", subtasks), Some(NOW)).await;
        assert_eq!(code(&r), *want, "edit {subtasks:?}");
    }
    // An unknown handle with subtasks is template_gone.
    let r = ts::save_task_template(&pool, UNKNOWN, &with_subs("X", "a"), Some(NOW)).await;
    assert_eq!(code(&r), "template_gone");
    assert_eq!(sworld(&pool).await, before);
}

/// TK015 "Use": the parent and its subtasks are created, linked, in order, open,
/// without dates; the subtasks get their own tags only; the template is unchanged.
#[sqlx::test]
async fn using_a_task_template_creates_its_subtasks(pool: PgPool) {
    let t = save_tt(
        &pool,
        TaskTemplateForm {
            text: "Clean #home",
            due_offset: "2",
            subtasks: "Kitchen #wet\nBath\n<b>Hall</b> #home",
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let id = ts::create_task_from_template(&pool, &t.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let rows = made(&pool).await;
    assert_eq!(
        shape(&rows),
        [
            ("Clean", None),
            ("Kitchen", Some("Clean")),
            ("Bath", Some("Clean")),
            ("<b>Hall</b>", Some("Clean")),
        ]
    );
    assert_eq!(handle_of(&pool, id).await, rows[0].4);
    assert_eq!(rows[0].2.as_deref(), Some("2026-11-10"));
    for r in &rows[1..] {
        assert_eq!((r.2.as_deref(), r.3), (None, false), "{}", r.0);
    }
    assert_eq!(tags_on(&pool, &rows[0].4).await, ["home"]);
    assert_eq!(tags_on(&pool, &rows[1].4).await, ["wet"]);
    assert!(tags_on(&pool, &rows[2].4).await.is_empty());
    assert_eq!(tags_on(&pool, &rows[3].4).await, ["home"]);
    // The detail of the parent lists them in that order.
    let detail = crate::tasks::edit::get_detail(&pool, &rows[0].4)
        .await
        .unwrap();
    let listed: Vec<&str> = detail.subtasks.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(listed, ["Kitchen", "Bath", "<b>Hall</b>"]);
    assert_eq!(ts::list(&pool).await.unwrap().tasks, vec![t]);
}

/// TK015-A1, A3: a use is checked once against `task_rate` (a full minute refuses it)
/// and counts every created task towards `task_limit` and `task_total`; a limit reached at a subtask, a new tag of a
/// subtask over `tag_limit` and a stored subtask with 11 tags write nothing.
#[sqlx::test]
async fn using_a_task_template_is_all_or_nothing(pool: PgPool) {
    let t = save_tt(&pool, with_subs("Parent", "a\nb\nc #brandnew"))
        .await
        .unwrap();
    let attempt = |now: i64| ts::create_task_from_template(&pool, &t.id, "UTC", Some(now));
    // task_rate: 20 in the last minute, so the minute is full.
    seed_at(&pool, 20, NOW - 10, false).await;
    let before = sworld(&pool).await;
    assert_eq!(code(&attempt(NOW).await), "task_rate");
    assert_eq!(sworld(&pool).await, before, "task_rate");
    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    // 19 leave room for the use, subtasks and all.
    seed_at(&pool, 19, NOW - 10, false).await;
    assert_eq!(code(&attempt(NOW).await), "ok");
    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM tags")
        .execute(&pool)
        .await
        .unwrap();
    let later = NOW + 3600;
    // task_limit: 497 active; the third subtask would be the 501st.
    seed_at(&pool, 497, NOW - 100_000, false).await;
    let before = sworld(&pool).await;
    assert_eq!(code(&attempt(later).await), "task_limit");
    assert_eq!(sworld(&pool).await, before, "task_limit");
    // task_total: 1997 in all, none active.
    sqlx::query("UPDATE tasks SET completed_at = '2020-01-02'")
        .execute(&pool)
        .await
        .unwrap();
    seed_at(&pool, 1500, NOW - 100_000, true).await;
    let before = sworld(&pool).await;
    assert_eq!(code(&attempt(later).await), "task_total");
    assert_eq!(sworld(&pool).await, before, "task_total");
    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    // tag_limit: 100 tags; only the last subtask names a new one.
    sqlx::query(
        "INSERT INTO tags (name, name_key, created_at)
         SELECT 'g' || g, 'g' || g, '2020-01-01' FROM generate_series(1, 100) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = sworld(&pool).await;
    assert_eq!(code(&attempt(later).await), "tag_limit");
    assert_eq!(sworld(&pool).await, before, "tag_limit");
    sqlx::query("DELETE FROM tags")
        .execute(&pool)
        .await
        .unwrap();
    // A stored row the rules would refuse is checked again at use.
    sqlx::query(
        "UPDATE task_template_subtasks SET text = 't #a #b #c #d #e #f #g #h #i #j #k'
          WHERE position = 1",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = sworld(&pool).await;
    assert_eq!(code(&attempt(later).await), "tag_count");
    assert_eq!(sworld(&pool).await, before, "tag_count");
}

/// TK015 "Limits: 50 subtasks work": a saved template with 50 subtasks (which
/// "Save as template" also makes from a task with 50 subtasks) can be used.
#[sqlx::test]
async fn a_task_template_with_50_subtasks_can_be_used(pool: PgPool) {
    let t = save_tt(&pool, with_subs("Big", &subs(50))).await.unwrap();
    let r = ts::create_task_from_template(&pool, &t.id, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "ok");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE parent_id IS NOT NULL")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 50);
}

/// The use is checked once against `task_rate` (the task itself), and its tasks count
/// in the window: a 20-subtask template works in an empty minute, the next use in the
/// same minute is `task_rate` and writes nothing.
#[sqlx::test]
async fn a_task_template_use_fits_in_the_task_rate(pool: PgPool) {
    let small = save_tt(&pool, with_subs("Nineteen", &subs(19)))
        .await
        .unwrap();
    let big = save_tt(&pool, with_subs("Twenty", &subs(20)))
        .await
        .unwrap();
    let r = ts::create_task_from_template(&pool, &big.id, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "ok");
    assert_eq!(made(&pool).await.len(), 21);
    let before = sworld(&pool).await;
    let r = ts::create_task_from_template(&pool, &small.id, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "task_rate");
    assert_eq!(sworld(&pool).await, before);
}

/// TK015 "Save as template" from a task: all its subtasks, checked ones too, in
/// their order, with their tags; the task and its subtasks are unchanged; using it
/// gives open subtasks.
#[sqlx::test]
async fn save_task_as_template_takes_its_subtasks(pool: PgPool) {
    let new = NewTask {
        title: "Trip #travel",
        ..NewTask::default()
    };
    let parent = create(&pool, &new, Some(NOW - 5000)).await.unwrap();
    // Inserted out of their creation order.
    let (third, _) = sub(&pool, parent, "Charger", 30).await;
    let (first, first_h) = sub(&pool, parent, "Passport", 10).await;
    let (second, _) = sub(&pool, parent, "Socks", 20).await;
    let (zoo, _) = old_tag(&pool, "Zoo").await;
    let (apple, _) = old_tag(&pool, "apple").await;
    link(&pool, first, zoo).await;
    link(&pool, first, apple).await;
    sqlx::query("UPDATE tasks SET completed_at = now() WHERE id = $1")
        .bind(second)
        .execute(&pool)
        .await
        .unwrap();
    let _ = third;
    let h = handle_of(&pool, parent).await;
    let snaps = (snapshot(&pool, &h).await, snapshot(&pool, &first_h).await);
    let tasks_before = made(&pool).await;
    let saved = ts::save_task_as_template(&pool, &h, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(saved.text, "Trip #travel");
    assert_eq!(saved.subtasks, ["Passport #apple #Zoo", "Socks", "Charger"]);
    assert_eq!(
        (snapshot(&pool, &h).await, snapshot(&pool, &first_h).await),
        snaps
    );
    assert_eq!(made(&pool).await, tasks_before);
    // Using it: the checked one comes back open.
    ts::create_task_from_template(&pool, &saved.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let rows = made(&pool).await;
    let new_rows = &rows[tasks_before.len()..];
    assert_eq!(
        shape(new_rows),
        [
            ("Trip", None),
            ("Passport", Some("Trip")),
            ("Socks", Some("Trip")),
            ("Charger", Some("Trip")),
        ]
    );
    assert!(new_rows.iter().all(|r| !r.3));
    assert_eq!(tags_on(&pool, &new_rows[1].4).await, ["apple", "Zoo"]);
}

/// TK015 "Save as template": a subtask whose composed text passes 200 characters
/// is `template_text_long` and nothing is saved; a subtask itself has no
/// subtasks; 50 subtasks are saved.
#[sqlx::test]
async fn save_task_as_template_with_subtask_limits(pool: PgPool) {
    let parent = task_at(&pool, "Parent", None, None, 1).await;
    let (long, _) = sub(&pool, parent, &"x".repeat(195), 1).await;
    let (short, _) = sub(&pool, parent, "Short", 2).await;
    let (tag, _) = old_tag(&pool, "abcdef").await;
    link(&pool, long, tag).await;
    let h = handle_of(&pool, parent).await;
    let before = sworld(&pool).await;
    let r = ts::save_task_as_template(&pool, &h, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "template_text_long");
    assert_eq!(sworld(&pool).await, before);
    // From the subtask itself: a template without subtasks.
    let saved = ts::save_task_as_template(&pool, &handle_of(&pool, short).await, "UTC", Some(NOW))
        .await
        .unwrap();
    assert!(saved.subtasks.is_empty());
    // 50 subtasks.
    let other = task_at(&pool, "Fifty", None, None, 2).await;
    super::subtasks::seed_subs(&pool, other, 50, "s").await;
    let saved =
        ts::save_task_as_template(&pool, &handle_of(&pool, other).await, "UTC", Some(NOW + 61))
            .await
            .unwrap();
    assert_eq!(saved.subtasks.len(), 50);
    assert_eq!(saved.subtasks[0], "s 1");
    assert_eq!(saved.subtasks[49], "s 50");
}

/// TK015 "Choose tasks": every active task comes with the texts of its subtasks,
/// checked ones too, oldest first; a subtask has none of its own.
#[sqlx::test]
async fn task_choices_bring_their_subtasks(pool: PgPool) {
    let parent = task_at(&pool, "Pack", None, None, 1).await;
    let a = task_at(&pool, "Socks", Some(parent), None, 3).await;
    task_at(&pool, "Passport", Some(parent), None, 2).await;
    let (tag, _) = old_tag(&pool, "Bag").await;
    link(&pool, a, tag).await;
    sqlx::query("UPDATE tasks SET completed_at = now() WHERE id = $1")
        .bind(a)
        .execute(&pool)
        .await
        .unwrap();
    let got: Vec<(String, Vec<String>)> = ts::task_choices(&pool)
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
#[sqlx::test]
async fn event_template_subtask_lines_round_trip(pool: PgPool) {
    let (_, trip) = old_tag(&pool, "Trip").await;
    let t = save_et(
        &pool,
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
    assert_eq!(lines_of(&ts::list(&pool).await.unwrap().events[0]), want);
    let form = et(
        "Trip",
        "5",
        &trip,
        "",
        "during\t1\tSwim\nsub\t\tTowel\nsub\t\tGoggles",
    );
    let edited = ts::save_event_template(&pool, &t.id, &form, Some(NOW))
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
#[sqlx::test]
async fn bad_subtask_lines_write_nothing(pool: PgPool) {
    let (_, trip) = old_tag(&pool, "Trip").await;
    let fifty = format!("1\tA{}", "\nsub\t\ts".repeat(49));
    let big = save_et(&pool, et("Big", "3", &trip, "", &fifty))
        .await
        .unwrap();
    assert_eq!(big.tasks.len(), 50);
    let kept = save_et(&pool, et("Kept", "3", &trip, "", "1\tA\nsub\t\tb"))
        .await
        .unwrap();
    let before = sworld(&pool).await;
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
        let r = save_et(&pool, et("New", "3", &trip, "", lines)).await;
        assert_eq!(code(&r), *want, "new {lines:?}");
        let r = ts::save_event_template(
            &pool,
            &kept.id,
            &et("Kept", "3", &trip, "", lines),
            Some(NOW),
        )
        .await;
        assert_eq!(code(&r), *want, "edit {lines:?}");
    }
    assert_eq!(sworld(&pool).await, before);
}

/// TK015 "Use": each subtask line becomes a subtask of the task line before it, in
/// order, with the event's tags and its own, no due date and no phase row.
#[sqlx::test]
async fn using_an_event_template_creates_the_subtasks(pool: PgPool) {
    let (_, trip) = old_tag(&pool, "Trip").await;
    let t = save_et(
        &pool,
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
        &pool,
        &ev("Trip", "2026-12-20", "2026-12-26", &trip, ""),
        Some(&t.id),
        Some(NOW),
    )
    .await
    .unwrap();
    let rows = made(&pool).await;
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
    assert_eq!(tags_on(&pool, &rows[1].4).await, ["bag", "Trip"]);
    assert_eq!(tags_on(&pool, &rows[2].4).await, ["Trip"]);
    assert_eq!(tags_on(&pool, &rows[4].4).await, ["Trip"]);
    // Phase rows: only Swim's (during); none for a subtask.
    let phases: Vec<(String, String)> = sqlx::query_as(
        "SELECT t.title, p.phase FROM event_task_phases p JOIN tasks t ON t.id = p.task_id
          ORDER BY t.id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(phases, [("Swim".to_owned(), "during".to_owned())]);
    // The event lists them all.
    let listed = crate::tasks::list::list(
        &pool,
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
#[sqlx::test]
async fn using_an_event_template_with_subtasks_is_all_or_nothing(pool: PgPool) {
    let (_, trip) = old_tag(&pool, "Trip").await;
    let mut handles = vec![trip.clone()];
    for i in 0..4 {
        handles.push(old_tag(&pool, &format!("ev{i}")).await.1);
    }
    let five = handles.join(" ");
    let t = save_et(
        &pool,
        et("T", "3", &trip, "", "1\tParent\nsub\t\ta\nsub\t\tb #newtag"),
    )
    .await
    .unwrap();
    let many = save_et(
        &pool,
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
    let attempt = |now: i64| create_event_from(&pool, &form, Some(t.id.as_str()), Some(now));
    // task_limit: 498 active; `b` would be the 501st.
    seed_at(&pool, 498, NOW - 100_000, false).await;
    let before = sworld(&pool).await;
    assert_eq!(code(&attempt(later).await), "task_limit");
    assert_eq!(sworld(&pool).await, before, "task_limit");
    // task_total: 1998 in all.
    sqlx::query("UPDATE tasks SET completed_at = '2020-01-02'")
        .execute(&pool)
        .await
        .unwrap();
    seed_at(&pool, 1500, NOW - 100_000, true).await;
    let before = sworld(&pool).await;
    assert_eq!(code(&attempt(later).await), "task_total");
    assert_eq!(sworld(&pool).await, before, "task_total");
    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    // tag_limit: 100 tags with the event's; only `b` names a new one.
    sqlx::query(
        "INSERT INTO tags (name, name_key, created_at)
         SELECT 'g' || g, 'g' || g, '2020-01-01' FROM generate_series(1, 95) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = sworld(&pool).await;
    assert_eq!(code(&attempt(later).await), "tag_limit");
    assert_eq!(sworld(&pool).await, before, "tag_limit");
    sqlx::query("DELETE FROM tags WHERE name LIKE 'g%'")
        .execute(&pool)
        .await
        .unwrap();
    // tag_count: 5 event tags and 6 of the subtask's own.
    let before = sworld(&pool).await;
    let r = create_event_from(
        &pool,
        &ev("Many", "2026-12-01", "2026-12-03", &five, ""),
        Some(&many.id),
        Some(later),
    )
    .await;
    assert_eq!(code(&r), "tag_count");
    assert_eq!(sworld(&pool).await, before, "tag_count");
    // With room it works; 49 subtasks under one line as well.
    assert_eq!(code(&attempt(later).await), "ok");
    let fifty = format!("1\tA{}", "\nsub\t\ts".repeat(49));
    let big = save_et(&pool, et("Big", "3", &trip, "", &fifty))
        .await
        .unwrap();
    let r = create_event_from(
        &pool,
        &ev("Big", "2026-12-05", "2026-12-07", &trip, ""),
        Some(&big.id),
        Some(later + 61),
    )
    .await;
    assert_eq!(code(&r), "ok");
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tasks s JOIN tasks p ON p.id = s.parent_id WHERE p.title = 'A'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 49);
}

/// TK015 "Save as template" from an event: each task is followed by all its
/// subtasks (checked ones too, without the event's tags); a subtask that is part
/// of the event is saved only under its parent; one whose parent isn't part of the
/// event is a task line of its own. Nothing about the tasks changes.
#[sqlx::test]
async fn save_event_as_template_takes_the_subtasks(pool: PgPool) {
    let (trip_id, trip) = old_tag(&pool, "Trip").await;
    let (docs, _) = old_tag(&pool, "Docs").await;
    let event = create_event(
        &pool,
        &ev("Holiday", "2026-12-20", "2026-12-26", &trip, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    let pack = task_at(&pool, "Pack", None, Some("2026-12-17"), 1).await;
    let garden = task_at(&pool, "Garden", None, None, 2).await;
    let hotel = task_at(&pool, "Book hotel", None, None, 3).await;
    let passport = task_at(&pool, "Passport", Some(pack), None, 10).await;
    let socks = task_at(&pool, "Socks", Some(pack), None, 11).await;
    let charger = task_at(&pool, "Charger", Some(pack), None, 12).await;
    let water = task_at(&pool, "Water plants", Some(garden), None, 13).await;
    for id in [pack, hotel, passport, charger, water] {
        link(&pool, id, trip_id).await;
    }
    link(&pool, passport, docs).await;
    sqlx::query("UPDATE tasks SET completed_at = now() WHERE id = $1")
        .bind(socks)
        .execute(&pool)
        .await
        .unwrap();
    let before = made(&pool).await;
    let saved = ts::save_event_as_template(&pool, &event.id, Some(NOW + 1))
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
    assert_eq!(made(&pool).await, before);
    // Using it again rebuilds the same shape.
    let r = create_event_from(
        &pool,
        &ev("Again", "2027-01-10", "2027-01-16", &trip, ""),
        Some(&saved.id),
        Some(NOW + 61),
    )
    .await;
    assert_eq!(code(&r), "ok");
    let rows = made(&pool).await;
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
#[sqlx::test]
async fn save_event_as_template_counts_subtasks_in_the_limit(pool: PgPool) {
    let (trip_id, trip) = old_tag(&pool, "Trip").await;
    let event = create_event(
        &pool,
        &ev("Holiday", "2026-12-20", "2026-12-26", &trip, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    for i in 0..10 {
        let parent = task_at(&pool, &format!("p{i}"), None, None, i).await;
        link(&pool, parent, trip_id).await;
        for j in 0..4 {
            task_at(
                &pool,
                &format!("p{i} s{j}"),
                Some(parent),
                None,
                100 + i * 10 + j,
            )
            .await;
        }
    }
    let extra = task_at(&pool, "one too many", None, None, 50).await;
    task_at(&pool, "extra sub", Some(extra), None, 500).await;
    let before = sworld(&pool).await;
    // The extra task has no Trip tag: its subtask isn't part of the event either.
    let saved = ts::save_event_as_template(&pool, &event.id, Some(NOW + 1)).await;
    assert_eq!(code(&saved), "ok");
    assert_eq!(saved.unwrap().tasks.len(), 50);
    ts::delete_template(&pool, &ts::list(&pool).await.unwrap().events[0].id.clone())
        .await
        .unwrap();
    assert_eq!(sworld(&pool).await, before);
    link(&pool, extra, trip_id).await;
    let before = sworld(&pool).await;
    let r = ts::save_event_as_template(&pool, &event.id, Some(NOW + 100)).await;
    assert_eq!(code(&r), "template_tasks");
    assert_eq!(sworld(&pool).await, before);
}

// ---------------------------------------------------------------------------
// Second layer and older templates
// ---------------------------------------------------------------------------

/// TK015-A2 "Second layer": the database refuses subtask rows the rules would
/// refuse.
#[sqlx::test]
async fn the_database_refuses_bad_subtask_rows(pool: PgPool) {
    let tt_id: i64 =
        sqlx::query_scalar("INSERT INTO task_templates (text) VALUES ('ok') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
    let et_id: i64 = sqlx::query_scalar(
        "INSERT INTO event_templates (name, name_key, length_days) VALUES ('Ok', 'ok', 3) RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO task_template_subtasks (template_id, position, text) VALUES ({tt_id}, 0, 'a');
         INSERT INTO event_template_tasks (template_id, position, text) VALUES ({et_id}, 0, 'a')"
    )))
    .execute(&pool)
    .await
    .unwrap();
    let long = "x".repeat(201);
    let bad = [
        format!("INSERT INTO task_template_subtasks VALUES ({tt_id}, -1, 'a')"),
        format!("INSERT INTO task_template_subtasks VALUES ({tt_id}, 50, 'a')"),
        format!("INSERT INTO task_template_subtasks VALUES ({tt_id}, 1, '')"),
        format!("INSERT INTO task_template_subtasks VALUES ({tt_id}, 1, '{long}')"),
        format!("INSERT INTO task_template_subtasks VALUES ({tt_id}, 0, 'dup')"),
        format!("INSERT INTO task_template_subtasks VALUES ({tt_id}, 1, NULL)"),
        "INSERT INTO task_template_subtasks VALUES (999999, 1, 'a')".into(),
        format!(
            "INSERT INTO event_template_tasks (template_id, position, text, subtask)
             VALUES ({et_id}, 1, 's', NULL)"
        ),
        "INSERT INTO event_templates (name, name_key, length_days) VALUES ('F', 'f', 3);
         INSERT INTO event_template_tasks (template_id, position, text, subtask)
         SELECT id, 0, 'first', true FROM event_templates WHERE name = 'F'"
            .into(),
        format!(
            "INSERT INTO event_template_tasks (template_id, position, text, days_before, subtask)
             VALUES ({et_id}, 1, 's', 2, true)"
        ),
        format!(
            "INSERT INTO event_template_tasks (template_id, position, text, phase, subtask)
             VALUES ({et_id}, 1, 's', 'during', true)"
        ),
        format!("UPDATE event_template_tasks SET subtask = true WHERE template_id = {et_id}"),
    ];
    for sql in &bad {
        let mut tx = pool.begin().await.unwrap();
        let r = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()))
            .execute(&mut *tx)
            .await;
        assert!(r.is_err(), "accepted: {sql}");
    }
    // The good ones, and the cascade.
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO task_template_subtasks VALUES ({tt_id}, 49, '{}');
         INSERT INTO event_template_tasks (template_id, position, text, subtask)
         VALUES ({et_id}, 1, 's', true)",
        "x".repeat(200)
    )))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM task_templates")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM event_templates")
        .execute(&pool)
        .await
        .unwrap();
    let left: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM task_template_subtasks),
                (SELECT count(*) FROM event_template_tasks)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, (0, 0));
}

/// TK015 "Templates saved before this change still work and have no subtasks":
/// rows written without the new column and table read and use as before.
#[sqlx::test]
async fn templates_saved_before_have_no_subtasks(pool: PgPool) {
    let (trip_id, trip) = old_tag(&pool, "Trip").await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO task_templates (text, due_offset, created_at) VALUES ('Old #x', 1, '2020-01-01');
         INSERT INTO event_templates (name, name_key, length_days, created_at)
         VALUES ('Old trip', 'old trip', 3, '2020-01-01');
         INSERT INTO event_template_tags (template_id, tag_id)
         SELECT id, {trip_id} FROM event_templates;
         INSERT INTO event_template_tasks (template_id, position, text, days_before)
         SELECT id, p, 'line ' || p, NULL FROM event_templates, generate_series(0, 1) p"
    )))
    .execute(&pool)
    .await
    .unwrap();
    let list = ts::list(&pool).await.unwrap();
    assert!(list.tasks[0].subtasks.is_empty());
    assert!(list.events[0].tasks.iter().all(|l| !l.subtask));
    ts::create_task_from_template(&pool, &list.tasks[0].id, "UTC", Some(NOW))
        .await
        .unwrap();
    create_event_from(
        &pool,
        &ev("Old trip", "2026-12-01", "2026-12-03", &trip, ""),
        Some(&list.events[0].id),
        Some(NOW),
    )
    .await
    .unwrap();
    assert_eq!(
        shape(&made(&pool).await),
        [("Old", None), ("line 0", None), ("line 1", None)]
    );
}
