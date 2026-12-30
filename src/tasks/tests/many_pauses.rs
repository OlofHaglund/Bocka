//! Tests for events and event templates that pause many tasks: there is no limit
//! but the 500 active tasks (`design/events.md` "Paused tasks", `design/templates.md`;
//! EV001, EV002, EV003). The size of the requests is tested in `http/many_pauses.rs`, the
//! backup in `backup/tests/edit_event.rs`. "Now" is [`NOW`]; the tasks of
//! [`seed_mondays`] are due on Monday 2026-11-16.

use crate::auth::tests::data::{complete_at, edit_task, edit_tasks, look, tasks};
use std::collections::BTreeMap;
use std::time::Duration;
use std::time::Instant;

use super::{
    NOW, UNKNOWN, add, app,
    app::{create_event, delete_event_at, delete_task, get_event, undo_delete_task, update_event},
    edit_event::stored,
    insert_tag, seed_mondays,
    views::code,
};
use crate::{
    storage::file::Storage,
    tasks::{events::EventForm, templates::EventTemplateForm},
};

/// Far more than any of these calls needs, also in a debug build on a busy machine.
const ABSURD: Duration = Duration::from_secs(20);

/// The form of an event from 2026-11-16 to 2026-11-22.
fn trip<'a>(tags: &'a str, pauses: &'a str) -> EventForm<'a> {
    EventForm {
        name: "Trip",
        start: "2026-11-16",
        end: "2026-11-22",
        tags,
        pauses,
    }
}

/// The due dates of all tasks with the number of tasks due then.
async fn due_dates(storage: &Storage) -> Vec<(String, i64)> {
    let mut dates = BTreeMap::new();
    for (_, task) in tasks(storage).await {
        *dates.entry(task.due.unwrap().to_string()).or_insert(0) += 1;
    }
    dates.into_iter().collect()
}

/// Number of stored pauses of events.
async fn pauses(storage: &Storage) -> usize {
    look(storage, |book| {
        book.events
            .iter()
            .map(|(_, event)| event.paused.len())
            .sum()
    })
    .await
}

/// Prints how long a step took; fails only when it is absurd.
fn timed(what: &str, since: Instant) {
    let took = since.elapsed();
    println!("500 pauses, {what}: {took:?}");
    assert!(took < ABSURD, "{what}: {took:?}");
}

/// EV001, EV003: an event pauses all 500 active tasks and moves them after its end; an
/// edit that releases 200 of them and ends a week later sends those back and the others
/// on; deleting the event sends all of them back.
#[tokio::test]
async fn an_event_pauses_all_active_tasks() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let tasks = seed_mondays(&storage, 500).await;
    let (all, some) = (tasks.join(" "), tasks[200..].join(" "));

    let start = Instant::now();
    let event = create_event(&storage, &trip(&tag, &all), Some(NOW))
        .await
        .unwrap();
    timed("create", start);
    assert_eq!(event.paused, 500);
    assert_eq!(pauses(&storage).await, 500);
    assert_eq!(due_dates(&storage).await, [("2026-11-23".to_owned(), 500)]);

    let longer = EventForm {
        end: "2026-11-29",
        ..trip(&tag, &some)
    };
    let start = Instant::now();
    let edited = update_event(&storage, &event.id, &longer, Some(NOW))
        .await
        .unwrap();
    timed("edit", start);
    assert_eq!(edited.paused, 300);
    assert_eq!(pauses(&storage).await, 300);
    assert_eq!(
        due_dates(&storage).await,
        [
            ("2026-11-16".to_owned(), 200),
            ("2026-11-30".to_owned(), 300)
        ]
    );

    // All paused again, so that the delete has 500 tasks to send back.
    update_event(&storage, &event.id, &trip(&tag, &all), Some(NOW))
        .await
        .unwrap();
    assert_eq!(due_dates(&storage).await, [("2026-11-23".to_owned(), 500)]);
    let start = Instant::now();
    delete_event_at(&storage, &event.id, Some(NOW))
        .await
        .unwrap();
    timed("delete", start);
    assert_eq!(due_dates(&storage).await, [("2026-11-16".to_owned(), 500)]);
}

