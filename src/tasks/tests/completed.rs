//! Tests for old completed tasks (TK016, `design/task-model.md` "Old completed
//! tasks"): the list, the setting and the removal, all with an injected `now`. Expected values are the validation checks and abuse cases of
//! `user-stories/TK016-Old-Completed-Tasks.md`. The server functions, the page,
//! unchecking and deleting from the list are in `http/completed.rs`, restores in
//! `backup/tests/completed.rs`.

use super::templates::seed_event_templates;
use super::{
    NOW,
    app::{completed_list, delete_task, remove_old_completed, set_keep, undo_delete_task},
    at, count, create_tagged, tag_names,
};
use crate::auth::tests::data::{
    add_many, add_task, change, complete_at, edit_task, edit_tasks, look, mondays, one_event,
    remove_rows, remove_tasks, seed_events, seed_views, tags, task_called, task_titles, tasks,
    time,
};
use crate::clock::{self, MINUTE, SECOND};
use crate::tasks::{
    actions::parse_actions,
    book::records::{CreatedBy, Notification, Task, Timer, TitleChange},
    phases::Phase,
};
use crate::{storage::file::Storage, tasks::error::TaskError};

/// One day in seconds.
const DAY: i64 = 86_400;

/// Adds a task checked at `completed` (a [`time`]; `None`: open), created a day
/// before, with the parent `parent`; returns its handle.
async fn put(
    storage: &Storage,
    title: &str,
    completed: Option<&str>,
    parent: Option<&str>,
) -> String {
    let completed_at = completed.map(time);
    let task = Task {
        title: title.into(),
        created_at: completed_at.unwrap_or_else(|| time("2020-01-01 00:00Z")) - clock::DAY,
        completed_at,
        parent: parent.map(str::to_owned),
        ..Task::default()
    };
    add_task(storage, task).await
}

/// The titles of all stored tasks, sorted.
async fn stored(storage: &Storage) -> Vec<String> {
    task_titles(storage).await
}

/// The titles of the completed stored tasks, sorted.
async fn stored_completed(storage: &Storage) -> Vec<String> {
    let mut all = tasks(storage).await;
    all.retain(|(_, task)| task.completed_at.is_some());
    let mut titles: Vec<String> = all.into_iter().map(|(_, task)| task.title).collect();
    titles.sort();
    titles
}

/// The titles of the list at `now` in UTC, in its order.
async fn listed(storage: &Storage, now: i64) -> Vec<String> {
    let found = completed_list(storage, "UTC", Some(now)).await.unwrap();
    found.tasks.into_iter().map(|t| t.title).collect()
}

/// The setting and the hold-back instant (Unix seconds).
async fn instance(storage: &Storage) -> (String, Option<i64>) {
    let settings = look(storage, |book| book.settings()).await;
    let keep = if settings.keep_completed {
        "never"
    } else {
        "month"
    };
    (keep.into(), settings.cleanup_after.map(|at| at / SECOND))
}

/// The error code of a result, `"ok"` for success.
fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// A1: one second inside the month stays and is listed; exactly a month and one second
/// past it are removed and were not listed. The list shows exactly the completed tasks
/// that stay; open tasks stay and are never listed; a second run removes nothing.
#[tokio::test]
async fn one_second_on_each_side_of_the_month() {
    let storage = Storage::in_memory();
    assert_eq!(at("2026-10-08 12:00:00+00"), NOW - 31 * DAY);
    put(&storage, "inside", Some("2026-10-08 12:00:01+00"), None).await;
    put(&storage, "half", Some("2026-10-08 12:00:00.5+00"), None).await;
    put(&storage, "edge", Some("2026-10-08 12:00:00+00"), None).await;
    put(&storage, "outside", Some("2026-10-08 11:59:59+00"), None).await;
    put(&storage, "ancient", Some("2001-01-01 00:00+00"), None).await;
    put(&storage, "open", None, None).await;
    assert_eq!(listed(&storage, NOW).await, ["inside", "half"]);
    assert_eq!(remove_old_completed(&storage, Some(NOW)).await.unwrap(), 3);
    assert_eq!(stored(&storage).await, ["half", "inside", "open"]);
    let mut shown = listed(&storage, NOW).await;
    shown.sort();
    assert_eq!(shown, stored_completed(&storage).await);
    assert_eq!(remove_old_completed(&storage, Some(NOW)).await.unwrap(), 0);
    // A second later both have passed the month.
    assert!(listed(&storage, NOW + 1).await.is_empty());
    assert_eq!(
        remove_old_completed(&storage, Some(NOW + 1)).await.unwrap(),
        2
    );
    assert_eq!(stored(&storage).await, ["open"]);
}

