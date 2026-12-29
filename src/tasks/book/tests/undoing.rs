//! Checking, timers, deleting and removing, and what undoes them, at every limit and in the
//! rare cases that random changes seldom meet. Each change is made on the book and with SQL
//! ([`super::pair`]), which compares the answers and all data.

use sqlx::PgPool;

use super::{
    super::{
        Book,
        records::{Event, Task},
        zone::Zone,
    },
    NOW, moment,
    operations::{add_tags, add_tasks},
    pair::{Change, Names, New, Pair},
    world::distinct_moments,
};
use crate::clock::SECOND;

/// Checks a task without a due date, and its subtasks.
fn check(task: &str) -> Change {
    check_due(task, "")
}

/// Checks a task that is due on `due`, and its subtasks.
fn check_due(task: &str, due: &str) -> Change {
    Change::Check(task.into(), due.into(), true)
}

/// Unchecks a task.
fn uncheck(task: &str) -> Change {
    Change::Uncheck(task.into())
}

/// Sets what happens when a task is checked.
fn actions(task: &str, lines: &str) -> Change {
    Change::Actions(task.into(), "completed", lines.into())
}

/// Deletes a task.
fn delete(task: &str) -> Change {
    Change::Delete(task.into())
}

/// A task due on `due` that repeats every day until `until`.
fn daily(title: &str, due: &str, until: &str) -> Change {
    Change::Create(Box::new(New {
        title: title.into(),
        due: due.into(),
        recur: "interval",
        n: "1",
        unit: "day",
        until: until.into(),
        ..New::default()
    }))
}

/// The due date of a task as text.
fn due(task: &Task) -> String {
    task.due.map_or(String::new(), |day| day.to_string())
}

/// The names of all tasks of the book.
fn tasks(pair: &Pair<'_>) -> Vec<String> {
    Names::of(&pair.book()).tasks
}

/// The names of the tags of a task.
fn tags(pair: &Pair<'_>, task: &str) -> Vec<String> {
    let book = pair.book();
    let tags = book.tags_of_task(&Names::of(&book).id(task));
    tags.into_iter().map(|tag| tag.name).collect()
}

/// At most 500 open tasks: unchecking one more is refused and nothing is saved.
#[sqlx::test]
async fn an_uncheck_holds_the_task_limit(pool: PgPool) {
    add_tasks(&pool, 500, "open", false, 3).await;
    add_tasks(&pool, 1, "done", true, 2).await;
    let mut pair = Pair::new(&pool).await;
    assert_eq!(pair.run(&uncheck("done 1"), NOW).await, Err("task_limit"));
    assert!(pair.task("done 1").completed_at.is_some());
    pair.done(delete("open 1"), NOW + 1).await;
    pair.done(uncheck("done 1"), NOW + 2).await;
    assert_eq!(pair.task("done 1").completed_at, None);
}

/// What the actions created is removed before the limit is looked at, so an uncheck has room.
/// When the owner changed the created task it stays, and then the limit refuses the uncheck
/// with everything it would undo.
#[sqlx::test]
async fn an_uncheck_first_removes_what_the_check_created(pool: PgPool) {
    add_tasks(&pool, 500, "open", false, 3).await;
    let mut pair = Pair::new(&pool).await;
    let lines = "create_task\t\tmade\nchange_title\t\tturned";
    pair.done(actions("open 1", lines), NOW).await;
    pair.done(check("open 1"), NOW + 1).await;
    assert_eq!(pair.book().active_tasks(), 500);
    pair.done(uncheck("turned"), NOW + 2).await;
    assert_eq!(pair.book().active_tasks(), 500);
    assert!(!tasks(&pair).contains(&"made".into()));
    assert!(tasks(&pair).contains(&"open 1".into()));

    pair.done(check("open 1"), NOW + 3).await;
    let change = Change::Description("made".into(), "x".into());
    pair.done(change, NOW + 4).await;
    assert_eq!(
        pair.run(&uncheck("turned"), NOW + 5).await,
        Err("task_limit")
    );
    assert!(pair.task("made").created_by.is_some());
    assert!(pair.task("turned").title_change.is_some());
    pair.done(delete("made"), NOW + 6).await;
    pair.done(uncheck("turned"), NOW + 7).await;
    assert_eq!(pair.task("open 1").title_change, None);
}