/// EV001-A2, EV002-A4, EV003-A4: 500 times the same handle is one pause; one malformed,
/// unknown or not repeating handle among 500 is `task_gone` and nothing is written, for
/// an event that is created or edited and for an event template.
#[tokio::test]
async fn every_one_of_many_handles_is_checked() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let tasks = seed_mondays(&storage, 499).await;
    let template = |name: &'static str, pauses: &str| {
        let (storage, tag, pauses) = (storage.clone(), tag.clone(), pauses.to_owned());
        async move {
            let form = EventTemplateForm {
                name,
                length: "7",
                tags: &tag,
                pauses: &pauses,
                tasks: "",
            };
            app::save_event_template(&storage, "", &form, Some(NOW)).await
        }
    };
    let same = format!("{} {} ", tasks[0], tasks[0].to_uppercase()).repeat(250);
    let event = create_event(&storage, &trip(&tag, &same), Some(NOW))
        .await
        .unwrap();
    assert_eq!((event.paused, pauses(&storage).await), (1, 1));
    let saved = template("One", &same).await.unwrap();
    assert_eq!(saved.pauses, [tasks[0].clone()]);

    let plain = add(&storage, "plain", None, None).await;
    let before = stored(&storage).await;
    for bad in ["zzz", UNKNOWN, &plain] {
        let mut handles = tasks.clone();
        handles.insert(250, bad.to_owned());
        let handles = handles.join(" ");
        let other = EventForm {
            name: "Other",
            ..trip(&tag, &handles)
        };
        let created = create_event(&storage, &other, Some(NOW)).await;
        assert_eq!(code(&created), "task_gone", "create: {bad}");
        let edited = update_event(&storage, &event.id, &other, Some(NOW)).await;
        assert_eq!(code(&edited), "task_gone", "edit: {bad}");
        let saved = template("Other", &handles).await;
        assert_eq!(code(&saved), "task_gone", "template: {bad}");
        assert_eq!(stored(&storage).await, before, "{bad}");
        assert_eq!(
            app::templates(&storage).await.unwrap().events.len(),
            1,
            "{bad}"
        );
    }
}

/// EV003: the pauses of 60 finished tasks (completed, or no longer repeating) survive an
/// edit that keeps 59 others, and what the dialog then reads can be saved again when they
/// are active again.
#[tokio::test]
async fn an_edit_keeps_the_pauses_of_many_finished_tasks() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let tasks = seed_mondays(&storage, 120).await;
    let event = create_event(&storage, &trip(&tag, &tasks.join(" ")), Some(NOW))
        .await
        .unwrap()
        .id;
    for task in &tasks[..30] {
        complete_at(&storage, task, "now").await;
    }
    for task in &tasks[30..60] {
        edit_task(&storage, task, |task| {
            task.repeat.as_mut().unwrap().active = false
        })
        .await;
    }
    let mut shown = get_event(&storage, &event).await.unwrap().pauses;
    shown.sort();
    let mut want = tasks[60..].to_vec();
    want.sort();
    assert_eq!(shown, want);

    let fewer = tasks[61..].join(" ");
    let edited = update_event(&storage, &event, &trip(&tag, &fewer), Some(NOW))
        .await
        .unwrap();
    assert_eq!(edited.paused, 59);
    assert_eq!(
        pauses(&storage).await,
        119,
        "only the unchecked one is gone"
    );
    edit_tasks(&storage, |task| {
        task.completed_at = None;
        task.repeat.as_mut().unwrap().active = true;
    })
    .await;
    let read = get_event(&storage, &event).await.unwrap().pauses;
    assert_eq!(read.len(), 119);
    assert!(!read.contains(&tasks[60]));
    let again = update_event(&storage, &event, &trip(&tag, &read.join(" ")), Some(NOW))
        .await
        .unwrap();
    assert_eq!(again.paused, 119);
}

/// TK007: undo pauses the task again for an event that pauses more than 50 others.
#[tokio::test]
async fn undo_restores_the_pause_next_to_many_others() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let tasks = seed_mondays(&storage, 120).await;
    let event = create_event(&storage, &trip(&tag, &tasks.join(" ")), Some(NOW))
        .await
        .unwrap()
        .id;
    let token = delete_task(&storage, &tasks[7]).await.unwrap();
    assert_eq!(pauses(&storage).await, 119);
    undo_delete_task(&storage, &token, None).await.unwrap();
    let read = get_event(&storage, &event).await.unwrap().pauses;
    assert_eq!(read.len(), 120);
    assert!(read.contains(&tasks[7]));
    assert_eq!(due_dates(&storage).await, [("2026-11-23".to_owned(), 120)]);
}
