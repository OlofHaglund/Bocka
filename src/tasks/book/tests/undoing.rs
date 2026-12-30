//! Checking, timers, deleting and removing, and what undoes them, at every limit and in the
//! rare cases that random changes seldom meet. [`super::pair`] makes the changes.

use super::{
    super::{
        super::{recurrence::Rule, validation::parse_date},
        Book, new_handle,
        records::{Event, Repeat, Task},
        zone::Zone,
    },
    NOW,
    forms::{EventValues, PlanValues},
    moment,
    operations::{add_tags, add_tasks},
    pair::{Change, Names, New, Steps},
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
fn tasks(owner: &Steps) -> Vec<String> {
    Names::of(&owner.book()).tasks
}

/// The names of the tags of a task.
fn tags(owner: &Steps, task: &str) -> Vec<String> {
    let book = owner.book();
    let tags = book.tags_of_task(&Names::of(&book).id(task));
    tags.into_iter().map(|tag| tag.name).collect()
}

/// A subtask that was reopened under a completed parent gets the parent's time when the
/// parent is checked again, so both leave the lists together.
#[test]
fn a_reopened_subtask_is_completed_at_the_time_of_its_parent() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 2, "task", false, 3);
    let change = Change::SetParent("task 2".into(), "task 1".into());
    owner.done(change, NOW);
    let check_all = || Change::Check("task 1".into(), String::new(), true);
    owner.done(check_all(), NOW + 1);
    owner.done(uncheck("task 2"), NOW + 2);
    assert_eq!(owner.task("task 2").completed_at, None);
    owner.done(check_all(), NOW + 3);
    let at = Some((NOW + 1) * SECOND);
    let times = ["task 1", "task 2"].map(|task| owner.task(task).completed_at);
    assert_eq!(times, [at, at]);
}

/// Saving the dates of a completed task whose rule ended, without changing them, keeps the
/// rule as it was: after an uncheck it has its last day again.
#[test]
fn saving_the_same_dates_keeps_an_ended_rule() {
    let mut owner = Steps::new();
    owner.done(daily("run", "2026-11-08", "2026-11-08"), NOW);
    owner.done(check_due("run", "2026-11-08"), NOW + 1);
    let before = owner.task("run");
    assert!(before.completed_at.is_some() && before.active_repeat().is_none());
    let same = New {
        due: "2026-11-08".into(),
        ..New::default()
    };
    owner.done(Change::Dates("run".into(), Box::new(same)), NOW + 2);
    assert_eq!(owner.task("run"), before);
}

/// At most 500 open tasks: unchecking one more is refused and nothing is saved.
#[test]
fn an_uncheck_holds_the_task_limit() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 500, "open", false, 3);
    add_tasks(&mut owner, 1, "done", true, 2);
    assert_eq!(owner.run(&uncheck("done 1"), NOW), Err("task_limit"));
    assert!(owner.task("done 1").completed_at.is_some());
    owner.done(delete("open 1"), NOW + 1);
    owner.done(uncheck("done 1"), NOW + 2);
    assert_eq!(owner.task("done 1").completed_at, None);
}

/// What the actions created is removed before the limit is looked at, so an uncheck has room.
/// When the owner changed the created task it stays, and then the limit refuses the uncheck
/// with everything it would undo.
#[test]
fn an_uncheck_first_removes_what_the_check_created() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 500, "open", false, 3);
    let lines = "create_task\t\tmade\nchange_title\t\tturned";
    owner.done(actions("open 1", lines), NOW);
    owner.done(check("open 1"), NOW + 1);
    assert_eq!(owner.book().active_tasks(), 500);
    owner.done(uncheck("turned"), NOW + 2);
    assert_eq!(owner.book().active_tasks(), 500);
    assert!(!tasks(&owner).contains(&"made".into()));
    assert!(tasks(&owner).contains(&"open 1".into()));

    owner.done(check("open 1"), NOW + 3);
    let change = Change::Description("made".into(), "x".into());
    owner.done(change, NOW + 4);
    assert_eq!(owner.run(&uncheck("turned"), NOW + 5), Err("task_limit"));
    assert!(owner.task("made").created_by.is_some());
    assert!(owner.task("turned").title_change.is_some());
    owner.done(delete("made"), NOW + 6);
    owner.done(uncheck("turned"), NOW + 7);
    assert_eq!(owner.task("open 1").title_change, None);
}