/// A repeating task that moves on opens its subtasks again, within the limit. Otherwise the
/// check is refused and the task stays where it was.
#[sqlx::test]
async fn reopening_subtasks_holds_the_task_limit(pool: PgPool) {
    add_tasks(&pool, 497, "open", false, 3).await;
    let mut pair = Pair::new(&pool).await;
    pair.done(daily("daily", "2026-11-08", ""), NOW).await;
    for title in ["sub 1", "sub 2"] {
        let subtask = Change::Subtask("daily".into(), title.into());
        pair.done(subtask, NOW).await;
        pair.done(check(title), NOW).await;
    }
    pair.done(New::titled("499"), NOW + 1).await;
    let refused = pair.run(&check_due("daily", "2026-11-08"), NOW + 2).await;
    assert_eq!(refused, Err("task_limit"));
    assert_eq!(due(&pair.task("daily")), "2026-11-08");
    pair.done(delete("499"), NOW + 3).await;
    pair.done(check_due("daily", "2026-11-08"), NOW + 4).await;
    assert_eq!(due(&pair.task("daily")), "2026-11-09");
    assert_eq!(pair.task("sub 1").completed_at, None);
    assert_eq!(pair.book().active_tasks(), 500);
}

/// When an action reaches the limit of open tasks, nothing of the check is saved.
#[sqlx::test]
async fn actions_hold_the_task_limit(pool: PgPool) {
    add_tasks(&pool, 500, "open", false, 3).await;
    let mut pair = Pair::new(&pool).await;
    let two = "change_title\t\tturned\nnotify\t\t\ncreate_task\t\tmade 1\ncreate_task\t\tmade 2";
    pair.done(actions("open 1", two), NOW).await;
    assert_eq!(pair.run(&check("open 1"), NOW + 1).await, Err("task_limit"));
    let book = pair.book();
    assert_eq!(book.tasks.len(), 500);
    assert_eq!(pair.task("open 1").completed_at, None);
    assert!(book.notifications.is_empty());
    pair.done(actions("open 1", "create_task\t\tmade 1"), NOW + 2)
        .await;
    pair.done(check("open 1"), NOW + 3).await;
    assert!(tasks(&pair).contains(&"made 1".into()));
}

/// The same with 2,000 tasks in all.
#[sqlx::test]
async fn actions_hold_the_limit_of_all_tasks(pool: PgPool) {
    add_tasks(&pool, 1999, "done", true, 3).await;
    add_tasks(&pool, 1, "open", false, 2).await;
    let mut pair = Pair::new(&pool).await;
    pair.done(actions("open 1", "create_task\t\tmade"), NOW)
        .await;
    assert_eq!(pair.run(&check("open 1"), NOW + 1).await, Err("task_total"));
    assert_eq!(pair.task("open 1").completed_at, None);
    pair.done(delete("done 1"), NOW + 2).await;
    pair.done(check("open 1"), NOW + 3).await;
}

/// The tags of an action count toward the 100 tags, with their parents.
#[sqlx::test]
async fn actions_hold_the_tag_limit(pool: PgPool) {
    add_tasks(&pool, 1, "open", false, 1).await;
    add_tags(&pool, 99, "t", 3600).await;
    let mut pair = Pair::new(&pool).await;
    pair.done(actions("open 1", "create_task\t\tmade #a/b"), NOW)
        .await;
    assert_eq!(pair.run(&check("open 1"), NOW + 1).await, Err("tag_limit"));
    assert_eq!(pair.task("open 1").completed_at, None);
    pair.done(actions("open 1", "create_task\t\tmade #a #T1"), NOW + 2)
        .await;
    pair.done(check("open 1"), NOW + 3).await;
    assert_eq!(tags(&pair, "made"), ["a", "t1"]);
}

/// A created task has the tags of the action, and those of its source as far as 10 allow.
#[sqlx::test]
async fn a_created_task_has_at_most_ten_tags(pool: PgPool) {
    add_tags(&pool, 12, "t", 3600).await;
    let mut pair = Pair::new(&pool).await;
    let source = Change::Create(Box::new(New {
        title: "source".into(),
        tags: (1..=10).map(|i| format!("t{i}")).collect(),
        ..New::default()
    }));
    pair.done(source, NOW).await;
    let line = "create_task\t3\tmade #T2 #t11 #t12";
    pair.done(actions("source", line), NOW + 1).await;
    pair.done(check("source"), NOW + 2).await;
    let expected = [
        "t1", "t10", "t11", "t12", "t2", "t3", "t4", "t5", "t6", "t7",
    ];
    assert_eq!(tags(&pair, "made"), expected);
    assert_eq!(due(&pair.task("made")), "2026-11-11");
}

