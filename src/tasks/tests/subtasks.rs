//! Database tests for subtasks (TK009, `design/subtasks.md`, AS-69), against
//! `subtask_store::create`, `service::set_completed_with`, `list::list`,
//! `edit::get_detail` and `edit::update_dates`, `delete` and undo, and the
//! migration's constraint and triggers. HTTP checks (Origin, session, status
//! codes, rendering) are in `http/subtasks.rs`, backups in
//! `backup/tests/subtasks.rs`. Expected values are the validation checks and abuse
//! cases of `user-stories/TK009-Subtask.md`.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, active_count, add, bounded, complete_at, count, handle_of, insert_tag, link,
    names_on, seed, seed_completed, tag_count,
};
use crate::tasks::{
    api::{TaskRef, TaskView},
    delete::{delete_task, undo_delete_task},
    edit::{get_detail, update_dates},
    error::TaskError,
    list::list,
    recurrence::RecurFields,
    service::{Check, NewTask, create as create_task, set_completed_with},
    subtask_store::create as create_subtask,
    views::View,
};

/// The error code of a result, `"ok"` for success.
pub(super) fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// A weekly rule on Mondays.
const WEEKLY_MON: RecurFields<'static> = RecurFields {
    recur: "weekly",
    n: "",
    unit: "",
    weekday: "1",
    month: "",
    day: "",
    until: "",
};

/// No rule.
const NO_RULE: RecurFields<'static> = RecurFields {
    recur: "",
    n: "",
    unit: "",
    weekday: "",
    month: "",
    day: "",
    until: "",
};