/// A repeating task that moves on opens its subtasks again, within the limit. Otherwise the
/// check is refused and the task stays where it was.
#[test]
fn reopening_subtasks_holds_the_task_limit() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 497, "open", false, 3);
    owner.done(daily("daily", "2026-11-08", ""), NOW);
    for title in ["sub 1", "sub 2"] {
        let subtask = Change::Subtask("daily".into(), title.into());
        owner.done(subtask, NOW);
        owner.done(check(title), NOW);
    }
    owner.done(New::titled("499"), NOW + 1);
    let refused = owner.run(&check_due("daily", "2026-11-08"), NOW + 2);
    assert_eq!(refused, Err("task_limit"));
    assert_eq!(due(&owner.task("daily")), "2026-11-08");
    owner.done(delete("499"), NOW + 3);
    owner.done(check_due("daily", "2026-11-08"), NOW + 4);
    assert_eq!(due(&owner.task("daily")), "2026-11-09");
    assert_eq!(owner.task("sub 1").completed_at, None);
    assert_eq!(owner.book().active_tasks(), 500);
}

/// When an action reaches the limit of open tasks, nothing of the check is saved.
#[test]
fn actions_hold_the_task_limit() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 500, "open", false, 3);
    let two = "change_title\t\tturned\nnotify\t\t\ncreate_task\t\tmade 1\ncreate_task\t\tmade 2";
    owner.done(actions("open 1", two), NOW);
    assert_eq!(owner.run(&check("open 1"), NOW + 1), Err("task_limit"));
    let book = owner.book();
    assert_eq!(book.tasks.len(), 500);
    assert_eq!(owner.task("open 1").completed_at, None);
    assert!(book.notifications.is_empty());
    owner.done(actions("open 1", "create_task\t\tmade 1"), NOW + 2);
    owner.done(check("open 1"), NOW + 3);
    assert!(tasks(&owner).contains(&"made 1".into()));
}

/// The same with 2,000 tasks in all.
#[test]
fn actions_hold_the_limit_of_all_tasks() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 1999, "done", true, 3);
    add_tasks(&mut owner, 1, "open", false, 2);
    owner.done(actions("open 1", "create_task\t\tmade"), NOW);
    assert_eq!(owner.run(&check("open 1"), NOW + 1), Err("task_total"));
    assert_eq!(owner.task("open 1").completed_at, None);
    owner.done(delete("done 1"), NOW + 2);
    owner.done(check("open 1"), NOW + 3);
}

/// The tags of an action count toward the 100 tags, with their parents.
#[test]
fn actions_hold_the_tag_limit() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 1, "open", false, 1);
    add_tags(&mut owner, 99, "t", 3600);
    owner.done(actions("open 1", "create_task\t\tmade #a/b"), NOW);
    assert_eq!(owner.run(&check("open 1"), NOW + 1), Err("tag_limit"));
    assert_eq!(owner.task("open 1").completed_at, None);
    owner.done(actions("open 1", "create_task\t\tmade #a #T1"), NOW + 2);
    owner.done(check("open 1"), NOW + 3);
    assert_eq!(tags(&owner, "made"), ["a", "t1"]);
}

/// A created task has the tags of the action, and those of its source as far as 10 allow.
#[test]
fn a_created_task_has_at_most_ten_tags() {
    let mut owner = Steps::new();
    add_tags(&mut owner, 12, "t", 3600);
    let source = Change::Create(Box::new(New {
        title: "source".into(),
        tags: (1..=10).map(|i| format!("t{i}")).collect(),
        ..New::default()
    }));
    owner.done(source, NOW);
    let line = "create_task\t3\tmade #T2 #t11 #t12";
    owner.done(actions("source", line), NOW + 1);
    owner.done(check("source"), NOW + 2);
    let expected = [
        "t1", "t10", "t11", "t12", "t2", "t3", "t4", "t5", "t6", "t7",
    ];
    assert_eq!(tags(&owner, "made"), expected);
    assert_eq!(due(&owner.task("made")), "2026-11-11");
}