/// The last occurrence completes the task and ends its rule; an uncheck brings both back.
/// The rule ends at its last day, and at the end of the accepted dates.
#[sqlx::test]
async fn a_rule_that_ended_goes_on_after_an_uncheck(pool: PgPool) {
    let mut pair = Pair::new(&pool).await;
    for (title, day, until) in [
        ("until", "2026-11-08", "2026-11-08"),
        ("end", "2100-12-31", ""),
    ] {
        pair.done(daily(title, day, until), NOW).await;
        pair.done(Change::Subtask(title.into(), format!("{title} sub")), NOW)
            .await;
        for now in [NOW + 1, NOW + 40 * 24 * 3600] {
            pair.done(check_due(title, day), now).await;
            let task = pair.task(title);
            assert_eq!((due(&task).as_str(), task.active_repeat()), (day, None));
            assert_eq!(task.completed_at, Some(now * SECOND));
            // Again changes nothing.
            pair.done(check_due(title, day), now + 1).await;
            pair.done(uncheck(title), now + 2).await;
            let task = pair.task(title);
            assert!(task.active_repeat().is_some() && task.completed_at.is_none());
            // An uncheck leaves the subtasks as they are.
            let subtask = pair.task(&format!("{title} sub"));
            assert_eq!(subtask.completed_at, Some((NOW + 1) * SECOND));
        }
    }
}

/// A repeating task that counts from the day it is done can move to an earlier date than it
/// had, and its start date moves as far, but not before 2000-01-01: a record with an earlier
/// date could not be read again. An uncheck brings back both dates as they were.
#[sqlx::test]
async fn a_check_keeps_the_start_date_in_the_accepted_dates(pool: PgPool) {
    let mut pair = Pair::new(&pool).await;
    let task = New {
        title: "task".into(),
        start: "2000-01-02".into(),
        due: "2026-11-20".into(),
        recur: "after_done",
        n: "3",
        unit: "day",
        ..New::default()
    };
    pair.done(Change::Create(Box::new(task)), NOW).await;
    let dates = |pair: &Pair<'_>| {
        let task = pair.task("task");
        (due(&task), task.start.unwrap().to_string())
    };
    pair.done(check_due("task", "2026-11-20"), NOW + 1).await;
    assert_eq!(dates(&pair), ("2026-11-11".into(), "2000-01-01".into()));
    pair.done(uncheck("task"), NOW + 2).await;
    assert_eq!(dates(&pair), ("2026-11-20".into(), "2000-01-02".into()));
}

/// A repeating task can only be unchecked on the day it was checked, once.
#[sqlx::test]
async fn a_repeating_task_is_unchecked_on_the_same_day_only(pool: PgPool) {
    let mut pair = Pair::in_zone(&pool, "Pacific/Kiritimati").await;
    // There it is 2026-11-09 02:00, and midnight comes 22 hours later.
    let midnight = NOW + 22 * 3600;
    pair.done(daily("daily", "2026-11-09", ""), NOW).await;
    pair.done(check_due("daily", "2026-11-09"), NOW).await;
    pair.done(uncheck("daily"), midnight).await;
    assert_eq!(due(&pair.task("daily")), "2026-11-10");
    pair.done(uncheck("daily"), midnight - 1).await;
    assert_eq!(due(&pair.task("daily")), "2026-11-09");
    pair.done(uncheck("daily"), midnight - 1).await;
    assert_eq!(due(&pair.task("daily")), "2026-11-09");
}

/// An uncheck removes what the check created only while nobody has changed it. A change that
/// was taken back is none.
#[sqlx::test]
async fn an_uncheck_leaves_changed_tasks(pool: PgPool) {
    add_tasks(&pool, 1, "source", false, 1).await;
    let mut pair = Pair::new(&pool).await;
    let line = "create_task\t1\tmade #a/b";
    pair.done(actions("source 1", line), NOW).await;
    let made = || "made".to_owned();
    let dates = Change::Dates(
        made(),
        Box::new(New {
            due: "2026-12-01".into(),
            ..New::default()
        }),
    );
    let stays: Vec<Vec<Change>> = vec![
        vec![Change::Title(made(), "made!".into())],
        vec![Change::Description(made(), "x".into())],
        vec![dates],
        vec![Change::Delay(made(), "2026-12-01".into())],
        vec![Change::AddTag(made(), "c".into())],
        vec![Change::RemoveTag(made(), "a/b".into())],
        vec![actions("made", "notify\t\t")],
        vec![Change::StartTimer(made(), "5"), Change::StopTimer(made())],
        vec![Change::Subtask(made(), "its subtask".into())],
        vec![Change::SetParent(made(), "source 1".into())],
        vec![check_due("made", "2026-11-09")],
    ];
    let goes: Vec<Vec<Change>> = vec![
        vec![],
        vec![
            Change::Description(made(), "x".into()),
            Change::Description(made(), String::new()),
        ],
        vec![
            Change::Title(made(), "other".into()),
            Change::Title("other".into(), "made".into()),
        ],
        vec![check_due("made", "2026-11-09"), uncheck("made")],
        vec![
            Change::AddTag(made(), "A".into()),
            Change::RemoveTag(made(), "a".into()),
        ],
    ];
    let mut now = NOW;
    let all = stays.into_iter().map(|changes| (changes, true));
    for (changes, stays) in all.chain(goes.into_iter().map(|changes| (changes, false))) {
        // Slowly, because of the limit per minute.
        now += 100;
        pair.done(check("source 1"), now).await;
        let shown = format!("{changes:?}");
        for change in changes {
            pair.done(change, now + 1).await;
        }
        pair.done(uncheck("source 1"), now + 2).await;
        let left: Vec<String> = tasks(&pair)
            .into_iter()
            .filter(|name| name.starts_with("made"))
            .collect();
        assert_eq!(left.len(), usize::from(stays), "{shown}");
        for task in left {
            assert_eq!(pair.task(&task).created_by, None);
            pair.done(delete(&task), now + 3).await;
        }
        // The tags of the created task went with it.
        assert_eq!(pair.book().tags.len(), 0, "{shown}");
    }
}

