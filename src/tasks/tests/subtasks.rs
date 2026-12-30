//! Tests for subtasks (TK009, `design/subtasks.md`). HTTP checks (Origin, session, status
//! codes, rendering) are in `http/subtasks.rs`, backups in
//! `backup/tests/subtasks.rs`. Expected values are the validation checks and abuse
//! cases of `user-stories/TK009-Subtask.md`.

use super::{
    NOW, UNKNOWN, active_count, add,
    app::{
        Check, create, create_subtask, delete_task, get_detail, list, set_completed_with,
        undo_delete_task, update_dates,
    },
    bounded, complete_at, count, insert_tag, link, names_on, seed, seed_completed, tag_count,
};
use crate::auth::tests::data::{
    add_subtask, backdate, change, due_of, edit_task, look, task, tasks, world,
};
use crate::{
    storage::file::Storage,
    tasks::{
        api::{TaskRef, TaskView},
        book::{create::NewTask, records::Task},
        error::TaskError,
        recurrence::RecurFields,
        views::View,
    },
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
pub(super) async fn sub(storage: &Storage, parent: &str, title: &str, n: i64) -> String {
    add_subtask(storage, parent, title, n).await
}

/// Inserts `n` subtasks of `parent` directly (outside the rate window), titled
/// `{prefix} {i}`.
pub(super) async fn seed_subs(storage: &Storage, parent: &str, n: i64, prefix: &str) {
    for i in 1..=n {
        sub(storage, parent, &format!("{prefix} {i}"), i).await;
    }
}

/// Everything that a refused call must leave alone.
pub(super) async fn dump(storage: &Storage) -> String {
    world(storage).await
}

/// The parent of the task with this handle.
pub(super) async fn parent_id_of(storage: &Storage, handle: &str) -> Option<String> {
    task(storage, handle).await.parent
}

/// Number of tasks whose parent is itself a subtask (must always be 0).
pub(super) async fn two_level_links(storage: &Storage) -> usize {
    look(storage, |book| {
        let parents = book.tasks.iter().filter_map(|(_, t)| t.parent.as_deref());
        parents
            .filter(|parent| book.tasks.get(parent).unwrap().parent.is_some())
            .count()
    })
    .await
}

/// The handles of the subtasks of a task, the oldest first.
async fn subs_of(storage: &Storage, parent: &str) -> Vec<String> {
    let parent = parent.to_owned();
    look(storage, move |book| {
        let subs = book.subtasks_of(&parent).into_iter();
        subs.map(|(id, _)| id.to_owned()).collect()
    })
    .await
}

/// When a task was completed.
async fn completed(storage: &Storage, id: &str) -> Option<i64> {
    task(storage, id).await.completed_at
}

/// The due date of a task as text.
async fn due(storage: &Storage, id: &str) -> Option<String> {
    due_of(storage, id).await
}

/// Checks (or unchecks) a task at [`NOW`] in `UTC`.
async fn set(
    storage: &Storage,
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
    set_completed_with(storage, handle, &check, Some(now)).await
}

/// A weekly task due `due` with a rule; returns (id, handle).
pub(super) async fn recurring(storage: &Storage, title: &str, due: &str) -> String {
    let new = NewTask {
        title,
        due,
        start: "",
        tags: "",
        recur: WEEKLY_MON,
        remind: "",
    };
    create(storage, &new, Some(NOW)).await.unwrap()
}

/// Lists `view` at [`NOW`] in `UTC`.
pub(super) async fn at_now(storage: &Storage, view: View) -> (Vec<TaskView>, Vec<TaskView>) {
    let l = list(storage, view, "UTC", Some(NOW)).await.unwrap();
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
#[tokio::test]
async fn create_subtask_with_tags_and_no_dates() {
    let storage = Storage::in_memory();
    let p = add(&storage, "Parent", Some("2026-11-20"), Some("2026-11-10")).await;
    let first = create_subtask(&storage, &p, "first #Work", Some(NOW))
        .await
        .unwrap();
    assert_eq!(first.title, "first");
    assert!(!first.completed);
    let names: Vec<&str> = first.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Work"]);
    let second = create_subtask(&storage, &p, "second", Some(NOW + 1))
        .await
        .unwrap();
    assert!(second.tags.is_empty());
    let stored = task(&storage, &first.id).await;
    assert_eq!(
        (stored.due, stored.start, stored.repeat),
        (None, None, None)
    );
    assert_eq!(stored.parent.as_ref(), Some(&p));
    assert_eq!(names_on(&storage, &first.id).await, ["Work"]);
    let d = get_detail(&storage, &p).await.unwrap();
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
    let s = get_detail(&storage, &first.id).await.unwrap();
    assert_eq!(
        s.parent,
        Some(TaskRef {
            id: p.clone(),
            title: "Parent".into()
        })
    );
    assert!(s.subtasks.is_empty());
    // A completed subtask is still listed in the dialog, marked completed.
    set(&storage, &second.id, true, false, "", NOW + 2)
        .await
        .unwrap();
    let d = get_detail(&storage, &p).await.unwrap();
    assert!(d.subtasks[1].completed);
}

/// TK009-A1: a subtask under a subtask is `subtask_depth`, nothing written.
#[tokio::test]
async fn create_under_a_subtask_is_subtask_depth() {
    let storage = Storage::in_memory();
    let pid = add(&storage, "P", None, None).await;
    let s = sub(&storage, &pid, "S", 1).await;
    let before = dump(&storage).await;
    let r = create_subtask(&storage, &s, "deeper #tag", Some(NOW)).await;
    assert_eq!(code(&r), "subtask_depth");
    assert_eq!(dump(&storage).await, before);
    assert_eq!(two_level_links(&storage).await, 0);
}

/// TK009-A3: the 50th subtask is created, the 51st is `subtask_limit`, nothing
/// written; a completed subtask counts too.
#[tokio::test]
async fn fifty_first_subtask_is_subtask_limit() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    seed_subs(&storage, &p, 48, "s").await;
    let done = sub(&storage, &p, "done", 100).await;
    complete_at(&storage, &done, "2026-11-01 10:00+00").await;
    create_subtask(&storage, &p, "fiftieth", None)
        .await
        .unwrap();
    let before = dump(&storage).await;
    let r = create_subtask(&storage, &p, "51st #new", None).await;
    assert_eq!(code(&r), "subtask_limit");
    assert_eq!(dump(&storage).await, before);
    let n = subs_of(&storage, &p).await.len();
    assert_eq!(n, 50);
}

/// TK009-A3: subtasks count against every task limit: at 500 active
/// `task_limit`, at 2000 tasks `task_total`, the 21st in a minute `task_rate`;
/// nothing written. The subtask rules come before the limits.
#[tokio::test]
async fn subtasks_count_against_the_task_limits() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let s = sub(&storage, &p, "S", 1).await;
    backdate(&storage).await;
    // 500 active: the parent, its subtask and 498 more.
    seed(&storage, 498, "a").await;
    let before = dump(&storage).await;
    assert_eq!(
        code(&create_subtask(&storage, &p, "x", Some(NOW)).await),
        "task_limit"
    );
    assert_eq!(
        code(&create_subtask(&storage, &s, "x", Some(NOW)).await),
        "subtask_depth"
    );
    assert_eq!(dump(&storage).await, before);
    // 2000 in all.
    seed_completed(&storage, 1500, "c").await;
    assert_eq!(count(&storage).await, 2000);
    let before = dump(&storage).await;
    assert_eq!(
        code(&create_subtask(&storage, &p, "x", Some(NOW)).await),
        "task_total"
    );
    assert_eq!(
        code(&create_subtask(&storage, &s, "x", Some(NOW)).await),
        "subtask_depth"
    );
    assert_eq!(dump(&storage).await, before);
    // The rate: 20 subtasks in a minute, the 21st is refused.
    let parent = p.clone();
    change(&storage, move |book| {
        let ids: Vec<String> = book.tasks.iter().map(|(id, _)| id.to_owned()).collect();
        for id in ids.iter().filter(|id| **id != parent) {
            book.tasks.remove(id);
        }
    })
    .await;
    for i in 0..20 {
        create_subtask(&storage, &p, &format!("r{i}"), None)
            .await
            .unwrap();
    }
    let before = dump(&storage).await;
    assert_eq!(
        code(&create_subtask(&storage, &p, "r21", None).await),
        "task_rate"
    );
    assert_eq!(dump(&storage).await, before);
}