/// The last occurrence completes the task and ends its rule; an uncheck brings both back.
/// The rule ends at its last day, and at the end of the accepted dates.
#[test]
fn a_rule_that_ended_goes_on_after_an_uncheck() {
    let mut owner = Steps::new();
    for (title, day, until) in [
        ("until", "2026-11-08", "2026-11-08"),
        ("end", "2100-12-31", ""),
    ] {
        owner.done(daily(title, day, until), NOW);
        owner.done(Change::Subtask(title.into(), format!("{title} sub")), NOW);
        for now in [NOW + 1, NOW + 40 * 24 * 3600] {
            owner.done(check_due(title, day), now);
            let task = owner.task(title);
            assert_eq!((due(&task).as_str(), task.active_repeat()), (day, None));
            assert_eq!(task.completed_at, Some(now * SECOND));
            // Again changes nothing.
            owner.done(check_due(title, day), now + 1);
            owner.done(uncheck(title), now + 2);
            let task = owner.task(title);
            assert!(task.active_repeat().is_some() && task.completed_at.is_none());
            // An uncheck leaves the subtasks as they are.
            let subtask = owner.task(&format!("{title} sub"));
            assert_eq!(subtask.completed_at, Some((NOW + 1) * SECOND));
        }
    }
}

/// A repeating task that counts from the day it is done can move to an earlier date than it
/// had, and its start date moves as far, but not before 2000-01-01: a record with an earlier
/// date could not be read again. An uncheck brings back both dates as they were.
#[test]
fn a_check_keeps_the_start_date_in_the_accepted_dates() {
    let mut owner = Steps::new();
    let task = New {
        title: "task".into(),
        start: "2000-01-02".into(),
        due: "2026-11-20".into(),
        recur: "after_done",
        n: "3",
        unit: "day",
        ..New::default()
    };
    owner.done(Change::Create(Box::new(task)), NOW);
    let dates = |owner: &Steps| {
        let task = owner.task("task");
        (due(&task), task.start.unwrap().to_string())
    };
    owner.done(check_due("task", "2026-11-20"), NOW + 1);
    assert_eq!(dates(&owner), ("2026-11-11".into(), "2000-01-01".into()));
    owner.done(uncheck("task"), NOW + 2);
    assert_eq!(dates(&owner), ("2026-11-20".into(), "2000-01-02".into()));
}

/// A repeating task can only be unchecked on the day it was checked, once.
#[test]
fn a_repeating_task_is_unchecked_on_the_same_day_only() {
    let mut owner = Steps::in_zone("Pacific/Kiritimati");
    // There it is 2026-11-09 02:00, and midnight comes 22 hours later.
    let midnight = NOW + 22 * 3600;
    owner.done(daily("daily", "2026-11-09", ""), NOW);
    owner.done(check_due("daily", "2026-11-09"), NOW);
    owner.done(uncheck("daily"), midnight);
    assert_eq!(due(&owner.task("daily")), "2026-11-10");
    owner.done(uncheck("daily"), midnight - 1);
    assert_eq!(due(&owner.task("daily")), "2026-11-09");
    owner.done(uncheck("daily"), midnight - 1);
    assert_eq!(due(&owner.task("daily")), "2026-11-09");
}

/// An uncheck removes what the check created only while nobody has changed it. A change that
/// was taken back is none.
#[test]
fn an_uncheck_leaves_changed_tasks() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 1, "source", false, 1);
    let line = "create_task\t1\tmade #a/b";
    owner.done(actions("source 1", line), NOW);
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
        owner.done(check("source 1"), now);
        let shown = format!("{changes:?}");
        for change in changes {
            owner.done(change, now + 1);
        }
        owner.done(uncheck("source 1"), now + 2);
        let left: Vec<String> = tasks(&owner)
            .into_iter()
            .filter(|name| name.starts_with("made"))
            .collect();
        assert_eq!(left.len(), usize::from(stays), "{shown}");
        for task in left {
            assert_eq!(owner.task(&task).created_by, None);
            owner.done(delete(&task), now + 3);
        }
        // The tags of the created task went with it.
        assert_eq!(owner.book().tags.len(), 0, "{shown}");
    }
}