/// The checks of a repeating parent with its subtasks are undone together, and each of a
/// task that doesn't repeat on its own. A title that the owner typed since stays.
#[sqlx::test]
async fn an_uncheck_puts_titles_back(pool: PgPool) {
    let mut pair = Pair::new(&pool).await;
    pair.done(daily("parent", "2026-11-08", ""), NOW).await;
    pair.done(Change::Subtask("parent".into(), "sub".into()), NOW)
        .await;
    pair.done(actions("parent", "change_title\t\tparent 2"), NOW)
        .await;
    let lines = "change_title\t\tsub 2\ncreate_task\t\tmade\nnotify\t\t";
    pair.done(actions("sub", lines), NOW).await;
    pair.done(check_due("parent", "2026-11-08"), NOW + 1).await;
    assert_eq!(tasks(&pair), ["made", "parent 2", "sub 2"]);
    assert_eq!(pair.book().notifications.len(), 1);
    let sub = pair.task("sub 2");
    assert_eq!(sub.original_title.as_deref(), Some("sub"));
    pair.done(uncheck("parent 2"), NOW + 2).await;
    assert_eq!(tasks(&pair), ["parent", "sub"]);
    assert_eq!(pair.task("sub").original_title, None);
    assert!(pair.book().notifications.is_empty());

    // The next occurrence starts with the first titles, and then the actions change them again.
    pair.done(check_due("parent", "2026-11-08"), NOW + 3).await;
    pair.done(actions("parent 2", ""), NOW + 4).await;
    pair.done(actions("sub 2", ""), NOW + 4).await;
    pair.done(check_due("parent 2", "2026-11-09"), NOW + 5)
        .await;
    assert_eq!(tasks(&pair), ["made", "parent", "sub"]);
    pair.done(uncheck("parent"), NOW + 6).await;
    assert_eq!(tasks(&pair), ["made", "parent 2", "sub 2"]);
    pair.done(Change::Title("sub 2".into(), "typed".into()), NOW + 7)
        .await;
    pair.done(check_due("parent 2", "2026-11-09"), NOW + 8)
        .await;
    assert_eq!(tasks(&pair), ["made", "parent", "typed"]);
}

/// Without a repeat rule there is no next occurrence that brings the first title back: the
/// titles of now stay, also when a new rule is set later.
#[sqlx::test]
async fn removing_the_rule_keeps_the_titles(pool: PgPool) {
    let mut pair = Pair::new(&pool).await;
    pair.done(daily("parent", "2026-11-08", ""), NOW).await;
    pair.done(Change::Subtask("parent".into(), "sub".into()), NOW)
        .await;
    for task in ["parent", "sub"] {
        let line = format!("change_title\t\t{task} 2");
        pair.done(actions(task, &line), NOW).await;
    }
    pair.done(check_due("parent", "2026-11-08"), NOW + 1).await;
    for task in ["parent 2", "sub 2"] {
        assert!(pair.task(task).original_title.is_some());
        pair.done(actions(task, ""), NOW + 2).await;
    }
    for recur in ["", "monthly_last"] {
        let dates = New {
            due: "2026-11-09".into(),
            recur,
            ..New::default()
        };
        let change = Change::Dates("parent 2".into(), Box::new(dates));
        pair.done(change, NOW + 3).await;
        for task in ["parent 2", "sub 2"] {
            assert_eq!(pair.task(task).original_title, None);
        }
    }
    pair.done(check_due("parent 2", "2026-11-09"), NOW + 4)
        .await;
    assert_eq!(tasks(&pair), ["parent 2", "sub 2"]);
}