/// A1: a month is the calendar month: from the 31st it reaches back to the last day of
/// February (28th, 29th in a leap year) and of November, not 30 or 31 days.
#[tokio::test]
async fn the_month_is_a_calendar_month() {
    let storage = Storage::in_memory();
    for (now, back) in [
        ("2027-03-31 12:00+00", "2027-02-28 12:00"),
        ("2028-03-31 12:00+00", "2028-02-29 12:00"),
        ("2026-12-31 12:00+00", "2026-11-30 12:00"),
        ("2027-03-01 12:00+00", "2027-02-01 12:00"),
    ] {
        remove_tasks(&storage).await;
        let now = at(now);
        put(&storage, "in", Some(&format!("{back}:01+00")), None).await;
        put(&storage, "out", Some(&format!("{back}:00+00")), None).await;
        assert_eq!(listed(&storage, now).await, ["in"], "{back}");
        assert_eq!(
            remove_old_completed(&storage, Some(now)).await.unwrap(),
            1,
            "{back}"
        );
        assert_eq!(stored(&storage).await, ["in"], "{back}");
    }
}

/// A new instance keeps one month; the list is newest first with the day in the owner's
/// zone and today, subtasks with their parent's title and tags; open tasks are absent.
#[tokio::test]
async fn the_list_is_newest_first_with_the_day_of_the_zone() {
    let storage = Storage::in_memory();
    assert_eq!(instance(&storage).await.0, "month");
    let parent = put(&storage, "parent", None, None).await;
    put(&storage, "early", Some("2026-11-08 05:00+00"), None).await;
    put(&storage, "late", Some("2026-11-08 11:00+00"), Some(&parent)).await;
    put(&storage, "mid", Some("2026-11-08 08:00+00"), None).await;
    create_tagged(&storage, "tagged #home/kitchen", "", Some(NOW - 600))
        .await
        .unwrap();
    let (tagged, _) = task_called(&storage, "tagged").await;
    complete_at(&storage, &tagged, "2026-11-01 10:00+00").await;
    let west = completed_list(&storage, "Pacific/Pago_Pago", Some(NOW))
        .await
        .unwrap();
    assert_eq!(west.keep, "month");
    assert!(!west.more);
    assert_eq!(west.today, "2026-11-08");
    let summary: Vec<(&str, &str, Option<&str>)> = west
        .tasks
        .iter()
        .map(|t| {
            (
                t.title.as_str(),
                t.completed_on.as_str(),
                t.parent.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("late", "2026-11-08", Some("parent")),
            ("mid", "2026-11-07", None),
            ("early", "2026-11-07", None),
            ("tagged", "2026-10-31", None),
        ]
    );
    let names: Vec<&str> = west.tasks[3].tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["home/kitchen"]);
    let east = completed_list(&storage, "Pacific/Kiritimati", Some(NOW))
        .await
        .unwrap();
    assert_eq!(east.today, "2026-11-09");
    let days: Vec<&str> = east.tasks.iter().map(|t| t.completed_on.as_str()).collect();
    assert_eq!(
        days,
        ["2026-11-09", "2026-11-08", "2026-11-08", "2026-11-02"]
    );
}