/// The checks of a repeating parent with its subtasks are undone together, and each of a
/// task that doesn't repeat on its own. A title that the owner typed since stays.
#[test]
fn an_uncheck_puts_titles_back() {
    let mut owner = Steps::new();
    owner.done(daily("parent", "2026-11-08", ""), NOW);
    owner.done(Change::Subtask("parent".into(), "sub".into()), NOW);
    owner.done(actions("parent", "change_title\t\tparent 2"), NOW);
    let lines = "change_title\t\tsub 2\ncreate_task\t\tmade\nnotify\t\t";
    owner.done(actions("sub", lines), NOW);
    owner.done(check_due("parent", "2026-11-08"), NOW + 1);
    assert_eq!(tasks(&owner), ["made", "parent 2", "sub 2"]);
    assert_eq!(owner.book().notifications.len(), 1);
    let sub = owner.task("sub 2");
    assert_eq!(sub.original_title.as_deref(), Some("sub"));
    owner.done(uncheck("parent 2"), NOW + 2);
    assert_eq!(tasks(&owner), ["parent", "sub"]);
    assert_eq!(owner.task("sub").original_title, None);
    assert!(owner.book().notifications.is_empty());

    // The next occurrence starts with the first titles, and then the actions change them again.
    owner.done(check_due("parent", "2026-11-08"), NOW + 3);
    owner.done(actions("parent 2", ""), NOW + 4);
    owner.done(actions("sub 2", ""), NOW + 4);
    owner.done(check_due("parent 2", "2026-11-09"), NOW + 5);
    assert_eq!(tasks(&owner), ["made", "parent", "sub"]);
    owner.done(uncheck("parent"), NOW + 6);
    assert_eq!(tasks(&owner), ["made", "parent 2", "sub 2"]);
    owner.done(Change::Title("sub 2".into(), "typed".into()), NOW + 7);
    owner.done(check_due("parent 2", "2026-11-09"), NOW + 8);
    assert_eq!(tasks(&owner), ["made", "parent", "typed"]);
}

/// Without a repeat rule there is no next occurrence that brings the first title back: the
/// titles of now stay, also when a new rule is set later.
#[test]
fn removing_the_rule_keeps_the_titles() {
    let mut owner = Steps::new();
    owner.done(daily("parent", "2026-11-08", ""), NOW);
    owner.done(Change::Subtask("parent".into(), "sub".into()), NOW);
    for task in ["parent", "sub"] {
        let line = format!("change_title\t\t{task} 2");
        owner.done(actions(task, &line), NOW);
    }
    owner.done(check_due("parent", "2026-11-08"), NOW + 1);
    for task in ["parent 2", "sub 2"] {
        assert!(owner.task(task).original_title.is_some());
        owner.done(actions(task, ""), NOW + 2);
    }
    for recur in ["", "monthly_last"] {
        let dates = New {
            due: "2026-11-09".into(),
            recur,
            ..New::default()
        };
        let change = Change::Dates("parent 2".into(), Box::new(dates));
        owner.done(change, NOW + 3);
        for task in ["parent 2", "sub 2"] {
            assert_eq!(owner.task(task).original_title, None);
        }
    }
    owner.done(check_due("parent 2", "2026-11-09"), NOW + 4);
    assert_eq!(tasks(&owner), ["parent 2", "sub 2"]);
}

/// When the task whose uncheck undoes a check is deleted, what the check did to other tasks
/// is forgotten, also after the undo: they keep their titles, and what was created stays.
#[test]
fn deleting_the_checked_task_forgets_its_check() {
    let mut owner = Steps::new();
    owner.done(daily("parent", "2026-11-08", ""), NOW);
    owner.done(Change::Subtask("parent".into(), "sub".into()), NOW);
    let lines = "change_title\t\tsub 2\ncreate_task\t\tmade";
    owner.done(actions("sub", lines), NOW);
    owner.done(check_due("parent", "2026-11-08"), NOW + 1);
    owner.done(Change::SetParent("sub 2".into(), String::new()), NOW + 2);
    assert!(owner.task("sub 2").title_change.is_some());
    assert!(owner.task("made").created_by.is_some());
    owner.done(delete("parent"), NOW + 3);
    assert_eq!(owner.task("sub 2").title_change, None);
    assert_eq!(owner.task("made").created_by, None);
    owner.done(Change::Undo(0), NOW + 4);
    owner.done(uncheck("parent"), NOW + 5);
    assert_eq!(tasks(&owner), ["made", "parent", "sub 2"]);
    assert_eq!(due(&owner.task("parent")), "2026-11-08");
}