/// When the task whose uncheck undoes a check is deleted, what the check did to other tasks
/// is forgotten, also after the undo: they keep their titles, and what was created stays.
#[sqlx::test]
async fn deleting_the_checked_task_forgets_its_check(pool: PgPool) {
    let mut pair = Pair::new(&pool).await;
    pair.done(daily("parent", "2026-11-08", ""), NOW).await;
    pair.done(Change::Subtask("parent".into(), "sub".into()), NOW)
        .await;
    let lines = "change_title\t\tsub 2\ncreate_task\t\tmade";
    pair.done(actions("sub", lines), NOW).await;
    pair.done(check_due("parent", "2026-11-08"), NOW + 1).await;
    pair.done(Change::SetParent("sub 2".into(), String::new()), NOW + 2)
        .await;
    assert!(pair.task("sub 2").title_change.is_some());
    assert!(pair.task("made").created_by.is_some());
    pair.done(delete("parent"), NOW + 3).await;
    assert_eq!(pair.task("sub 2").title_change, None);
    assert_eq!(pair.task("made").created_by, None);
    pair.done(Change::Undo(0), NOW + 4).await;
    pair.done(uncheck("parent"), NOW + 5).await;
    assert_eq!(tasks(&pair), ["made", "parent", "sub 2"]);
    assert_eq!(due(&pair.task("parent")), "2026-11-08");
}

/// A deleted task comes back only within 60 seconds and once, with its subtasks, tags, phases
/// and pauses; its timer doesn't run any more.
#[sqlx::test]
async fn an_undo_works_once_within_a_minute(pool: PgPool) {
    let mut pair = Pair::new(&pool).await;
    pair.done(daily("parent", "2026-11-08", ""), NOW).await;
    let tag = Change::AddTag("parent".into(), "own/sub".into());
    pair.done(tag, NOW).await;
    pair.done(Change::Subtask("parent".into(), "sub #x".into()), NOW)
        .await;
    pair.done(Change::StartTimer("parent".into(), "1"), NOW)
        .await;
    pair.done(actions("parent", "notify\t\t"), NOW).await;
    let before = pair.book();
    pair.done(delete("parent"), NOW).await;
    let book = pair.book();
    assert_eq!((book.tasks.len(), book.tags.len()), (0, 0));
    assert_eq!(pair.done(Change::Purge, NOW + 59).await, "0");
    pair.done(Change::Undo(0), NOW + 59).await;
    let book = pair.book();
    for (id, task) in before.tasks.iter() {
        assert_eq!(book.tasks.get(id), Some(&task.at_rest()));
    }
    let same = before.tags.iter().zip(book.tags.iter());
    assert!(same.into_iter().all(|(before, after)| before == after));
    assert_eq!(before.tags.len(), book.tags.len());
    assert_eq!(pair.done(Change::EndTimers, NOW + 60).await, "0");
    assert_eq!(pair.run(&Change::Undo(0), NOW + 59).await, Err("undo_gone"));

    pair.done(delete("parent"), NOW).await;
    assert_eq!(pair.run(&Change::Undo(1), NOW + 60).await, Err("undo_gone"));
    assert_eq!(pair.done(Change::Purge, NOW + 60).await, "1");
    assert_eq!(pair.run(&Change::Undo(1), NOW).await, Err("undo_gone"));
}

/// An undo holds the limits of open tasks, all tasks and tags; the token still works after
/// such an error.
#[sqlx::test]
async fn an_undo_holds_the_limits(pool: PgPool) {
    add_tasks(&pool, 498, "open", false, 3).await;
    add_tags(&pool, 96, "t", 3600).await;
    let mut pair = Pair::new(&pool).await;
    pair.done(New::titled("parent #own/sub"), NOW).await;
    pair.done(Change::Subtask("parent".into(), "sub".into()), NOW)
        .await;
    pair.done(delete("parent"), NOW + 1).await;
    // One place is not enough for two open tasks.
    pair.done(New::titled("other"), NOW + 2).await;
    assert_eq!(pair.run(&Change::Undo(0), NOW + 3).await, Err("task_limit"));
    pair.done(delete("other"), NOW + 4).await;
    // Nor is it for a tag and its parent.
    for name in ["n1", "n2", "n3"] {
        pair.done(Change::AddTag("open 1".into(), name.into()), NOW + 5)
            .await;
    }
    assert_eq!(pair.run(&Change::Undo(0), NOW + 6).await, Err("tag_limit"));
    pair.done(Change::RemoveTag("open 1".into(), "n3".into()), NOW + 7)
        .await;
    pair.done(Change::Undo(0), NOW + 8).await;
    let book = pair.book();
    assert_eq!((book.active_tasks(), book.tags.len()), (500, 100));

    // A completed one needs no room among the open ones, only among all.
    add_tasks(&pool, 1500, "done", true, 2).await;
    let mut pair = Pair::new(&pool).await;
    pair.done(delete("done 1"), NOW + 10).await;
    pair.done(Change::Undo(0), NOW + 11).await;
    pair.done(delete("done 1"), NOW + 12).await;
    pair.done(check("open 1"), NOW + 13).await;
    pair.done(New::titled("last"), NOW + 14).await;
    assert_eq!(
        pair.run(&Change::Undo(1), NOW + 15).await,
        Err("task_total")
    );
}