/// A4: the list has at most 500 rows, the newest, and says when there are more; tasks
/// past the month do not count toward "more".
#[tokio::test]
async fn the_list_stops_at_500_and_says_so() {
    let storage = Storage::in_memory();
    let fill = |n: i64| {
        let storage = storage.clone();
        async move {
            let make = |i| Task {
                title: format!("done {i}"),
                created_at: time("2026-01-01 00:00Z"),
                completed_at: Some(NOW * SECOND - i * MINUTE),
                ..Task::default()
            };
            add_many(&storage, n, make).await;
        }
    };
    fill(500).await;
    put(&storage, "old", Some("2026-09-01 00:00+00"), None).await;
    let full = completed_list(&storage, "UTC", Some(NOW)).await.unwrap();
    assert_eq!((full.tasks.len(), full.more), (500, false));
    assert_eq!(full.tasks[0].title, "done 1");
    assert_eq!(full.tasks[499].title, "done 500");
    put(&storage, "newest", Some("2026-11-08 11:59:59+00"), None).await;
    let over = completed_list(&storage, "UTC", Some(NOW)).await.unwrap();
    assert_eq!((over.tasks.len(), over.more), (500, true));
    assert_eq!(over.tasks[0].title, "newest");
    assert_eq!(over.tasks[499].title, "done 499");
    // With "never" the old one counts too.
    set_keep(&storage, "never", Some(NOW)).await.unwrap();
    remove_rows(
        &storage,
        |book| &mut book.tasks,
        |task| task.title == "newest",
    )
    .await;
    let all = completed_list(&storage, "UTC", Some(NOW)).await.unwrap();
    assert_eq!(
        (all.tasks.len(), all.more, all.keep.as_str()),
        (500, true, "never")
    );
}

/// A1: with "Never" nothing is removed, however old, and the list shows all completed
/// tasks; back to "One month" they wait 24 hours.
#[tokio::test]
async fn never_removes_nothing_and_lists_everything() {
    let storage = Storage::in_memory();
    put(&storage, "ancient", Some("2001-01-01 00:00+00"), None).await;
    put(&storage, "recent", Some("2026-11-07 00:00+00"), None).await;
    put(&storage, "open", None, None).await;
    set_keep(&storage, "never", Some(NOW)).await.unwrap();
    for later in [NOW, NOW + DAY, NOW + 3650 * DAY] {
        assert_eq!(
            remove_old_completed(&storage, Some(later)).await.unwrap(),
            0
        );
    }
    assert_eq!(
        listed(&storage, NOW + 3650 * DAY).await,
        ["recent", "ancient"]
    );
    assert_eq!(stored(&storage).await.len(), 3);
}

/// A1: switching from "Never" to "One month" waits 24 hours; choosing "One month" again
/// does not move the wait; choosing it when it already was needs no wait.
#[tokio::test]
async fn switching_back_to_a_month_waits_24_hours() {
    let storage = Storage::in_memory();
    put(&storage, "a", Some("2020-01-01 00:00+00"), None).await;
    set_keep(&storage, "month", Some(NOW)).await.unwrap();
    assert_eq!(instance(&storage).await, ("month".into(), None));
    set_keep(&storage, "never", Some(NOW)).await.unwrap();
    assert_eq!(instance(&storage).await, ("never".into(), None));
    set_keep(&storage, "month", Some(NOW)).await.unwrap();
    assert_eq!(instance(&storage).await, ("month".into(), Some(NOW + DAY)));
    set_keep(&storage, "month", Some(NOW + 3600)).await.unwrap();
    assert_eq!(instance(&storage).await.1, Some(NOW + DAY), "not moved");
    assert_eq!(
        remove_old_completed(&storage, Some(NOW + DAY - 1))
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        remove_old_completed(&storage, Some(NOW + DAY))
            .await
            .unwrap(),
        1
    );
    // Never, then later One month again: a new wait from then.
    put(&storage, "b", Some("2020-01-01 00:00+00"), None).await;
    set_keep(&storage, "never", Some(NOW + 2 * DAY))
        .await
        .unwrap();
    set_keep(&storage, "month", Some(NOW + 2 * DAY))
        .await
        .unwrap();
    assert_eq!(
        remove_old_completed(&storage, Some(NOW + 3 * DAY - 1))
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        remove_old_completed(&storage, Some(NOW + 3 * DAY))
            .await
            .unwrap(),
        1
    );
}