/// A deleted task comes back only within 60 seconds and once, with its subtasks, tags, phases
/// and pauses; its timer doesn't run any more.
#[test]
fn an_undo_works_once_within_a_minute() {
    let mut owner = Steps::new();
    owner.done(daily("parent", "2026-11-08", ""), NOW);
    let tag = Change::AddTag("parent".into(), "own/sub".into());
    owner.done(tag, NOW);
    owner.done(Change::Subtask("parent".into(), "sub #x".into()), NOW);
    owner.done(Change::StartTimer("parent".into(), "1"), NOW);
    owner.done(actions("parent", "notify\t\t"), NOW);
    let before = owner.book();
    owner.done(delete("parent"), NOW);
    let book = owner.book();
    assert_eq!((book.tasks.len(), book.tags.len()), (0, 0));
    assert_eq!(owner.done(Change::Purge, NOW + 59), "0");
    owner.done(Change::Undo(0), NOW + 59);
    let book = owner.book();
    for (id, task) in before.tasks.iter() {
        assert_eq!(book.tasks.get(id), Some(&task.at_rest()));
    }
    let same = before.tags.iter().zip(book.tags.iter());
    assert!(same.into_iter().all(|(before, after)| before == after));
    assert_eq!(before.tags.len(), book.tags.len());
    assert_eq!(owner.done(Change::EndTimers, NOW + 60), "0");
    assert_eq!(owner.run(&Change::Undo(0), NOW + 59), Err("undo_gone"));

    owner.done(delete("parent"), NOW);
    assert_eq!(owner.run(&Change::Undo(1), NOW + 60), Err("undo_gone"));
    assert_eq!(owner.done(Change::Purge, NOW + 60), "1");
    assert_eq!(owner.run(&Change::Undo(1), NOW), Err("undo_gone"));
}

/// An undo holds the limits of open tasks, all tasks and tags; the token still works after
/// such an error.
#[test]
fn an_undo_holds_the_limits() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 498, "open", false, 3);
    add_tags(&mut owner, 96, "t", 3600);
    owner.done(New::titled("parent #own/sub"), NOW);
    owner.done(Change::Subtask("parent".into(), "sub".into()), NOW);
    owner.done(delete("parent"), NOW + 1);
    // One place is not enough for two open tasks.
    owner.done(New::titled("other"), NOW + 2);
    assert_eq!(owner.run(&Change::Undo(0), NOW + 3), Err("task_limit"));
    owner.done(delete("other"), NOW + 4);
    // Nor is it for a tag and its parent.
    for name in ["n1", "n2", "n3"] {
        owner.done(Change::AddTag("open 1".into(), name.into()), NOW + 5);
    }
    assert_eq!(owner.run(&Change::Undo(0), NOW + 6), Err("tag_limit"));
    owner.done(Change::RemoveTag("open 1".into(), "n3".into()), NOW + 7);
    owner.done(Change::Undo(0), NOW + 8);
    let book = owner.book();
    assert_eq!((book.active_tasks(), book.tags.len()), (500, 100));

    // A completed one needs no room among the open ones, only among all.
    add_tasks(&mut owner, 1500, "done", true, 2);
    owner.done(delete("done 1"), NOW + 10);
    owner.done(Change::Undo(2), NOW + 11);
    owner.done(delete("done 1"), NOW + 12);
    owner.done(check("open 1"), NOW + 13);
    owner.done(New::titled("last"), NOW + 14);
    assert_eq!(owner.run(&Change::Undo(3), NOW + 15), Err("task_total"));
}

/// The tags of a deleted task are found again by handle, even when renamed, else by name in
/// any spelling, else made again with their pins. The parent of a sub tag is made too when it
/// has another name now.
#[test]
fn an_undo_finds_the_tags_again() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 1, "other", false, 1);
    owner.done(
        New::titled("deleted #shared #gone #again #home/garden"),
        NOW,
    );
    for name in ["shared", "home"] {
        owner.done(Change::AddTag("other 1".into(), name.into()), NOW);
    }
    owner.done(Change::Pin("tag:gone".into(), true), NOW);
    let before = owner.book();
    owner.done(delete("deleted"), NOW + 1);
    owner.done(Change::AddTag("other 1".into(), "AGAIN".into()), NOW + 2);
    for (old, new) in [("shared", "renamed"), ("home", "house")] {
        owner.done(Change::RenameTag(old.into(), new.into()), NOW + 2);
    }
    // A new tag with the old name of the renamed one is not the one the task had.
    owner.done(Change::AddTag("other 1".into(), "shared".into()), NOW + 3);
    owner.done(Change::Undo(0), NOW + 4);
    let expected = ["AGAIN", "gone", "home/garden", "renamed"];
    assert_eq!(tags(&owner, "deleted"), expected);
    let after = owner.book();
    for name in ["gone", "home/garden"] {
        let id = before.tag_by_key(name).unwrap();
        assert_eq!(before.tags.get(id), after.tags.get(id));
    }
    let home = after.tag_by_key("home").unwrap();
    assert_ne!(before.tag_by_key("home"), Some(home));
}