/// TK009-A4: an unknown, malformed (`1`, `abc`, empty) or deleted
/// parent is `task_gone`, all alike, nothing written.
#[tokio::test]
async fn unknown_malformed_and_deleted_parents_are_task_gone() {
    let storage = Storage::in_memory();
    add(&storage, "keep", None, None).await;
    let gone = add(&storage, "gone", None, None).await;
    delete_task(&storage, &gone).await.unwrap();
    let before = dump(&storage).await;
    for parent in [
        UNKNOWN,
        "1",
        "abc",
        "",
        gone.as_str(),
        "'; DROP TABLE tasks;--",
    ] {
        let r = create_subtask(&storage, parent, "child", Some(NOW)).await;
        assert_eq!(code(&r), "task_gone", "{parent:?}");
    }
    assert_eq!(dump(&storage).await, before);
}

/// TK009: the title rules of a create apply: empty, only tags and a control
/// character are refused before anything is written.
#[tokio::test]
async fn subtask_titles_follow_the_create_rules() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let before = dump(&storage).await;
    for title in ["", "   ", "#only", "bad\u{7}char"] {
        let r = create_subtask(&storage, &p, title, Some(NOW)).await;
        let c = code(&r);
        assert!(
            c.starts_with("title_") || c.starts_with("tag_"),
            "{title:?}: {c}"
        );
    }
    assert_eq!(dump(&storage).await, before);
}