/// A1: anything but `month` and `never` is `keep_invalid` and changes nothing.
#[tokio::test]
async fn only_month_and_never_are_accepted() {
    let storage = Storage::in_memory();
    set_keep(&storage, "never", Some(NOW)).await.unwrap();
    let before = instance(&storage).await;
    for bad in [
        "",
        "Month",
        "MONTH",
        " month",
        "never ",
        "week",
        "1 month",
        "0",
        "forever",
        "month'--",
        "month\u{0}",
        "månad",
    ] {
        assert_eq!(
            code(&set_keep(&storage, bad, Some(NOW)).await),
            "keep_invalid",
            "{bad:?}"
        );
    }
    assert_eq!(instance(&storage).await, before);
}

/// A1: a parent stays while a subtask is open or was checked within the month; it goes
/// with its subtasks when all are old; a completed subtask of an open parent stays.
#[tokio::test]
async fn subtasks_keep_their_parent() {
    let storage = Storage::in_memory();
    let old = Some("2026-09-01 00:00+00");
    let p1 = put(&storage, "p1 open sub", old, None).await;
    put(&storage, "s1 open", None, Some(&p1)).await;
    let p2 = put(&storage, "p2 recent sub", old, None).await;
    put(
        &storage,
        "s2 recent",
        Some("2026-10-08 12:00:01+00"),
        Some(&p2),
    )
    .await;
    put(&storage, "s2 old", old, Some(&p2)).await;
    let p3 = put(&storage, "p3 all old", old, None).await;
    put(&storage, "s3 old", old, Some(&p3)).await;
    put(&storage, "s3 older", Some("2020-01-01 00:00+00"), Some(&p3)).await;
    let p4 = put(&storage, "p4 open", None, None).await;
    put(&storage, "s4 old", old, Some(&p4)).await;
    // A recent parent with an old subtask stays.
    let p5 = put(&storage, "p5 recent", Some("2026-11-01 00:00+00"), None).await;
    put(&storage, "s5 old", old, Some(&p5)).await;
    assert_eq!(listed(&storage, NOW).await, ["p5 recent", "s2 recent"]);
    assert_eq!(remove_old_completed(&storage, Some(NOW)).await.unwrap(), 3);
    assert_eq!(
        stored(&storage).await,
        [
            "p1 open sub",
            "p2 recent sub",
            "p4 open",
            "p5 recent",
            "s1 open",
            "s2 old",
            "s2 recent",
            "s4 old",
            "s5 old"
        ]
    );
    // When "s2 recent" has passed the month, p2 goes with both subtasks.
    assert_eq!(
        remove_old_completed(&storage, Some(NOW + 1)).await.unwrap(),
        3
    );
    assert!(
        !stored(&storage)
            .await
            .iter()
            .any(|t| t.starts_with("p2") || t.starts_with("s2"))
    );
}

/// A1: a completed task with an active repeat rule stays; one whose rule has ended goes
/// with the rule.
#[tokio::test]
async fn active_repeat_rules_keep_the_task() {
    let storage = Storage::in_memory();
    let old = Some("2020-01-01 00:00+00");
    let active = put(&storage, "active rule", old, None).await;
    let ended = put(&storage, "ended rule", old, None).await;
    for (id, on) in [(active, true), (ended, false)] {
        edit_task(&storage, &id, move |task| {
            let mut repeat = mondays("2019-12-30");
            repeat.active = on;
            task.repeat = Some(repeat);
        })
        .await;
    }
    assert_eq!(remove_old_completed(&storage, Some(NOW)).await.unwrap(), 1);
    assert_eq!(stored(&storage).await, ["active rule"]);
}