/// The phases and pauses of a deleted task come back in the events that still exist. A task
/// that was deleted is not paused or moved meanwhile.
#[test]
fn an_undo_finds_the_events_again() {
    let mut owner = Steps::new();
    let task = daily("daily #a", "2026-11-08", "");
    owner.done(task, NOW);
    for event in ["event 1", "event 2"] {
        let days = ("2026-11-09", "2026-11-10");
        let event = EventValues::new(event, days, &["a"], &["daily"]);
        owner.done(Change::CreateEvent(event, String::new()), NOW);
    }
    for event in ["event 1", "event 2"] {
        let phase = Change::Phase("daily".into(), event.into(), "during");
        owner.done(phase, NOW);
    }
    owner.done(delete("daily"), NOW + 1);
    let paused = |book: &Book| {
        let count = |(_, event): (_, &Event)| event.paused.len();
        book.events.iter().map(count).sum::<usize>()
    };
    assert_eq!(paused(&owner.book()), 0);
    owner.done(Change::DeleteEvent("event 1".into()), NOW + 1);
    owner.done(Change::Undo(0), NOW + 2);
    assert_eq!(paused(&owner.book()), 1);
    assert_eq!(owner.task("daily").phases.len(), 1);
    // The pause counts again: the next day is after the event.
    owner.done(check_due("daily", "2026-11-08"), NOW + 3);
    assert_eq!(due(&owner.task("daily")), "2026-11-11");
}

/// The deleted task is paused again by the event templates that still exist, each exactly
/// once and in order next to the others, and an event made from one skips it.
#[test]
fn an_undo_finds_the_event_templates_again() {
    let mut owner = Steps::new();
    owner.done(daily("daily #a", "2026-11-08", ""), NOW);
    owner.done(daily("other", "2026-11-08", ""), NOW);
    let plan = |name: &str, pauses: &[&str]| {
        let mut plan = PlanValues::new(name, &["a"], "");
        plan.pauses = pauses.iter().map(|task| task.to_string()).collect();
        Change::SaveEventTemplate(String::new(), plan)
    };
    owner.done(plan("both", &["daily", "other"]), NOW);
    owner.done(plan("gone", &["daily"]), NOW);
    owner.done(plan("changed", &["daily"]), NOW);
    owner.done(plan("never", &["other"]), NOW);
    let before = owner.book();
    let pauses = |book: &Book, name: &str| {
        let mut plans = book.event_templates.iter();
        let (_, plan) = plans.find(|(_, plan)| plan.name == name).unwrap();
        plan.paused.clone()
    };
    let of = |book: &Book| ["both", "changed", "never"].map(|name| pauses(book, name).len());
    assert_eq!(of(&before), [2, 1, 1]);

    owner.done(delete("daily"), NOW + 1);
    assert_eq!(of(&owner.book()), [1, 0, 1]);
    owner.done(Change::DeleteTemplate("et:gone".into()), NOW + 1);
    // Saved again meanwhile, with another task: that stays.
    let mut changed = PlanValues::new("changed", &["a"], "");
    changed.pauses = vec!["other".into()];
    let change = Change::SaveEventTemplate("et:changed".into(), changed);
    owner.done(change, NOW + 1);
    owner.done(Change::Undo(0), NOW + 2);
    let after = owner.book();
    assert_eq!(of(&after), [2, 2, 1]);
    assert_eq!(pauses(&after, "both"), pauses(&before, "both"));
    let list = pauses(&after, "changed");
    assert!(list.is_sorted() && list[0] != list[1]);
    assert_eq!(owner.run(&Change::Undo(0), NOW + 3), Err("undo_gone"));
    assert_eq!(of(&owner.book()), [2, 2, 1]);
    // The Templates page shows both names.
    let shown = after.templates();
    let shown = shown.events.iter().find(|plan| plan.name == "both");
    assert_eq!(shown.unwrap().pauses.len(), 2);
}