/// TK009: a parent in a view shows its active subtasks under it, oldest first,
/// also those that do not match the view; a subtask matching a view without its
/// parent is a row with the parent ("in:"); nothing is listed twice; the parent
/// row has the counts (completed/all).
#[tokio::test]
async fn lists_nest_subtasks_under_their_parent() {
    let storage = Storage::in_memory();
    let home = insert_tag(&storage, "home").await;
    let work = insert_tag(&storage, "work").await;
    let p = add(&storage, "PARENT", None, None).await;
    link(&storage, &p, &home).await;
    let s1 = sub(&storage, &p, "S1-plain", 1).await;
    let h2 = sub(&storage, &p, "S2-work", 2).await;
    link(&storage, &h2, &work).await;
    let s3 = sub(&storage, &p, "S3-home", 3).await;
    link(&storage, &s3, &home).await;
    let s4 = sub(&storage, &p, "S4-done", 4).await;
    complete_at(&storage, &s4, "2026-11-01 10:00+00").await;
    let _ = s1; // listed under the parent although it has no tag
    add(&storage, "OTHER", None, None).await;

    for view in [View::All, View::Tag(home.clone())] {
        let (active, _) = at_now(&storage, view.clone()).await;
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
    let (active, _) = at_now(&storage, View::Tag(work)).await;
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
#[tokio::test]
async fn completed_today_area_nests_too() {
    let storage = Storage::in_memory();
    let p = add(&storage, "DONE-PARENT", None, None).await;
    let a = sub(&storage, &p, "A", 1).await;
    let b = sub(&storage, &p, "B", 2).await;
    set(&storage, &p, true, true, "", NOW).await.unwrap();
    let _ = (a, b);
    let q = add(&storage, "OPEN-PARENT", None, None).await;
    let hc = sub(&storage, &q, "C", 3).await;
    sub(&storage, &q, "D", 4).await;
    complete_at(&storage, &hc, "2026-11-08 11:00+00").await;
    let (active, done) = at_now(&storage, View::All).await;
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
#[tokio::test]
async fn the_row_cap_counts_subtasks() {
    let storage = Storage::in_memory();
    for i in 0..11 {
        let pid = add(&storage, &format!("P{i}"), None, None).await;
        seed_subs(&storage, &pid, 50, &format!("p{i}s")).await;
    }
    let (active, _) = at_now(&storage, View::All).await;
    assert_unique(&active);
    assert_eq!(flat(&active).len(), 500);
    assert!(active.iter().all(|r| r.parent.is_none()));
}

/// TK009-A2: checking a parent with an open subtask without the confirmation is
/// `subtask_open` and writes nothing; with it the parent and its open subtasks
/// are completed at the same instant, an already completed subtask keeps its time.
#[tokio::test]
async fn checking_a_parent_needs_the_confirmation() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let a = sub(&storage, &p, "A", 1).await;
    let b = sub(&storage, &p, "B", 2).await;
    let old = sub(&storage, &p, "OLD", 3).await;
    complete_at(&storage, &old, "2026-11-01 10:00:00+00").await;
    let old_time = completed(&storage, &old).await;
    let before = dump(&storage).await;
    assert_eq!(
        code(&set(&storage, &p, true, false, "", NOW).await),
        "subtask_open"
    );
    assert_eq!(dump(&storage).await, before);
    set(&storage, &p, true, true, "", NOW).await.unwrap();
    let t = completed(&storage, &p).await;
    assert!(t.is_some());
    assert_eq!(completed(&storage, &a).await, t);
    assert_eq!(completed(&storage, &b).await, t);
    assert_eq!(completed(&storage, &old).await, old_time);
    // Repeating the confirmed check changes nothing.
    let after = dump(&storage).await;
    set(&storage, &p, true, true, "", NOW + 60).await.unwrap();
    assert_eq!(dump(&storage).await, after);
}

/// TK009: a parent whose subtasks are all completed, or that has none, is
/// checked directly without the confirmation; the flag on a task without
/// subtasks changes nothing else.
#[tokio::test]
async fn parent_with_only_completed_subtasks_is_checked_directly() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let a = sub(&storage, &p, "A", 1).await;
    complete_at(&storage, &a, "2026-11-01 10:00+00").await;
    let a_time = completed(&storage, &a).await;
    set(&storage, &p, true, false, "", NOW).await.unwrap();
    assert!(completed(&storage, &p).await.is_some());
    assert_eq!(completed(&storage, &a).await, a_time);
    let lone = add(&storage, "LONE", None, None).await;
    set(&storage, &lone, true, true, "", NOW).await.unwrap();
    assert!(completed(&storage, &lone).await.is_some());
}

/// TK009: unchecking a parent restores only the parent; unchecking a subtask of a
/// completed parent leaves the parent completed; checking that parent again
/// needs the confirmation.
#[tokio::test]
async fn unchecking_changes_only_that_task() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let ha = sub(&storage, &p, "A", 1).await;
    let b = sub(&storage, &p, "B", 2).await;
    set(&storage, &p, true, true, "", NOW).await.unwrap();
    set(&storage, &p, false, false, "", NOW + 1).await.unwrap();
    assert_eq!(completed(&storage, &p).await, None);
    assert!(completed(&storage, &ha).await.is_some());
    assert!(completed(&storage, &b).await.is_some());
    set(&storage, &p, true, false, "", NOW + 2).await.unwrap();
    let p_time = completed(&storage, &p).await;
    set(&storage, &ha, false, false, "", NOW + 3).await.unwrap();
    assert_eq!(completed(&storage, &ha).await, None);
    assert_eq!(completed(&storage, &p).await, p_time);
    // A completed parent with an unchecked subtask: checking it again is refused.
    let before = dump(&storage).await;
    assert_eq!(
        code(&set(&storage, &p, true, false, "", NOW + 4).await),
        "subtask_open"
    );
    assert_eq!(dump(&storage).await, before);
    // Checking &ha subtask is like any task.
    set(&storage, &ha, true, false, "", NOW + 5).await.unwrap();
    assert!(completed(&storage, &ha).await.is_some());
}