/// A removed task's tags are cleaned up up to the main tag; tags that an open task, a
/// view, an event or an event template uses stay, and so do their parents.
#[tokio::test]
async fn tags_are_cleaned_up_unless_used() {
    let storage = Storage::in_memory();
    for (i, title) in [
        "gone #a/b/c",
        "kept by view #v/x",
        "kept by event #e",
        "kept by template #tpl/y",
        "kept by task #shared",
    ]
    .iter()
    .enumerate()
    {
        create_tagged(&storage, title, "", Some(NOW - 3600 + i as i64))
            .await
            .unwrap();
    }
    create_tagged(&storage, "open #shared", "", Some(NOW - 3000))
        .await
        .unwrap();
    edit_tasks(&storage, |task| {
        if task.title != "open" {
            task.completed_at = Some(time("2020-01-01 00:00Z"));
        }
    })
    .await;
    let tags = tags(&storage).await;
    seed_views(&storage, 1).await;
    seed_events(&storage, 1).await;
    seed_event_templates(&storage, 1).await;
    change(&storage, move |book| {
        let first = |ids: Vec<&str>| ids[0].to_owned();
        let view = first(book.views.iter().map(|(id, _)| id).collect());
        let event = first(book.events.iter().map(|(id, _)| id).collect());
        let template = first(book.event_templates.iter().map(|(id, _)| id).collect());
        book.views.get_mut(&view).unwrap().tags = vec![tags["v"].clone()];
        book.events.get_mut(&event).unwrap().tags = vec![tags["e"].clone()];
        book.event_templates.get_mut(&template).unwrap().tags = vec![tags["tpl"].clone()];
    })
    .await;
    assert_eq!(remove_old_completed(&storage, Some(NOW)).await.unwrap(), 5);
    assert_eq!(stored(&storage).await, ["open"]);
    assert_eq!(tag_names(&storage).await, ["e", "shared", "tpl", "v"]);
}

/// A4: more than one batch of 200 is removed in one call, subtasks included; open tasks
/// stay; the removal frees room under the limit of 2000 tasks.
#[tokio::test]
async fn many_tasks_go_in_batches_and_free_room() {
    let storage = Storage::in_memory();
    let done = |prefix: &'static str, n, from: &str| {
        let from = time(from);
        add_many(&storage, n, move |i| Task {
            title: format!("{prefix} {i}"),
            created_at: from,
            completed_at: Some(from + i * MINUTE),
            ..Task::default()
        })
    };
    let old = done("old", 1250, "2020-02-01 00:00Z").await;
    for i in [1, 200, 201, 1250] {
        put(
            &storage,
            &format!("sub {i}"),
            Some("2020-03-01 00:00Z"),
            Some(&old[i - 1]),
        )
        .await;
    }
    super::templates::old_tasks(&storage, 500, "open", None).await;
    done("recent", 246, "2026-11-01 00:00Z").await;
    assert_eq!(count(&storage).await, 2000);
    let full = create_tagged(&storage, "one more", "", Some(NOW)).await;
    assert_eq!(code(&full), "task_total");
    assert_eq!(
        remove_old_completed(&storage, Some(NOW)).await.unwrap(),
        1254
    );
    assert_eq!(count(&storage).await, 746);
    let left = stored(&storage).await;
    let left = left
        .iter()
        .filter(|t| t.starts_with("old ") || t.starts_with("sub "));
    assert_eq!(left.count(), 0);
    // There is room again (the 500 open tasks fill the open limit, so a checked
    // one is made room for first).
    let (one, _) = task_called(&storage, "open 1").await;
    complete_at(&storage, &one, "2026-11-01 00:00Z").await;
    create_tagged(&storage, "one more", "", Some(NOW))
        .await
        .unwrap();
}