/// Like an event, a template doesn't pause the task again when its rule has ended.
#[test]
fn an_undo_leaves_an_ended_rule_out_of_the_templates() {
    let mut owner = Steps::new();
    owner.done(daily("daily #a", "2026-11-08", "2026-11-08"), NOW);
    let mut plan = PlanValues::new("trip", &["a"], "");
    plan.pauses = vec!["daily".into()];
    owner.done(Change::SaveEventTemplate(String::new(), plan), NOW);
    owner.done(check_due("daily", "2026-11-08"), NOW + 1);
    assert!(owner.task("daily").completed_at.is_some());
    owner.done(delete("daily"), NOW + 2);
    owner.done(Change::Undo(0), NOW + 3);
    let book = owner.book();
    let (_, plan) = book.event_templates.iter().next().unwrap();
    assert!(plan.paused.is_empty());
}

/// A subtask deleted alone goes back to its parent, unless that is gone, full or a subtask
/// itself by now: then it is a task of its own.
#[test]
fn an_undo_connects_a_subtask_again() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 60, "task", false, 2);
    let connect = |task: &str, parent: &str| Change::SetParent(task.into(), parent.into());
    let is_subtask = |owner: &Steps| owner.task("task 1").parent.is_some();
    let mut now = NOW;
    owner.done(connect("task 1", "task 2"), now);

    owner.done(delete("task 1"), now);
    owner.done(Change::Undo(0), now);
    assert!(is_subtask(&owner));

    now += 100;
    owner.done(delete("task 1"), now);
    owner.done(connect("task 2", "task 3"), now);
    owner.done(Change::Undo(1), now);
    assert!(!is_subtask(&owner));
    owner.done(connect("task 2", ""), now);
    owner.done(connect("task 1", "task 2"), now);

    now += 100;
    owner.done(delete("task 1"), now);
    for i in 4..54 {
        owner.done(connect(&format!("task {i}"), "task 2"), now);
    }
    owner.done(Change::Undo(2), now);
    assert!(!is_subtask(&owner));
    owner.done(connect("task 4", ""), now);
    owner.done(connect("task 1", "task 2"), now);

    now += 100;
    owner.done(delete("task 1"), now);
    owner.done(delete("task 2"), now);
    owner.done(Change::Undo(3), now);
    assert!(!is_subtask(&owner));
    // The parent comes back with the others, but not with this one.
    owner.done(Change::Undo(4), now);
    assert!(!is_subtask(&owner));
    assert!(owner.task("task 5").parent.is_some());
}

/// A reminder that has passed when the task comes back is not sent any more; one that is
/// still to come is.
#[test]
fn an_undo_leaves_out_passed_reminders() {
    let mut owner = Steps::in_zone("Europe/Stockholm");
    // 13:00 there.
    for (title, remind, passed) in [("early", "13:00", true), ("late", "13:05", false)] {
        let new = New {
            title: title.into(),
            due: "2026-11-08".into(),
            remind,
            ..New::default()
        };
        owner.done(Change::Create(Box::new(new)), NOW);
        owner.done(delete(title), NOW);
        owner.done(Change::Undo(owner.deletes() - 1), NOW);
        assert_eq!(owner.task(title).reminded_for.is_some(), passed);
    }
}