/// The tags of a deleted task are found again by handle, even when renamed, else by name in
/// any spelling, else made again with their pins. The parent of a sub tag is made too when it
/// has another name now.
#[sqlx::test]
async fn an_undo_finds_the_tags_again(pool: PgPool) {
    add_tasks(&pool, 1, "other", false, 1).await;
    let mut pair = Pair::new(&pool).await;
    pair.done(
        New::titled("deleted #shared #gone #again #home/garden"),
        NOW,
    )
    .await;
    for name in ["shared", "home"] {
        pair.done(Change::AddTag("other 1".into(), name.into()), NOW)
            .await;
    }
    pair.done(Change::Pin("tag:gone".into(), true), NOW).await;
    let before = pair.book();
    pair.done(delete("deleted"), NOW + 1).await;
    pair.done(Change::AddTag("other 1".into(), "AGAIN".into()), NOW + 2)
        .await;
    for (old, new) in [("shared", "renamed"), ("home", "house")] {
        // Renaming is not part of the book yet.
        sqlx::query("UPDATE tags SET name = $2, name_key = $2 WHERE name = $1")
            .bind(old)
            .bind(new)
            .execute(&pool)
            .await
            .unwrap();
        pair.edit(|book| {
            let id = book.tag_by_key(old).unwrap().to_owned();
            book.tags.get_mut(&id).unwrap().name = new.into();
        });
    }
    // A new tag with the old name of the renamed one is not the one the task had.
    pair.done(Change::AddTag("other 1".into(), "shared".into()), NOW + 3)
        .await;
    pair.done(Change::Undo(0), NOW + 4).await;
    let expected = ["AGAIN", "gone", "home/garden", "renamed"];
    assert_eq!(tags(&pair, "deleted"), expected);
    let after = pair.book();
    for name in ["gone", "home/garden"] {
        let id = before.tag_by_key(name).unwrap();
        assert_eq!(before.tags.get(id), after.tags.get(id));
    }
    let home = after.tag_by_key("home").unwrap();
    assert_ne!(before.tag_by_key("home"), Some(home));
}