/// TK009-A6: &ha recurring parent: without the confirmation `subtask_open`; with
/// it the occurrence is done, the parent moves on and all subtasks are active
/// again; &ha stale shown due date changes nothing; undoing the parent's check
/// restores the parent only.
#[tokio::test]
async fn recurring_parent_reopens_its_subtasks() {
    let storage = Storage::in_memory();
    let p = recurring(&storage, "R", "2026-11-09").await;
    let s1 = create_subtask(&storage, &p, "s1", Some(NOW)).await.unwrap();
    let s2 = create_subtask(&storage, &p, "s2", Some(NOW + 1))
        .await
        .unwrap();
    set(&storage, &s2.id, true, false, "", NOW + 2)
        .await
        .unwrap();
    let before = dump(&storage).await;
    assert_eq!(
        code(&set(&storage, &p, true, false, "2026-11-09", NOW + 3).await),
        "subtask_open"
    );
    assert_eq!(dump(&storage).await, before);
    // A stale due date: nothing changes, even with the flag.
    set(&storage, &p, true, true, "2026-11-02", NOW + 3)
        .await
        .unwrap();
    assert_eq!(dump(&storage).await, before);
    set(&storage, &p, true, true, "2026-11-09", NOW + 3)
        .await
        .unwrap();
    assert_eq!(due(&storage, &p).await.as_deref(), Some("2026-11-16"));
    assert_eq!(completed(&storage, &p).await, None);
    for h in [&s1.id, &s2.id] {
        let open = task(&storage, h).await.completed_at.is_none();
        assert!(open, "subtask active again");
        assert!(parent_id_of(&storage, h).await.is_some(), "still a subtask");
    }
    // Undo of the check (uncheck the same day): only the parent goes back.
    set(&storage, &s1.id, true, false, "", NOW + 4)
        .await
        .unwrap();
    let s1_time = completed(&storage, &s1.id).await;
    set(&storage, &p, false, false, "", NOW + 5).await.unwrap();
    assert_eq!(due(&storage, &p).await.as_deref(), Some("2026-11-09"));
    let s1_after = completed(&storage, &s1.id).await;
    assert_eq!(s1_after, s1_time);
}