/// References from other tables (event and template pauses, actions, created tasks,
/// timers, titles, notifications, phases, undo snapshots) neither block the removal nor
/// break what refers to the removed task; the open tasks they point at stay.
#[tokio::test]
async fn references_neither_block_nor_break_the_removal() {
    let storage = Storage::in_memory();
    let old = Some("2020-01-01 00:00+00");
    let t = put(&storage, "old", old, None).await;
    let made = put(&storage, "made by old", None, None).await;
    let other = put(&storage, "renamed", None, None).await;
    let sub = put(&storage, "deleted sub", None, Some(&t)).await;
    let sub_handle = sub;

    seed_events(&storage, 1).await;
    seed_event_templates(&storage, 1).await;
    let event = one_event(&storage).await;
    let ids = [t.clone(), made.clone(), other.clone()];
    change(&storage, move |book| {
        let [t, made, other] = ids;
        let old = book.tasks.get_mut(&t).unwrap();
        let mut repeat = mondays("2019-12-30");
        repeat.active = false;
        old.repeat = Some(repeat);
        old.phases = [(event.clone(), Phase::After)].into();
        old.actions = parse_actions("create_task\t\tmade by old").unwrap();
        old.timer = Some(Timer {
            ended_at: Some(time("2020-01-01 00:00Z")),
            ..Timer::stopped(5)
        });
        let change = |after: &str| TitleChange {
            before: "x".into(),
            original_before: None,
            after: after.into(),
            undone_with: t.clone(),
        };
        old.title_change = Some(change("old"));
        old.original_title = Some("x".into());
        let renamed = book.tasks.get_mut(&other).unwrap();
        renamed.title_change = Some(change("renamed"));
        renamed.original_title = Some("y".into());
        let made = book.tasks.get_mut(&made).unwrap();
        made.created_by = Some(CreatedBy {
            undone_with: t.clone(),
            as_created: Box::new(made.at_rest()),
        });
        book.events.get_mut(&event).unwrap().paused = vec![t.clone()];
        let templates = book.event_templates.iter();
        let template = templates.map(|(id, _)| id.to_owned()).next().unwrap();
        book.event_templates.get_mut(&template).unwrap().paused = vec![t.clone()];
        let notification = Notification {
            title: "old".into(),
            body: "body".into(),
            created_at: time("2020-01-01 00:00Z"),
        };
        book.notifications.insert(&t, notification);
    })
    .await;
    // The open subtask is deleted alone: now nothing holds its parent back.
    let token = delete_task(&storage, &sub_handle).await.unwrap();
    assert_eq!(remove_old_completed(&storage, Some(NOW)).await.unwrap(), 1);
    assert_eq!(stored(&storage).await, ["made by old", "renamed"]);
    // Nothing names the removed task any more, except the handles that only an uncheck or
    // the sending uses; the event and the template are still there.
    look(&storage, move |book| {
        let (_, event) = book.events.iter().next().unwrap();
        assert!(event.paused.is_empty());
        let (_, template) = book.event_templates.iter().next().unwrap();
        assert!(template.paused.is_empty());
        assert_eq!(book.notifications.len(), 0);
        let renamed = book.tasks.get(&other).unwrap();
        assert_eq!(renamed.original_title.as_deref(), Some("y"));
        assert_eq!(renamed.title_change, None);
        assert_eq!(book.tasks.get(&made).unwrap().created_by, None);
    })
    .await;
    // The undo still works: the subtask comes back as a task of its own.
    undo_delete_task(&storage, &token, Some(NOW)).await.unwrap();
    let parent = task_called(&storage, "deleted sub").await.1.parent;
    assert_eq!(parent, None);
}

/// Deleting an old completed task from the list (with "Never") and undoing it brings it
/// back with its day; with "One month" the next run removes it again.
#[tokio::test]
async fn an_undone_old_task_is_removed_again() {
    let storage = Storage::in_memory();
    set_keep(&storage, "never", Some(NOW)).await.unwrap();
    let id = put(&storage, "old", Some("2020-05-05 10:00+00"), None).await;
    let token = delete_task(&storage, &id).await.unwrap();
    assert!(listed(&storage, NOW).await.is_empty());
    undo_delete_task(&storage, &token, Some(NOW)).await.unwrap();
    let found = completed_list(&storage, "UTC", Some(NOW)).await.unwrap();
    assert_eq!(found.tasks[0].completed_on, "2020-05-05");
    change(&storage, |book| {
        let mut settings = book.settings();
        settings.keep_completed = false;
        book.set_settings(settings);
    })
    .await;
    assert_eq!(remove_old_completed(&storage, Some(NOW)).await.unwrap(), 1);
    assert_eq!(count(&storage).await, 0);
}