/// The phases and pauses of a deleted task come back in the events that still exist. A task
/// that was deleted is not paused or moved meanwhile.
#[sqlx::test]
async fn an_undo_finds_the_events_again(pool: PgPool) {
    let mut pair = Pair::new(&pool).await;
    let task = daily("daily #a", "2026-11-08", "");
    pair.done(task, NOW).await;
    sqlx::raw_sql(
        "INSERT INTO events (name, name_key, start_date, end_date, created_at)
         SELECT 'event ' || g, 'event ' || g, date '2026-11-09', date '2026-11-10',
                timestamptz '2026-11-01' + g * interval '1 second'
           FROM generate_series(1, 2) g;
         INSERT INTO event_tags (event_id, tag_id) SELECT e.id, g.id FROM events e, tags g;
         INSERT INTO event_pauses (event_id, task_id) SELECT e.id, t.id FROM events e, tasks t",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut pair = Pair::new(&pool).await;
    for event in ["event 1", "event 2"] {
        let phase = Change::Phase("daily".into(), event.into(), "during");
        pair.done(phase, NOW).await;
    }
    pair.done(delete("daily"), NOW + 1).await;
    let paused = |book: &Book| {
        let count = |(_, event): (_, &Event)| event.paused.len();
        book.events.iter().map(count).sum::<usize>()
    };
    assert_eq!(paused(&pair.book()), 0);
    sqlx::query("DELETE FROM events WHERE name = 'event 1'")
        .execute(&pool)
        .await
        .unwrap();
    pair.edit(|book| {
        let id = Names::of(book).id("event 1");
        book.events.remove(&id).unwrap();
    });
    pair.done(Change::Undo(0), NOW + 2).await;
    assert_eq!(paused(&pair.book()), 1);
    assert_eq!(pair.task("daily").phases.len(), 1);
    // The pause counts again: the next day is after the event.
    pair.done(check_due("daily", "2026-11-08"), NOW + 3).await;
    assert_eq!(due(&pair.task("daily")), "2026-11-11");
}

/// A subtask deleted alone goes back to its parent, unless that is gone, full or a subtask
/// itself by now: then it is a task of its own.
#[sqlx::test]
async fn an_undo_connects_a_subtask_again(pool: PgPool) {
    add_tasks(&pool, 60, "task", false, 2).await;
    let mut pair = Pair::new(&pool).await;
    let connect = |task: &str, parent: &str| Change::SetParent(task.into(), parent.into());
    let is_subtask = |pair: &Pair<'_>| pair.task("task 1").parent.is_some();
    let mut now = NOW;
    pair.done(connect("task 1", "task 2"), now).await;

    pair.done(delete("task 1"), now).await;
    pair.done(Change::Undo(0), now).await;
    assert!(is_subtask(&pair));

    now += 100;
    pair.done(delete("task 1"), now).await;
    pair.done(connect("task 2", "task 3"), now).await;
    pair.done(Change::Undo(1), now).await;
    assert!(!is_subtask(&pair));
    pair.done(connect("task 2", ""), now).await;
    pair.done(connect("task 1", "task 2"), now).await;

    now += 100;
    pair.done(delete("task 1"), now).await;
    for i in 4..54 {
        pair.done(connect(&format!("task {i}"), "task 2"), now)
            .await;
    }
    pair.done(Change::Undo(2), now).await;
    assert!(!is_subtask(&pair));
    pair.done(connect("task 4", ""), now).await;
    pair.done(connect("task 1", "task 2"), now).await;

    now += 100;
    pair.done(delete("task 1"), now).await;
    pair.done(delete("task 2"), now).await;
    pair.done(Change::Undo(3), now).await;
    assert!(!is_subtask(&pair));
    // The parent comes back with the others, but not with this one.
    pair.done(Change::Undo(4), now).await;
    assert!(!is_subtask(&pair));
    assert!(pair.task("task 5").parent.is_some());
}

/// A reminder that has passed when the task comes back is not sent any more; one that is
/// still to come is.
#[sqlx::test]
async fn an_undo_leaves_out_passed_reminders(pool: PgPool) {
    // 13:00 there.
    let mut pair = Pair::in_zone(&pool, "Europe/Stockholm").await;
    for (title, remind, passed) in [("early", "13:00", true), ("late", "13:05", false)] {
        let new = New {
            title: title.into(),
            due: "2026-11-08".into(),
            remind,
            ..New::default()
        };
        pair.done(Change::Create(Box::new(new)), NOW).await;
        pair.done(delete(title), NOW).await;
        pair.done(Change::Undo(pair.deletes() - 1), NOW).await;
        assert_eq!(pair.task(title).reminded_for.is_some(), passed);
    }
}

/// Of timers that end together, the one whose actions are refused changes nothing but its
/// own state and sends another text; the ones before and after it are not touched.
#[sqlx::test]
async fn a_refused_timer_leaves_the_others(pool: PgPool) {
    add_tasks(&pool, 4, "task", false, 1).await;
    add_tags(&pool, 99, "t", 3600).await;
    let mut pair = Pair::new(&pool).await;
    for (task, tag) in [(1, "t1"), (2, "x/y"), (3, "t2")] {
        let lines = format!(
            "create_task\t\tmade {task}.1\nchange_title\t\tturned {task}\ncreate_task\t2\tmade {task}.2 #{tag}\nnotify\t\t"
        );
        let task = format!("task {task}");
        pair.done(Change::Actions(task.clone(), "timer_ended", lines), NOW + 1)
            .await;
        pair.done(Change::StartTimer(task, "1"), NOW + 2).await;
    }
    pair.done(Change::StartTimer("task 4".into(), "2"), NOW + 2)
        .await;
    assert_eq!(pair.done(Change::EndTimers, NOW + 61).await, "0");
    assert_eq!(pair.done(Change::EndTimers, NOW + 62).await, "3");
    let expected = [
        "made 1.1", "made 1.2", "made 3.1", "made 3.2", "task 2", "task 4", "turned 1", "turned 3",
    ];
    assert_eq!(tasks(&pair), expected);
    let failed = |task: &str| pair.task(task).timer.unwrap().failed;
    assert_eq!(failed("turned 1"), None);
    assert_eq!(failed("task 2").as_deref(), Some("tag_limit"));
    assert_eq!(failed("turned 3"), None);
    let book = pair.book();
    let mut texts: Vec<String> = book
        .notifications
        .iter()
        .map(|(_, n)| format!("{}: {}", n.title, n.body))
        .collect();
    texts.sort();
    let refused = "task 2: Time is up. The other actions were not run.";
    assert_eq!(
        texts,
        [refused, "turned 1: Time is up", "turned 3: Time is up"]
    );
    pair.check_details(&tasks(&pair), NOW + 62).await;
    // The popup shows them for 12 hours.
    let shown = |now: i64| book.timers(now * SECOND).ended.len();
    let gone = NOW + 62 + 12 * 3600;
    assert_eq!((shown(gone - 1), shown(gone)), (3, 0));
    pair.check_details(&[], gone - 1).await;
    pair.check_details(&[], gone).await;
}

/// Adds completed tasks called by the seconds between `at` and when they were checked.
async fn add_completed(pool: &PgPool, at: i64, offsets: &[i64]) {
    sqlx::query(
        "INSERT INTO tasks (title, created_at, completed_at)
         SELECT o::text, to_timestamp($1) - interval '1 day', to_timestamp($1 + o)
           FROM unnest($2::bigint[]) o",
    )
    .bind(at as f64)
    .bind(offsets)
    .execute(pool)
    .await
    .unwrap();
}

/// A completed task is removed a calendar month after its check, to the second; in a shorter
/// month on its last day. Until then the list shows it.
#[sqlx::test]
async fn old_tasks_are_removed_after_a_calendar_month(pool: PgPool) {
    distinct_moments(&pool).await;
    for (now, month_ago) in [
        ("2027-03-31 12:00:00", "2027-02-28 12:00:00"),
        ("2027-03-29 12:00:00", "2027-02-28 12:00:00"),
        ("2027-03-28 12:00:00", "2027-02-28 12:00:00"),
        ("2028-03-31 23:59:59", "2028-02-29 23:59:59"),
        ("2028-03-29 00:00:00", "2028-02-29 00:00:00"),
        ("2028-03-28 00:00:00", "2028-02-28 00:00:00"),
        ("2028-02-29 12:00:00", "2028-01-29 12:00:00"),
        ("2027-05-31 00:00:00", "2027-04-30 00:00:00"),
        ("2027-01-15 08:30:00", "2026-12-15 08:30:00"),
        ("2027-01-31 08:30:00", "2026-12-31 08:30:00"),
    ] {
        let seconds = |text: &str| {
            let text = format!("{}Z", text.replace(' ', "T"));
            text.parse::<jiff::Timestamp>().unwrap().as_second()
        };
        let (at, month_ago) = (seconds(now), seconds(month_ago));
        sqlx::raw_sql("TRUNCATE tasks CASCADE; UPDATE instance SET cleanup_after = NULL")
            .execute(&pool)
            .await
            .unwrap();
        add_completed(&pool, month_ago, &[-1, 0, 1]).await;
        let mut pair = Pair::in_zone(&pool, "Pacific/Kiritimati").await;
        let zone = Zone::named("Pacific/Kiritimati").unwrap();
        let list = pair.book().completed_list(moment(at, &zone));
        assert_eq!(list.tasks.len(), 1, "{now}");
        pair.check_details(&[], at).await;
        assert_eq!(pair.done(Change::RemoveOld, at).await, "2", "{now}");
        assert_eq!(tasks(&pair), ["1"], "{now}");
    }
}

/// An old task stays while a subtask is open or was checked later, while its rule goes on,
/// with the setting `never`, and for a day after that was changed back.
#[sqlx::test]
async fn some_old_tasks_stay(pool: PgPool) {
    let month_ago = NOW - 31 * 24 * 3600;
    add_completed(&pool, month_ago, &[-9, -8, -7, -6, -5, -4, -3, 1]).await;
    sqlx::raw_sql(
        "UPDATE instance SET cleanup_after = NULL;
         UPDATE tasks SET parent_id = (SELECT id FROM tasks WHERE title = '-9')
          WHERE title = '1';
         UPDATE tasks SET parent_id = (SELECT id FROM tasks WHERE title = '-8')
          WHERE title = '-7';
         UPDATE tasks SET parent_id = (SELECT id FROM tasks WHERE title = '-6'),
                completed_at = NULL
          WHERE title = '-5';
         UPDATE tasks SET due_date = '2026-01-01' WHERE title IN ('-4', '-3');
         INSERT INTO task_recurrence (task_id, kind, anchor, active)
         SELECT id, 'monthly_last', '2026-01-01', title = '-4' FROM tasks
          WHERE title IN ('-4', '-3')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut pair = Pair::new(&pool).await;
    for (keep, code) in [("never", None), ("always", Some("keep_invalid"))] {
        assert_eq!(pair.run(&Change::Keep(keep), NOW).await.err(), code);
        assert_eq!(pair.done(Change::RemoveOld, NOW).await, "0");
    }
    pair.check_details(&[], NOW).await;
    pair.done(Change::Keep("month"), NOW).await;
    // Choosing it again doesn't start the day again.
    pair.done(Change::Keep("month"), NOW + 60).await;
    let day = 24 * 3600;
    assert_eq!(pair.done(Change::RemoveOld, NOW + day - 1).await, "0");
    assert_eq!(pair.book().tasks.len(), 8);
    // November has 30 days, so on 2026-11-09 all but the last are more than a month old.
    let removed = pair.done(Change::RemoveOld, NOW + day).await;
    assert_eq!(removed, "5", "{:?}", tasks(&pair));
    assert_eq!(tasks(&pair), ["-4", "-5", "-6"]);
}