/// TK009: when a recurring parent's rule ends (next date past 2100-12-31), the
/// parent is completed like a normal task and so are its open subtasks.
#[tokio::test]
async fn ended_rule_completes_the_subtasks() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "END",
        due: "2100-12-27",
        start: "",
        tags: "",
        recur: WEEKLY_MON,
        remind: "",
    };
    let pid = create(&storage, &new, Some(NOW)).await.unwrap();
    let p = pid.clone();
    let a = sub(&storage, &pid, "A", 1).await;
    set(&storage, &p, true, true, "2100-12-27", NOW)
        .await
        .unwrap();
    let t = completed(&storage, &pid).await;
    assert!(t.is_some(), "rule ended, parent completed");
    assert_eq!(completed(&storage, &a).await, t);
}

/// TK009: reopening a recurring parent's subtasks respects the 500 active
/// tasks: `task_limit`, nothing written.
#[tokio::test]
async fn reopening_subtasks_respects_the_active_limit() {
    let storage = Storage::in_memory();
    let p = recurring(&storage, "R", "2026-11-09").await;
    let a = sub(&storage, &p, "A", 1).await;
    complete_at(&storage, &a, "2026-11-08 10:00+00").await;
    seed(&storage, 499, "x").await;
    assert_eq!(active_count(&storage).await, 500);
    let before = dump(&storage).await;
    let r = set(&storage, &p, true, false, "2026-11-09", NOW).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(dump(&storage).await, before);
}