/// Inserts a subtask of `parent` directly, created an hour ago plus `n` seconds
/// (so `n` orders them oldest first); returns (id, handle).
pub(super) async fn sub(pool: &PgPool, parent: i64, title: &str, n: i64) -> (i64, String) {
    sqlx::query_as(
        "INSERT INTO tasks (title, parent_id, created_at)
         VALUES ($1, $2, now() - interval '1 hour' + $3 * interval '1 second')
         RETURNING id, public_id::text",
    )
    .bind(title)
    .bind(parent)
    .bind(n as f64)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Inserts `n` subtasks of `parent` directly (outside the rate window), titled
/// `{prefix} {i}`.
pub(super) async fn seed_subs(pool: &PgPool, parent: i64, n: i64, prefix: &str) {
    sqlx::query(
        "INSERT INTO tasks (title, parent_id, created_at)
         SELECT $1 || ' ' || g, $2, now() - interval '1 hour' + g * interval '1 second'
           FROM generate_series(1, $3::bigint) AS g",
    )
    .bind(prefix)
    .bind(parent)
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

/// Everything about tasks that a refused call must leave alone: every task with
/// its parent, dates and completion, the rules, and the tag and link counts.
pub(super) async fn dump(pool: &PgPool) -> String {
    type T = (
        i64,
        String,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let tasks: Vec<T> = sqlx::query_as(
        "SELECT id, title, parent_id, due_date::text, start_date::text, completed_at::text
           FROM tasks ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let rules: Vec<(i64, bool)> =
        sqlx::query_as("SELECT task_id, active FROM task_recurrence ORDER BY task_id")
            .fetch_all(pool)
            .await
            .unwrap();
    let counts: (i64, i64) =
        sqlx::query_as("SELECT (SELECT count(*) FROM tags), (SELECT count(*) FROM task_tags)")
            .fetch_one(pool)
            .await
            .unwrap();
    format!("{tasks:?} {rules:?} {counts:?}")
}

/// The internal parent id of the task with this handle.
pub(super) async fn parent_id_of(pool: &PgPool, handle: &str) -> Option<i64> {
    sqlx::query_scalar("SELECT parent_id FROM tasks WHERE public_id = $1::uuid")
        .bind(handle)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Number of tasks whose parent is itself a subtask (must always be 0).
pub(super) async fn two_level_links(pool: &PgPool) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM tasks t JOIN tasks p ON p.id = t.parent_id
          WHERE p.parent_id IS NOT NULL OR t.parent_id = t.id",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// `completed_at` of the task with internal id `id` as text.
async fn completed(pool: &PgPool, id: i64) -> Option<String> {
    sqlx::query_scalar("SELECT completed_at::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// `due_date` of the task with internal id `id` as text.
async fn due(pool: &PgPool, id: i64) -> Option<String> {
    sqlx::query_scalar("SELECT due_date::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Checks (or unchecks) a task at [`NOW`] in `UTC`.
async fn set(
    pool: &PgPool,
    handle: &str,
    completed: bool,
    complete_subtasks: bool,
    shown_due: &str,
    now: i64,
) -> Result<(), TaskError> {
    let check = Check {
        completed,
        complete_subtasks,
        shown_due,
        zone: "UTC",
    };
    set_completed_with(pool, handle, &check, Some(now)).await
}

/// A weekly task due `due` with a rule; returns (id, handle).
pub(super) async fn recurring(pool: &PgPool, title: &str, due: &str) -> (i64, String) {
    let new = NewTask {
        title,
        due,
        start: "",
        tags: "",
        recur: WEEKLY_MON,
        remind: "",
    };
    let id = create_task(pool, &new, Some(NOW)).await.unwrap();
    (id, handle_of(pool, id).await)
}

/// Lists `view` at [`NOW`] in `UTC`.
pub(super) async fn at_now(pool: &PgPool, view: View) -> (Vec<TaskView>, Vec<TaskView>) {
    let l = list(pool, view, "UTC", Some(NOW)).await.unwrap();
    (l.active, l.completed)
}

/// Every handle of a list in the order shown, rows and their subtasks.
pub(super) fn flat(rows: &[TaskView]) -> Vec<String> {
    rows.iter()
        .flat_map(|r| std::iter::once(r.id.clone()).chain(r.subtasks.iter().map(|s| s.id.clone())))
        .collect()
}

/// The titles of a row's subtasks in order.
pub(super) fn sub_titles(row: &TaskView) -> Vec<&str> {
    row.subtasks.iter().map(|s| s.title.as_str()).collect()
}

/// The row with this handle at the top level of a list.
pub(super) fn top<'a>(rows: &'a [TaskView], handle: &str) -> &'a TaskView {
    rows.iter()
        .find(|r| r.id == handle)
        .unwrap_or_else(|| panic!("no top-level row {handle}"))
}

/// Asserts no handle is listed twice in a list (rows and subtasks together).
pub(super) fn assert_unique(rows: &[TaskView]) {
    let all = flat(rows);
    let mut seen = std::collections::HashSet::new();
    for h in &all {
        assert!(seen.insert(h), "listed twice: {h}");
    }
}

/// TK009: `create_subtask` splits the title into title and tags, gives no dates
/// and no rule, links the parent; the parent's detail lists its subtasks oldest
/// first with their tags, the subtask's detail names its parent.
#[sqlx::test]
async fn create_subtask_with_tags_and_no_dates(pool: PgPool) {
    let (pid, p) = add(&pool, "Parent", Some("2026-11-20"), Some("2026-11-10")).await;
    let first = create_subtask(&pool, &p, "first #Work", Some(NOW))
        .await
        .unwrap();
    assert_eq!(first.title, "first");
    assert!(!first.completed);
    let names: Vec<&str> = first.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Work"]);
    let second = create_subtask(&pool, &p, "second", Some(NOW + 1))
        .await
        .unwrap();
    assert!(second.tags.is_empty());
    let (due, start, parent, rules): (Option<String>, Option<String>, Option<i64>, i64) =
        sqlx::query_as(
            "SELECT due_date::text, start_date::text, parent_id,
                    (SELECT count(*) FROM task_recurrence r WHERE r.task_id = t.id)
               FROM tasks t WHERE public_id = $1::uuid",
        )
        .bind(&first.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!((due, start, parent, rules), (None, None, Some(pid), 0));
    assert_eq!(names_on(&pool, &first.id).await, ["Work"]);
    let d = get_detail(&pool, &p).await.unwrap();
    assert_eq!(d.parent, None);
    let listed: Vec<(&str, &str, bool)> = d
        .subtasks
        .iter()
        .map(|s| (s.id.as_str(), s.title.as_str(), s.completed))
        .collect();
    assert_eq!(
        listed,
        [
            (first.id.as_str(), "first", false),
            (second.id.as_str(), "second", false)
        ]
    );
    assert_eq!(d.subtasks[0].tags, first.tags);
    let s = get_detail(&pool, &first.id).await.unwrap();
    assert_eq!(
        s.parent,
        Some(TaskRef {
            id: p.clone(),
            title: "Parent".into()
        })
    );
    assert!(s.subtasks.is_empty());
    // A completed subtask is still listed in the dialog, marked completed.
    set(&pool, &second.id, true, false, "", NOW + 2)
        .await
        .unwrap();
    let d = get_detail(&pool, &p).await.unwrap();
    assert!(d.subtasks[1].completed);
}

/// TK009-A1: a subtask under a subtask is `subtask_depth`, nothing written.
#[sqlx::test]
async fn create_under_a_subtask_is_subtask_depth(pool: PgPool) {
    let (pid, _) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 1).await;
    let before = dump(&pool).await;
    let r = create_subtask(&pool, &s, "deeper #tag", Some(NOW)).await;
    assert_eq!(code(&r), "subtask_depth");
    assert_eq!(dump(&pool).await, before);
    assert_eq!(two_level_links(&pool).await, 0);
}

/// TK009-A3: the 50th subtask is created, the 51st is `subtask_limit`, nothing
/// written; a completed subtask counts too.
#[sqlx::test]
async fn fifty_first_subtask_is_subtask_limit(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    seed_subs(&pool, pid, 48, "s").await;
    let (done, _) = sub(&pool, pid, "done", 100).await;
    complete_at(&pool, done, "2026-11-01 10:00+00").await;
    create_subtask(&pool, &p, "fiftieth", None).await.unwrap();
    let before = dump(&pool).await;
    let r = create_subtask(&pool, &p, "51st #new", None).await;
    assert_eq!(code(&r), "subtask_limit");
    assert_eq!(dump(&pool).await, before);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE parent_id = $1")
        .bind(pid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 50);
}

/// TK009-A3: subtasks count against every task limit: at 500 active
/// `task_limit`, at 2000 tasks `task_total`, the 21st in a minute `task_rate`;
/// nothing written. The subtask rules come before the limits.
#[sqlx::test]
async fn subtasks_count_against_the_task_limits(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 1).await;
    sqlx::query("UPDATE tasks SET created_at = now() - interval '1 hour'")
        .execute(&pool)
        .await
        .unwrap();
    // 500 active: the parent, its subtask and 498 more.
    seed(&pool, 498, "a").await;
    let before = dump(&pool).await;
    assert_eq!(
        code(&create_subtask(&pool, &p, "x", Some(NOW)).await),
        "task_limit"
    );
    assert_eq!(
        code(&create_subtask(&pool, &s, "x", Some(NOW)).await),
        "subtask_depth"
    );
    assert_eq!(dump(&pool).await, before);
    // 2000 in all.
    seed_completed(&pool, 1500, "c").await;
    assert_eq!(count(&pool).await, 2000);
    let before = dump(&pool).await;
    assert_eq!(
        code(&create_subtask(&pool, &p, "x", Some(NOW)).await),
        "task_total"
    );
    assert_eq!(
        code(&create_subtask(&pool, &s, "x", Some(NOW)).await),
        "subtask_depth"
    );
    assert_eq!(dump(&pool).await, before);
    // The rate: 20 subtasks in a minute, the 21st is refused.
    sqlx::query("DELETE FROM tasks WHERE id <> $1")
        .bind(pid)
        .execute(&pool)
        .await
        .unwrap();
    for i in 0..20 {
        create_subtask(&pool, &p, &format!("r{i}"), None)
            .await
            .unwrap();
    }
    let before = dump(&pool).await;
    assert_eq!(
        code(&create_subtask(&pool, &p, "r21", None).await),
        "task_rate"
    );
    assert_eq!(dump(&pool).await, before);
}

/// TK009-A4: an unknown, malformed (`1`, `abc`, a database id, empty) or deleted
/// parent is `task_gone`, all alike, nothing written.
#[sqlx::test]
async fn unknown_malformed_and_deleted_parents_are_task_gone(pool: PgPool) {
    let (keep_id, _) = add(&pool, "keep", None, None).await;
    let (_, gone) = add(&pool, "gone", None, None).await;
    delete_task(&pool, &gone).await.unwrap();
    let before = dump(&pool).await;
    let db_id = keep_id.to_string();
    for parent in [
        UNKNOWN,
        "1",
        "abc",
        db_id.as_str(),
        "",
        gone.as_str(),
        "'; DROP TABLE tasks;--",
    ] {
        let r = create_subtask(&pool, parent, "child", Some(NOW)).await;
        assert_eq!(code(&r), "task_gone", "{parent:?}");
    }
    assert_eq!(dump(&pool).await, before);
}

/// TK009: the title rules of a create apply: empty, only tags and a control
/// character are refused before anything is written.
#[sqlx::test]
async fn subtask_titles_follow_the_create_rules(pool: PgPool) {
    let (_, p) = add(&pool, "P", None, None).await;
    let before = dump(&pool).await;
    for title in ["", "   ", "#only", "bad\u{7}char"] {
        let r = create_subtask(&pool, &p, title, Some(NOW)).await;
        let c = code(&r);
        assert!(
            c.starts_with("title_") || c.starts_with("tag_"),
            "{title:?}: {c}"
        );
    }
    assert_eq!(dump(&pool).await, before);
}

/// TK009: a parent in a view shows its active subtasks under it, oldest first,
/// also those that do not match the view; a subtask matching a view without its
/// parent is a row with the parent ("in:"); nothing is listed twice; the parent
/// row has the counts (completed/all).
#[sqlx::test]
async fn lists_nest_subtasks_under_their_parent(pool: PgPool) {
    let (home_id, home) = insert_tag(&pool, "home").await;
    let (work_id, work) = insert_tag(&pool, "work").await;
    let (pid, p) = add(&pool, "PARENT", None, None).await;
    link(&pool, pid, home_id).await;
    let (s1, _) = sub(&pool, pid, "S1-plain", 1).await;
    let (s2, h2) = sub(&pool, pid, "S2-work", 2).await;
    link(&pool, s2, work_id).await;
    let (s3, _) = sub(&pool, pid, "S3-home", 3).await;
    link(&pool, s3, home_id).await;
    let (s4, _) = sub(&pool, pid, "S4-done", 4).await;
    complete_at(&pool, s4, "2026-11-01 10:00+00").await;
    let _ = s1; // listed under the parent although it has no tag
    add(&pool, "OTHER", None, None).await;

    for view in [View::All, View::Tag(home.clone())] {
        let (active, _) = at_now(&pool, view.clone()).await;
        assert_unique(&active);
        let row = top(&active, &p);
        assert_eq!(
            sub_titles(row),
            ["S1-plain", "S2-work", "S3-home"],
            "{view:?}"
        );
        assert_eq!((row.subtasks_done, row.subtasks_total), (1, 4), "{view:?}");
        assert_eq!(row.parent, None);
        assert!(row.subtasks.iter().all(|s| s.subtasks.is_empty()));
        // Subtasks carry their own tags.
        assert_eq!(row.subtasks[1].tags[0].name, "work");
        // No subtask at the top level.
        for s in ["S1-plain", "S2-work", "S3-home", "S4-done"] {
            assert!(!active.iter().any(|r| r.title == s), "{view:?} {s}");
        }
    }
    // The work view: S2 alone, with its parent for the "in:" note.
    let (active, _) = at_now(&pool, View::Tag(work)).await;
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, h2);
    assert_eq!(
        active[0].parent,
        Some(TaskRef {
            id: p.clone(),
            title: "PARENT".into()
        })
    );
    assert!(active[0].subtasks.is_empty());
}

/// TK009: the completed-today area nests completed subtasks under a parent that
/// is there; a subtask completed today whose parent is not there is a row with
/// the parent.
#[sqlx::test]
async fn completed_today_area_nests_too(pool: PgPool) {
    let (pid, p) = add(&pool, "DONE-PARENT", None, None).await;
    let (a, _) = sub(&pool, pid, "A", 1).await;
    let (b, _) = sub(&pool, pid, "B", 2).await;
    set(&pool, &p, true, true, "", NOW).await.unwrap();
    let _ = (a, b);
    let (qid, q) = add(&pool, "OPEN-PARENT", None, None).await;
    let (c, hc) = sub(&pool, qid, "C", 3).await;
    sub(&pool, qid, "D", 4).await;
    complete_at(&pool, c, "2026-11-08 11:00+00").await;
    let (active, done) = at_now(&pool, View::All).await;
    assert_unique(&done);
    let row = top(&done, &p);
    assert_eq!(sub_titles(row), ["A", "B"]);
    assert_eq!((row.subtasks_done, row.subtasks_total), (2, 2));
    let alone = top(&done, &hc);
    assert_eq!(
        alone.parent,
        Some(TaskRef {
            id: q.clone(),
            title: "OPEN-PARENT".into()
        })
    );
    // The active list: the open parent with its open subtask only.
    let open = top(&active, &q);
    assert_eq!(sub_titles(open), ["D"]);
    assert_eq!((open.subtasks_done, open.subtasks_total), (1, 2));
    assert!(!active.iter().any(|r| r.id == p));
}

/// TK009-A3: the 500-row cap counts subtasks: 11 parents with 50 subtasks each
/// (561 active tasks, inserted directly) give exactly 500 rows in all, none twice.
#[sqlx::test]
async fn the_row_cap_counts_subtasks(pool: PgPool) {
    for i in 0..11 {
        let (pid, _) = add(&pool, &format!("P{i}"), None, None).await;
        seed_subs(&pool, pid, 50, &format!("p{i}s")).await;
    }
    let (active, _) = at_now(&pool, View::All).await;
    assert_unique(&active);
    assert_eq!(flat(&active).len(), 500);
    assert!(active.iter().all(|r| r.parent.is_none()));
}

/// TK009-A2: checking a parent with an open subtask without the confirmation is
/// `subtask_open` and writes nothing; with it the parent and its open subtasks
/// are completed at the same instant, an already completed subtask keeps its time.
#[sqlx::test]
async fn checking_a_parent_needs_the_confirmation(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    let (a, _) = sub(&pool, pid, "A", 1).await;
    let (b, _) = sub(&pool, pid, "B", 2).await;
    let (old, _) = sub(&pool, pid, "OLD", 3).await;
    complete_at(&pool, old, "2026-11-01 10:00:00+00").await;
    let old_time = completed(&pool, old).await;
    let before = dump(&pool).await;
    assert_eq!(
        code(&set(&pool, &p, true, false, "", NOW).await),
        "subtask_open"
    );
    assert_eq!(dump(&pool).await, before);
    set(&pool, &p, true, true, "", NOW).await.unwrap();
    let t = completed(&pool, pid).await;
    assert!(t.is_some());
    assert_eq!(completed(&pool, a).await, t);
    assert_eq!(completed(&pool, b).await, t);
    assert_eq!(completed(&pool, old).await, old_time);
    // Repeating the confirmed check changes nothing.
    let after = dump(&pool).await;
    set(&pool, &p, true, true, "", NOW + 60).await.unwrap();
    assert_eq!(dump(&pool).await, after);
}

/// TK009: a parent whose subtasks are all completed, or that has none, is
/// checked directly without the confirmation; the flag on a task without
/// subtasks changes nothing else.
#[sqlx::test]
async fn parent_with_only_completed_subtasks_is_checked_directly(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    let (a, _) = sub(&pool, pid, "A", 1).await;
    complete_at(&pool, a, "2026-11-01 10:00+00").await;
    let a_time = completed(&pool, a).await;
    set(&pool, &p, true, false, "", NOW).await.unwrap();
    assert!(completed(&pool, pid).await.is_some());
    assert_eq!(completed(&pool, a).await, a_time);
    let (lone_id, lone) = add(&pool, "LONE", None, None).await;
    set(&pool, &lone, true, true, "", NOW).await.unwrap();
    assert!(completed(&pool, lone_id).await.is_some());
}

/// TK009: unchecking a parent restores only the parent; unchecking a subtask of a
/// completed parent leaves the parent completed; checking that parent again
/// needs the confirmation (AS-69).
#[sqlx::test]
async fn unchecking_changes_only_that_task(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    let (a, ha) = sub(&pool, pid, "A", 1).await;
    let (b, _) = sub(&pool, pid, "B", 2).await;
    set(&pool, &p, true, true, "", NOW).await.unwrap();
    set(&pool, &p, false, false, "", NOW + 1).await.unwrap();
    assert_eq!(completed(&pool, pid).await, None);
    assert!(completed(&pool, a).await.is_some());
    assert!(completed(&pool, b).await.is_some());
    set(&pool, &p, true, false, "", NOW + 2).await.unwrap();
    let p_time = completed(&pool, pid).await;
    set(&pool, &ha, false, false, "", NOW + 3).await.unwrap();
    assert_eq!(completed(&pool, a).await, None);
    assert_eq!(completed(&pool, pid).await, p_time);
    // A completed parent with an unchecked subtask: checking it again is refused.
    let before = dump(&pool).await;
    assert_eq!(
        code(&set(&pool, &p, true, false, "", NOW + 4).await),
        "subtask_open"
    );
    assert_eq!(dump(&pool).await, before);
    // Checking a subtask is like any task.
    set(&pool, &ha, true, false, "", NOW + 5).await.unwrap();
    assert!(completed(&pool, a).await.is_some());
}

/// TK009-A6: a recurring parent: without the confirmation `subtask_open`; with
/// it the occurrence is done, the parent moves on and all subtasks are active
/// again; a stale shown due date changes nothing; undoing the parent's check
/// restores the parent only.
#[sqlx::test]
async fn recurring_parent_reopens_its_subtasks(pool: PgPool) {
    let (pid, p) = recurring(&pool, "R", "2026-11-09").await;
    let s1 = create_subtask(&pool, &p, "s1", Some(NOW)).await.unwrap();
    let s2 = create_subtask(&pool, &p, "s2", Some(NOW + 1))
        .await
        .unwrap();
    set(&pool, &s2.id, true, false, "", NOW + 2).await.unwrap();
    let before = dump(&pool).await;
    assert_eq!(
        code(&set(&pool, &p, true, false, "2026-11-09", NOW + 3).await),
        "subtask_open"
    );
    assert_eq!(dump(&pool).await, before);
    // A stale due date: nothing changes, even with the flag.
    set(&pool, &p, true, true, "2026-11-02", NOW + 3)
        .await
        .unwrap();
    assert_eq!(dump(&pool).await, before);
    set(&pool, &p, true, true, "2026-11-09", NOW + 3)
        .await
        .unwrap();
    assert_eq!(due(&pool, pid).await.as_deref(), Some("2026-11-16"));
    assert_eq!(completed(&pool, pid).await, None);
    for h in [&s1.id, &s2.id] {
        let open: bool =
            sqlx::query_scalar("SELECT completed_at IS NULL FROM tasks WHERE public_id = $1::uuid")
                .bind(h)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(open, "subtask active again");
        assert!(parent_id_of(&pool, h).await.is_some(), "still a subtask");
    }
    // Undo of the check (uncheck the same day): only the parent goes back.
    set(&pool, &s1.id, true, false, "", NOW + 4).await.unwrap();
    let s1_time = sqlx::query_scalar::<_, Option<String>>(
        "SELECT completed_at::text FROM tasks WHERE public_id = $1::uuid",
    )
    .bind(&s1.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    set(&pool, &p, false, false, "", NOW + 5).await.unwrap();
    assert_eq!(due(&pool, pid).await.as_deref(), Some("2026-11-09"));
    let s1_after: Option<String> =
        sqlx::query_scalar("SELECT completed_at::text FROM tasks WHERE public_id = $1::uuid")
            .bind(&s1.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(s1_after, s1_time);
}

/// TK009: when a recurring parent's rule ends (next date past 2100-12-31), the
/// parent is completed like a normal task and so are its open subtasks.
#[sqlx::test]
async fn ended_rule_completes_the_subtasks(pool: PgPool) {
    let new = NewTask {
        title: "END",
        due: "2100-12-27",
        start: "",
        tags: "",
        recur: WEEKLY_MON,
        remind: "",
    };
    let pid = create_task(&pool, &new, Some(NOW)).await.unwrap();
    let p = handle_of(&pool, pid).await;
    let (a, _) = sub(&pool, pid, "A", 1).await;
    set(&pool, &p, true, true, "2100-12-27", NOW).await.unwrap();
    let t = completed(&pool, pid).await;
    assert!(t.is_some(), "rule ended, parent completed");
    assert_eq!(completed(&pool, a).await, t);
}

/// AS-69: reopening a recurring parent's subtasks respects the 500 active
/// tasks: `task_limit`, nothing written.
#[sqlx::test]
async fn reopening_subtasks_respects_the_active_limit(pool: PgPool) {
    let (pid, p) = recurring(&pool, "R", "2026-11-09").await;
    let (a, _) = sub(&pool, pid, "A", 1).await;
    complete_at(&pool, a, "2026-11-08 10:00+00").await;
    seed(&pool, 499, "x").await;
    assert_eq!(active_count(&pool).await, 500);
    let before = dump(&pool).await;
    let r = set(&pool, &p, true, false, "2026-11-09", NOW).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(dump(&pool).await, before);
}

/// TK009: a rule on a subtask (`update_dates`) is `subtask_recur` and changes
/// nothing; dates without a rule are allowed; a parent may have a rule.
#[sqlx::test]
async fn a_rule_on_a_subtask_is_subtask_recur(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 1).await;
    let before = dump(&pool).await;
    let r = update_dates(&pool, &s, "2026-11-09", "", &WEEKLY_MON, "").await;
    assert_eq!(code(&r), "subtask_recur");
    assert_eq!(dump(&pool).await, before);
    let saved = update_dates(&pool, &s, "2026-11-09", "", &NO_RULE, "")
        .await
        .unwrap();
    assert_eq!(saved.due_date.as_deref(), Some("2026-11-09"));
    assert_eq!(saved.recurrence, None);
    update_dates(&pool, &p, "2026-11-09", "", &WEEKLY_MON, "")
        .await
        .unwrap();
}

/// TK009-A6: deleting a parent with 50 tagged subtasks removes them all (and tags
/// only they used); undo brings back the parent and every subtask with its handle,
/// tags, completion and parent link.
#[sqlx::test]
async fn delete_and_undo_of_a_parent_with_fifty_subtasks(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    let (only_id, _) = insert_tag(&pool, "onlysub").await;
    let (shared_id, _) = insert_tag(&pool, "shared").await;
    link(&pool, pid, shared_id).await;
    seed_subs(&pool, pid, 50, "s").await;
    let subs: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, public_id::text FROM tasks WHERE parent_id = $1 ORDER BY id")
            .bind(pid)
            .fetch_all(&pool)
            .await
            .unwrap();
    for (id, _) in &subs {
        link(&pool, *id, only_id).await;
    }
    complete_at(&pool, subs[0].0, "2026-11-01 10:00+00").await;
    add(&pool, "OTHER", None, None).await;
    let before = dump_by_handle(&pool).await;
    let token = delete_task(&pool, &p).await.unwrap();
    assert_eq!(count(&pool).await, 1);
    assert_eq!(tag_count(&pool).await, 0, "unused tags removed");
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(dump_by_handle(&pool).await, before);
    for (_, h) in &subs {
        assert_eq!(names_on(&pool, h).await, ["onlysub"]);
    }
    assert_eq!(names_on(&pool, &p).await, ["shared"]);
    let d = get_detail(&pool, &p).await.unwrap();
    assert_eq!(d.subtasks.len(), 50);
    assert!(d.subtasks[0].completed);
}

/// Tasks keyed by handle: title, parent handle, completion, tags (for undo
/// comparisons, where internal ids change).
async fn dump_by_handle(
    pool: &PgPool,
) -> Vec<(String, String, Option<String>, Option<String>, String)> {
    sqlx::query_as(
        "SELECT t.public_id::text, t.title, p.public_id::text, t.completed_at::text,
                COALESCE((SELECT string_agg(g.name, ',' ORDER BY g.name)
                            FROM task_tags tt JOIN tags g ON g.id = tt.tag_id
                           WHERE tt.task_id = t.id), '')
           FROM tasks t LEFT JOIN tasks p ON p.id = t.parent_id
          ORDER BY t.public_id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// TK009-A6: undo of a parent with subtasks counts every task against the
/// limits: `task_limit` when they do not fit, nothing written, the token stays.
#[sqlx::test]
async fn undo_of_a_parent_counts_its_subtasks(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    seed_subs(&pool, pid, 3, "s").await;
    let token = delete_task(&pool, &p).await.unwrap();
    seed(&pool, 497, "x").await;
    let before = dump(&pool).await;
    let r = undo_delete_task(&pool, &token, None).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(dump(&pool).await, before);
    sqlx::query("DELETE FROM tasks WHERE id IN (SELECT id FROM tasks ORDER BY id DESC LIMIT 1)")
        .execute(&pool)
        .await
        .unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(active_count(&pool).await, 500);
}

/// TK009, AS-69: a subtask deleted alone deletes only it; undo links it to its
/// parent again; when the parent is gone meanwhile, or full, it comes back
/// independent.
#[sqlx::test]
async fn undo_of_a_subtask_deleted_alone(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 1).await;
    let (_, keep) = sub(&pool, pid, "KEEP", 2).await;
    let token = delete_task(&pool, &s).await.unwrap();
    assert_eq!(count(&pool).await, 2);
    assert_eq!(parent_id_of(&pool, &keep).await, Some(pid));
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(parent_id_of(&pool, &s).await, Some(pid));

    // Parent deleted meanwhile: independent.
    let token = delete_task(&pool, &s).await.unwrap();
    let parent_token = delete_task(&pool, &p).await.unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(parent_id_of(&pool, &s).await, None);
    let _ = parent_token;

    // Parent full meanwhile: independent.
    let (qid, _) = add(&pool, "Q", None, None).await;
    let (_, t) = sub(&pool, qid, "T", 1).await;
    let token = delete_task(&pool, &t).await.unwrap();
    seed_subs(&pool, qid, 50, "full").await;
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(parent_id_of(&pool, &t).await, None);
    assert_eq!(two_level_links(&pool).await, 0);

    // Old parent became a subtask meanwhile: independent, still one level.
    let (rid, r) = add(&pool, "R", None, None).await;
    let (_, u) = sub(&pool, rid, "U", 1).await;
    let token = delete_task(&pool, &u).await.unwrap();
    let (top_id, _) = add(&pool, "TOP", None, None).await;
    sqlx::query("UPDATE tasks SET parent_id = $1 WHERE public_id = $2::uuid")
        .bind(top_id)
        .bind(&r)
        .execute(&pool)
        .await
        .unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(parent_id_of(&pool, &u).await, None);
    assert_eq!(two_level_links(&pool).await, 0);
}

/// TK009-A1 (second layer): direct SQL that breaks a rule fails: self parent,
/// a parent that is a subtask, a parent getting a parent, a recurring task
/// becoming a subtask, a rule on a subtask; deleting a parent row deletes its
/// subtasks.
#[sqlx::test]
async fn the_database_refuses_broken_links(pool: PgPool) {
    let (pid, _) = add(&pool, "P", None, None).await;
    let (sid, _) = sub(&pool, pid, "S", 1).await;
    let (xid, _) = add(&pool, "X", None, None).await;
    let (rid, _) = recurring(&pool, "R", "2026-11-09").await;
    let (top_id, _) = add(&pool, "TOP", None, None).await;
    let try_parent = |child: i64, parent: i64| {
        let pool = pool.clone();
        async move {
            sqlx::query("UPDATE tasks SET parent_id = $2 WHERE id = $1")
                .bind(child)
                .bind(parent)
                .execute(&pool)
                .await
        }
    };
    assert!(try_parent(xid, xid).await.is_err(), "self");
    assert!(try_parent(xid, sid).await.is_err(), "parent is a subtask");
    assert!(
        try_parent(pid, top_id).await.is_err(),
        "parent gets a parent"
    );
    assert!(
        try_parent(rid, top_id).await.is_err(),
        "recurring becomes subtask"
    );
    let insert_under_sub = sqlx::query("INSERT INTO tasks (title, parent_id) VALUES ('deep', $1)")
        .bind(sid)
        .execute(&pool)
        .await;
    assert!(insert_under_sub.is_err(), "insert under a subtask");
    let rule = sqlx::query(
        "INSERT INTO task_recurrence (task_id, kind, weekday, anchor)
         VALUES ($1, 'weekly', 1, DATE '2026-11-09')",
    )
    .bind(sid)
    .execute(&pool)
    .await;
    assert!(rule.is_err(), "rule on a subtask");
    assert_eq!(two_level_links(&pool).await, 0);
    sqlx::query("DELETE FROM tasks WHERE id = $1")
        .bind(pid)
        .execute(&pool)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE id = $1")
        .bind(sid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "cascade");
}

/// Waits for every spawned call in order.
pub(super) async fn join(calls: Vec<tokio::task::JoinHandle<String>>) -> Vec<String> {
    let mut out = Vec::new();
    for call in calls {
        out.push(call.await.unwrap());
    }
    out
}

/// TK009-A3: 10 parallel `create_subtask` on a parent with 49 subtasks: exactly
/// one succeeds, the others are `subtask_limit`, no server error, 50 in the end.
#[sqlx::test]
async fn parallel_creates_end_at_fifty(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    seed_subs(&pool, pid, 49, "s").await;
    let calls: Vec<_> = (0..10)
        .map(|i| {
            let (pool, p) = (pool.clone(), p.clone());
            tokio::spawn(
                async move { code(&create_subtask(&pool, &p, &format!("c{i}"), None).await) },
            )
        })
        .collect();
    let results = bounded(join(calls)).await;
    assert_eq!(
        results.iter().filter(|c| *c == "ok").count(),
        1,
        "{results:?}"
    );
    assert!(
        results.iter().all(|c| c == "ok" || c == "subtask_limit"),
        "{results:?}"
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE parent_id = $1")
        .bind(pid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 50);
}

/// TK009-A1: an undo that makes X a subtask again races with `create_subtask`
/// under X: every call ends `task_gone` or `subtask_depth` (or the undo wins),
/// never a server error, and the tree stays one level.
#[sqlx::test]
async fn racing_relink_and_create_stay_one_level(pool: PgPool) {
    for round in 0..5 {
        let (pid, _) = add(&pool, &format!("P{round}"), None, None).await;
        let (_, x) = sub(&pool, pid, "X", 1).await;
        let token = delete_task(&pool, &x).await.unwrap();
        let mut calls = Vec::new();
        for i in 0..6 {
            let (pool, x) = (pool.clone(), x.clone());
            calls.push(tokio::spawn(async move {
                code(&create_subtask(&pool, &x, &format!("c{i}"), None).await)
            }));
        }
        let undo = {
            let pool = pool.clone();
            tokio::spawn(async move { code(&undo_delete_task(&pool, &token, None).await) })
        };
        let results = bounded(join(calls)).await;
        let undone = bounded(undo).await.unwrap();
        assert_eq!(undone, "ok");
        assert!(
            results
                .iter()
                .all(|c| c == "task_gone" || c == "subtask_depth"),
            "{results:?}"
        );
        assert_eq!(parent_id_of(&pool, &x).await, Some(pid));
        assert_eq!(two_level_links(&pool).await, 0);
        sqlx::query("UPDATE tasks SET created_at = now() - interval '1 hour'")
            .execute(&pool)
            .await
            .unwrap();
    }
}

/// TK009: undo of a parent fails with `undo_gone` when a subtask's handle is
/// taken meanwhile; nothing is written.
#[sqlx::test]
async fn undo_with_a_taken_subtask_handle_is_undo_gone(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 1).await;
    let token = delete_task(&pool, &p).await.unwrap();
    sqlx::query("INSERT INTO tasks (public_id, title) VALUES ($1::uuid, 'squatter')")
        .bind(&s)
        .execute(&pool)
        .await
        .unwrap();
    let before = dump(&pool).await;
    assert_eq!(
        code(&undo_delete_task(&pool, &token, None).await),
        "undo_gone"
    );
    assert_eq!(dump(&pool).await, before);
}

/// TK001 "Forever or until", TK009: a check that ends a parent's rule on its last day
/// still asks first, and then completes the open subtasks with the parent instead of
/// making them active again. Unchecking brings back only the parent.
#[sqlx::test]
async fn a_rule_past_its_last_day_completes_the_subtasks(pool: PgPool) {
    let new = NewTask {
        title: "LAST",
        due: "2026-11-09",
        recur: RecurFields {
            until: "2026-11-16",
            ..WEEKLY_MON
        },
        ..Default::default()
    };
    let pid = create_task(&pool, &new, Some(NOW)).await.unwrap();
    let p = handle_of(&pool, pid).await;
    let (a, _) = sub(&pool, pid, "A", 1).await;
    // Up to the last day the parent moves on and its subtasks are a new checklist.
    set(&pool, &p, true, true, "2026-11-09", NOW).await.unwrap();
    assert_eq!(due(&pool, pid).await.as_deref(), Some("2026-11-16"));
    assert_eq!(completed(&pool, pid).await, None);
    assert_eq!(completed(&pool, a).await, None);
    let refused = set(&pool, &p, true, false, "2026-11-16", NOW).await;
    assert_eq!(code(&refused), "subtask_open");
    assert_eq!(completed(&pool, pid).await, None);
    set(&pool, &p, true, true, "2026-11-16", NOW).await.unwrap();
    let t = completed(&pool, pid).await;
    assert!(t.is_some(), "rule ended, parent completed");
    assert_eq!(completed(&pool, a).await, t);
    set(&pool, &p, false, false, "", NOW).await.unwrap();
    assert_eq!(completed(&pool, pid).await, None);
    assert_eq!(completed(&pool, a).await, t);
}