/// Of timers that end together, the one whose actions are refused changes nothing but its
/// own state and sends another text; the ones before and after it are not touched.
#[test]
fn a_refused_timer_leaves_the_others() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 4, "task", false, 1);
    add_tags(&mut owner, 99, "t", 3600);
    for (task, tag) in [(1, "t1"), (2, "x/y"), (3, "t2")] {
        let lines = format!(
            "create_task\t\tmade {task}.1\nchange_title\t\tturned {task}\ncreate_task\t2\tmade {task}.2 #{tag}\nnotify\t\t"
        );
        let task = format!("task {task}");
        owner.done(Change::Actions(task.clone(), "timer_ended", lines), NOW + 1);
        owner.done(Change::StartTimer(task, "1"), NOW + 2);
    }
    owner.done(Change::StartTimer("task 4".into(), "2"), NOW + 2);
    assert_eq!(owner.done(Change::EndTimers, NOW + 61), "0");
    assert_eq!(owner.done(Change::EndTimers, NOW + 62), "3");
    let expected = [
        "made 1.1", "made 1.2", "made 3.1", "made 3.2", "task 2", "task 4", "turned 1", "turned 3",
    ];
    assert_eq!(tasks(&owner), expected);
    let failed = |task: &str| owner.task(task).timer.unwrap().failed;
    assert_eq!(failed("turned 1"), None);
    assert_eq!(failed("task 2").as_deref(), Some("tag_limit"));
    assert_eq!(failed("turned 3"), None);
    let book = owner.book();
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
    owner.check_dialogs(NOW + 62);
    // The popup shows them for 12 hours.
    let shown = |now: i64| book.timers(now * SECOND).ended.len();
    let gone = NOW + 62 + 12 * 3600;
    assert_eq!((shown(gone - 1), shown(gone)), (3, 0));
}

/// Adds completed tasks called by the seconds between `at` and when they were checked.
fn add_completed(owner: &mut Steps, at: i64, offsets: &[i64]) {
    owner.edit(|book| {
        for offset in offsets {
            let task = Task {
                title: offset.to_string(),
                created_at: (at - 24 * 3600) * SECOND,
                completed_at: Some((at + offset) * SECOND),
                ..Task::default()
            };
            book.tasks.insert(&new_handle("test", "").unwrap(), task);
        }
    });
}

/// A completed task is removed a calendar month after its check, to the second; in a shorter
/// month on its last day. Until then the list shows it.
#[test]
fn old_tasks_are_removed_after_a_calendar_month() {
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
        let mut owner = Steps::in_zone("Pacific/Kiritimati");
        add_completed(&mut owner, month_ago, &[-1, 0, 1]);
        let zone = Zone::named("Pacific/Kiritimati").unwrap();
        let list = owner.book().completed_list(moment(at, &zone));
        assert_eq!(list.tasks.len(), 1, "{now}");
        assert_eq!(owner.done(Change::RemoveOld, at), "2", "{now}");
        assert_eq!(tasks(&owner), ["1"], "{now}");
    }
}

/// An old task stays while a subtask is open or was checked later, while its rule goes on,
/// with the setting `never`, and for a day after that was changed back.
#[test]
fn some_old_tasks_stay() {
    let mut owner = Steps::new();
    let month_ago = NOW - 31 * 24 * 3600;
    add_completed(&mut owner, month_ago, &[-9, -8, -7, -6, -5, -4, -3, 1]);
    owner.edit(|book| {
        let names = Names::of(book);
        for (task, parent) in [("1", "-9"), ("-7", "-8"), ("-5", "-6")] {
            let task = book.tasks.get_mut(&names.id(task)).unwrap();
            task.parent = Some(names.id(parent));
        }
        let open = book.tasks.get_mut(&names.id("-5")).unwrap();
        open.completed_at = None;
        let new_year = parse_date("2026-01-01").unwrap();
        for (task, active) in [("-4", true), ("-3", false)] {
            let task = book.tasks.get_mut(&names.id(task)).unwrap();
            task.due = new_year;
            task.repeat = Some(Repeat {
                active,
                ..Repeat::new(Rule::MonthlyLast, None, new_year.unwrap())
            });
        }
    });
    for (keep, code) in [("never", None), ("always", Some("keep_invalid"))] {
        assert_eq!(owner.run(&Change::Keep(keep), NOW).err(), code);
        assert_eq!(owner.done(Change::RemoveOld, NOW), "0");
    }
    owner.done(Change::Keep("month"), NOW);
    // Choosing it again doesn't start the day again.
    owner.done(Change::Keep("month"), NOW + 60);
    let day = 24 * 3600;
    assert_eq!(owner.done(Change::RemoveOld, NOW + day - 1), "0");
    assert_eq!(owner.book().tasks.len(), 8);
    // November has 30 days, so on 2026-11-09 all but the last are more than a month old.
    let removed = owner.done(Change::RemoveOld, NOW + day);
    assert_eq!(removed, "5", "{:?}", tasks(&owner));
    assert_eq!(tasks(&owner), ["-4", "-5", "-6"]);
}