/// TK009: a rule on a subtask (`update_dates`) is `subtask_recur` and changes
/// nothing; dates without a rule are allowed; a parent may have a rule.
#[tokio::test]
async fn a_rule_on_a_subtask_is_subtask_recur() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let s = sub(&storage, &p, "S", 1).await;
    let before = dump(&storage).await;
    let r = update_dates(&storage, &s, "2026-11-09", "", &WEEKLY_MON, "").await;
    assert_eq!(code(&r), "subtask_recur");
    assert_eq!(dump(&storage).await, before);
    let saved = update_dates(&storage, &s, "2026-11-09", "", &NO_RULE, "")
        .await
        .unwrap();
    assert_eq!(saved.due_date.as_deref(), Some("2026-11-09"));
    assert_eq!(saved.recurrence, None);
    update_dates(&storage, &p, "2026-11-09", "", &WEEKLY_MON, "")
        .await
        .unwrap();
}

/// TK009-A6: deleting a parent with 50 tagged subtasks removes them all (and tags
/// only they used); undo brings back the parent and every subtask with its handle,
/// tags, completion and parent link.
#[tokio::test]
async fn delete_and_undo_of_a_parent_with_fifty_subtasks() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let only_id = insert_tag(&storage, "onlysub").await;
    let shared_id = insert_tag(&storage, "shared").await;
    link(&storage, &p, &shared_id).await;
    seed_subs(&storage, &p, 50, "s").await;
    let subs = subs_of(&storage, &p).await;
    for id in &subs {
        link(&storage, &id, &only_id).await;
    }
    complete_at(&storage, &subs[0], "2026-11-01 10:00+00").await;
    add(&storage, "OTHER", None, None).await;
    let before = dump(&storage).await;
    let token = delete_task(&storage, &p).await.unwrap();
    assert_eq!(count(&storage).await, 1);
    assert_eq!(tag_count(&storage).await, 0, "unused tags removed");
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(dump(&storage).await, before);
    for h in &subs {
        assert_eq!(names_on(&storage, h).await, ["onlysub"]);
    }
    assert_eq!(names_on(&storage, &p).await, ["shared"]);
    let d = get_detail(&storage, &p).await.unwrap();
    assert_eq!(d.subtasks.len(), 50);
    assert!(d.subtasks[0].completed);
}

/// TK009-A6: undo of a parent with subtasks counts every task against the
/// limits: `task_limit` when they do not fit, nothing written, the token stays.
#[tokio::test]
async fn undo_of_a_parent_counts_its_subtasks() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    seed_subs(&storage, &p, 3, "s").await;
    let token = delete_task(&storage, &p).await.unwrap();
    seed(&storage, 497, "x").await;
    let before = dump(&storage).await;
    let r = undo_delete_task(&storage, &token, None).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(dump(&storage).await, before);
    let (one, _) = tasks(&storage).await.pop().unwrap();
    change(&storage, move |book| book.tasks.remove(&one)).await;
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(active_count(&storage).await, 500);
}

/// TK009: a subtask deleted alone deletes only it; undo links it to its
/// parent again; when the parent is gone meanwhile, or full, it comes back
/// independent.
#[tokio::test]
async fn undo_of_a_subtask_deleted_alone() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let s = sub(&storage, &p, "S", 1).await;
    let keep = sub(&storage, &p, "KEEP", 2).await;
    let token = delete_task(&storage, &s).await.unwrap();
    assert_eq!(count(&storage).await, 2);
    assert_eq!(parent_id_of(&storage, &keep).await.as_ref(), Some(&p));
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(parent_id_of(&storage, &s).await.as_ref(), Some(&p));

    // Parent deleted meanwhile: independent.
    let token = delete_task(&storage, &s).await.unwrap();
    let parent_token = delete_task(&storage, &p).await.unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(parent_id_of(&storage, &s).await, None);
    let _ = parent_token;

    // Parent full meanwhile: independent.
    let qid = add(&storage, "Q", None, None).await;
    let t = sub(&storage, &qid, "T", 1).await;
    let token = delete_task(&storage, &t).await.unwrap();
    seed_subs(&storage, &qid, 50, "full").await;
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(parent_id_of(&storage, &t).await, None);
    assert_eq!(two_level_links(&storage).await, 0);

    // Old parent became a subtask meanwhile: independent, still one level.
    let r = add(&storage, "R", None, None).await;
    let u = sub(&storage, &r, "U", 1).await;
    let token = delete_task(&storage, &u).await.unwrap();
    let top_id = add(&storage, "TOP", None, None).await;
    edit_task(&storage, &r, move |task| task.parent = Some(top_id)).await;
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(parent_id_of(&storage, &u).await, None);
    assert_eq!(two_level_links(&storage).await, 0);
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
#[tokio::test]
async fn parallel_creates_end_at_fifty() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    seed_subs(&storage, &p, 49, "s").await;
    let calls: Vec<_> = (0..10)
        .map(|i| {
            let (storage, p) = (storage.clone(), p.clone());
            tokio::spawn(async move {
                code(&create_subtask(&storage, &p, &format!("c{i}"), None).await)
            })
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
    let n = subs_of(&storage, &p).await.len();
    assert_eq!(n, 50);
}

/// TK009-A1: an undo that makes X a subtask again races with `create_subtask`
/// under X: every call ends `task_gone` or `subtask_depth` (or the undo wins),
/// never a server error, and the tree stays one level.
#[tokio::test]
async fn racing_relink_and_create_stay_one_level() {
    let storage = Storage::in_memory();
    for round in 0..5 {
        let pid = add(&storage, &format!("P{round}"), None, None).await;
        let x = sub(&storage, &pid, "X", 1).await;
        let token = delete_task(&storage, &x).await.unwrap();
        let mut calls = Vec::new();
        for i in 0..6 {
            let (storage, x) = (storage.clone(), x.clone());
            calls.push(tokio::spawn(async move {
                code(&create_subtask(&storage, &x, &format!("c{i}"), None).await)
            }));
        }
        let undo = {
            let storage = storage.clone();
            tokio::spawn(async move { code(&undo_delete_task(&storage, &token, None).await) })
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
        assert_eq!(parent_id_of(&storage, &x).await, Some(pid));
        assert_eq!(two_level_links(&storage).await, 0);
        backdate(&storage).await;
    }
}

/// TK009: undo of a parent fails with `undo_gone` when a subtask's handle is
/// taken meanwhile; nothing is written.
#[tokio::test]
async fn undo_with_a_taken_subtask_handle_is_undo_gone() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let s = sub(&storage, &p, "S", 1).await;
    let token = delete_task(&storage, &p).await.unwrap();
    let handle = s.clone();
    change(&storage, move |book| {
        let squatter = Task {
            title: "squatter".into(),
            ..Task::default()
        };
        book.tasks.insert(&handle, squatter);
    })
    .await;
    let before = dump(&storage).await;
    assert_eq!(
        code(&undo_delete_task(&storage, &token, None).await),
        "undo_gone"
    );
    assert_eq!(dump(&storage).await, before);
}

/// TK001 "Forever or until", TK009: a check that ends a parent's rule on its last day
/// still asks first, and then completes the open subtasks with the parent instead of
/// making them active again. Unchecking brings back only the parent.
#[tokio::test]
async fn a_rule_past_its_last_day_completes_the_subtasks() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "LAST",
        due: "2026-11-09",
        recur: RecurFields {
            until: "2026-11-16",
            ..WEEKLY_MON
        },
        ..Default::default()
    };
    let pid = create(&storage, &new, Some(NOW)).await.unwrap();
    let p = pid.clone();
    let a = sub(&storage, &pid, "A", 1).await;
    // Up to the last day the parent moves on and its subtasks are a new checklist.
    set(&storage, &p, true, true, "2026-11-09", NOW)
        .await
        .unwrap();
    assert_eq!(due(&storage, &pid).await.as_deref(), Some("2026-11-16"));
    assert_eq!(completed(&storage, &pid).await, None);
    assert_eq!(completed(&storage, &a).await, None);
    let refused = set(&storage, &p, true, false, "2026-11-16", NOW).await;
    assert_eq!(code(&refused), "subtask_open");
    assert_eq!(completed(&storage, &pid).await, None);
    set(&storage, &p, true, true, "2026-11-16", NOW)
        .await
        .unwrap();
    let t = completed(&storage, &pid).await;
    assert!(t.is_some(), "rule ended, parent completed");
    assert_eq!(completed(&storage, &a).await, t);
    set(&storage, &p, false, false, "", NOW).await.unwrap();
    assert_eq!(completed(&storage, &pid).await, None);
    assert_eq!(completed(&storage, &a).await, t);
}

/// TK009 "Showing subtasks in lists": a subtask whose parent is a row goes under it and
/// not at the top level; one whose parent isn't a row keeps its place with the "in:"
/// parent; the parent has its counts; nothing is listed twice; one level only.
#[tokio::test]
async fn a_list_places_each_task_once() {
    let storage = Storage::in_memory();
    let p = add(&storage, "p", None, None).await;
    for (n, title) in ["s1", "s2", "s3"].into_iter().enumerate() {
        sub(&storage, &p, title, n as i64).await;
    }
    let (s3, _) = crate::auth::tests::data::task_called(&storage, "s3").await;
    complete_at(&storage, &s3, "2026-01-01 10:00Z").await;
    let q = add(&storage, "q", None, None).await;
    sub(&storage, &q, "s9", 1).await;
    complete_at(&storage, &q, "2026-01-01 10:00Z").await;
    let l = list(&storage, View::All, "UTC", Some(NOW)).await.unwrap();
    let mut rows: Vec<&TaskView> = l.active.iter().collect();
    rows.sort_by_key(|row| &row.title);
    assert_eq!(rows.len(), 2);
    let under: Vec<&str> = rows[0].subtasks.iter().map(|s| s.title.as_str()).collect();
    assert_eq!((rows[0].title.as_str(), under), ("p", vec!["s1", "s2"]));
    assert_eq!((rows[0].subtasks_done, rows[0].subtasks_total), (1, 3));
    assert_eq!(rows[0].parent, None);
    let plain = |s: &TaskView| s.subtasks.is_empty() && s.parent.is_none();
    assert!(rows[0].subtasks.iter().all(plain));
    let parent = rows[1].parent.as_ref().unwrap();
    assert_eq!((rows[1].title.as_str(), parent.title.as_str()), ("s9", "q"));
    assert!(rows[1].subtasks.is_empty());
}

/// TK009-A3: the 500 rows of a list count the subtasks, in the order shown.
#[tokio::test]
async fn the_cap_of_a_list_counts_subtasks() {
    let storage = Storage::in_memory();
    // 200 parents, the newest first, with two subtasks each: 600 tasks.
    change(&storage, |book| {
        for n in 0..200 {
            let parent = format!("00000000-0000-4000-8000-{n:012}");
            let task = |title: String, parent: Option<String>| Task {
                title,
                parent,
                created_at: NOW - n,
                ..Task::default()
            };
            book.tasks.insert(&parent, task(format!("p{n}"), None));
            for s in 1..=2 {
                let id = format!("00000000-0000-4000-900{s}-{n:012}");
                let title = format!("p{n}s{s}");
                book.tasks.insert(&id, task(title, Some(parent.clone())));
            }
        }
    })
    .await;
    let l = list(&storage, View::All, "UTC", Some(NOW)).await.unwrap();
    let shown: usize = l.active.iter().map(|row| 1 + row.subtasks.len()).sum();
    assert_eq!((shown, l.active.len()), (500, 167));
    let last = &l.active[166];
    assert_eq!((last.title.as_str(), last.subtasks.len()), ("p166", 1));
}
