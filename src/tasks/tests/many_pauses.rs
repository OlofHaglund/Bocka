//! Database tests for events and event templates that pause many tasks: there is no limit
//! but the 500 active tasks (`design/events.md` "Paused tasks", `design/templates.md`;
//! EV001, EV002, EV003). The size of the requests is tested in `http/many_pauses.rs`, the
//! backup in `backup/tests/edit_event.rs`. "Now" is [`NOW`]; the tasks of
//! [`seed_mondays`] are due on Monday 2026-11-16.

use std::time::{Duration, Instant};

use sqlx::PgPool;

use super::{NOW, UNKNOWN, add, edit_event::stored, insert_tag, seed_mondays, views::code};
use crate::tasks::{
    delete::{delete_task, undo_delete_task},
    event_store::{create_event, delete_event_at, get_event, update_event},
    events::EventForm,
    template_store as ts,
    templates::EventTemplateForm,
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
async fn due_dates(pool: &PgPool) -> Vec<(String, i64)> {
    sqlx::query_as("SELECT due_date::text, count(*) FROM tasks GROUP BY 1 ORDER BY 1")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// Number of stored pauses of events.
async fn pauses(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM event_pauses")
        .fetch_one(pool)
        .await
        .unwrap()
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
#[sqlx::test]
async fn an_event_pauses_all_active_tasks(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let tasks = seed_mondays(&pool, 500).await;
    let (all, some) = (tasks.join(" "), tasks[200..].join(" "));

    let start = Instant::now();
    let event = create_event(&pool, &trip(&tag, &all), Some(NOW))
        .await
        .unwrap();
    timed("create", start);
    assert_eq!(event.paused, 500);
    assert_eq!(pauses(&pool).await, 500);
    assert_eq!(due_dates(&pool).await, [("2026-11-23".to_owned(), 500)]);

    let longer = EventForm {
        end: "2026-11-29",
        ..trip(&tag, &some)
    };
    let start = Instant::now();
    let edited = update_event(&pool, &event.id, &longer, Some(NOW))
        .await
        .unwrap();
    timed("edit", start);
    assert_eq!(edited.paused, 300);
    assert_eq!(pauses(&pool).await, 300);
    assert_eq!(
        due_dates(&pool).await,
        [
            ("2026-11-16".to_owned(), 200),
            ("2026-11-30".to_owned(), 300)
        ]
    );

    // All paused again, so that the delete has 500 tasks to send back.
    update_event(&pool, &event.id, &trip(&tag, &all), Some(NOW))
        .await
        .unwrap();
    assert_eq!(due_dates(&pool).await, [("2026-11-23".to_owned(), 500)]);
    let start = Instant::now();
    delete_event_at(&pool, &event.id, Some(NOW)).await.unwrap();
    timed("delete", start);
    assert_eq!(due_dates(&pool).await, [("2026-11-16".to_owned(), 500)]);
}

/// EV001-A2, EV002-A4, EV003-A4: 500 times the same handle is one pause; one malformed,
/// unknown or not repeating handle among 500 is `task_gone` and nothing is written, for
/// an event that is created or edited and for an event template.
#[sqlx::test]
async fn every_one_of_many_handles_is_checked(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let tasks = seed_mondays(&pool, 499).await;
    let template = |name: &'static str, pauses: &str| {
        let (pool, tag, pauses) = (pool.clone(), tag.clone(), pauses.to_owned());
        async move {
            let form = EventTemplateForm {
                name,
                length: "7",
                tags: &tag,
                pauses: &pauses,
                tasks: "",
            };
            ts::save_event_template(&pool, "", &form, Some(NOW)).await
        }
    };
    let same = format!("{} {} ", tasks[0], tasks[0].to_uppercase()).repeat(250);
    let event = create_event(&pool, &trip(&tag, &same), Some(NOW))
        .await
        .unwrap();
    assert_eq!((event.paused, pauses(&pool).await), (1, 1));
    let saved = template("One", &same).await.unwrap();
    assert_eq!(saved.pauses, [tasks[0].clone()]);

    let (_, plain) = add(&pool, "plain", None, None).await;
    let before = stored(&pool).await;
    for bad in ["zzz", UNKNOWN, &plain] {
        let mut handles = tasks.clone();
        handles.insert(250, bad.to_owned());
        let handles = handles.join(" ");
        let other = EventForm {
            name: "Other",
            ..trip(&tag, &handles)
        };
        let created = create_event(&pool, &other, Some(NOW)).await;
        assert_eq!(code(&created), "task_gone", "create: {bad}");
        let edited = update_event(&pool, &event.id, &other, Some(NOW)).await;
        assert_eq!(code(&edited), "task_gone", "edit: {bad}");
        let saved = template("Other", &handles).await;
        assert_eq!(code(&saved), "task_gone", "template: {bad}");
        assert_eq!(stored(&pool).await, before, "{bad}");
        assert_eq!(ts::list(&pool).await.unwrap().events.len(), 1, "{bad}");
    }
}

/// EV003: the pauses of 60 finished tasks (completed, or no longer repeating) survive an
/// edit that keeps 59 others, and what the dialog then reads can be saved again when they
/// are active again.
#[sqlx::test]
async fn an_edit_keeps_the_pauses_of_many_finished_tasks(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let tasks = seed_mondays(&pool, 120).await;
    let event = create_event(&pool, &trip(&tag, &tasks.join(" ")), Some(NOW))
        .await
        .unwrap()
        .id;
    for sql in [
        "UPDATE tasks SET completed_at = now() WHERE public_id = ANY($1::uuid[])",
        "UPDATE task_recurrence r SET active = false FROM tasks t
          WHERE t.id = r.task_id AND t.public_id = ANY($1::uuid[])",
    ] {
        let half = if sql.starts_with("UPDATE tasks") {
            &tasks[..30]
        } else {
            &tasks[30..60]
        };
        sqlx::query(sql).bind(half).execute(&pool).await.unwrap();
    }
    let mut shown = get_event(&pool, &event).await.unwrap().pauses;
    shown.sort();
    let mut want = tasks[60..].to_vec();
    want.sort();
    assert_eq!(shown, want);

    let fewer = tasks[61..].join(" ");
    let edited = update_event(&pool, &event, &trip(&tag, &fewer), Some(NOW))
        .await
        .unwrap();
    assert_eq!(edited.paused, 59);
    assert_eq!(pauses(&pool).await, 119, "only the unchecked one is gone");
    sqlx::query("UPDATE tasks SET completed_at = NULL")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE task_recurrence SET active = true")
        .execute(&pool)
        .await
        .unwrap();
    let read = get_event(&pool, &event).await.unwrap().pauses;
    assert_eq!(read.len(), 119);
    assert!(!read.contains(&tasks[60]));
    let again = update_event(&pool, &event, &trip(&tag, &read.join(" ")), Some(NOW))
        .await
        .unwrap();
    assert_eq!(again.paused, 119);
}

/// TK007: undo pauses the task again for an event that pauses more than 50 others.
#[sqlx::test]
async fn undo_restores_the_pause_next_to_many_others(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let tasks = seed_mondays(&pool, 120).await;
    let event = create_event(&pool, &trip(&tag, &tasks.join(" ")), Some(NOW))
        .await
        .unwrap()
        .id;
    let token = delete_task(&pool, &tasks[7]).await.unwrap();
    assert_eq!(pauses(&pool).await, 119);
    undo_delete_task(&pool, &token, None).await.unwrap();
    let read = get_event(&pool, &event).await.unwrap().pauses;
    assert_eq!(read.len(), 120);
    assert!(read.contains(&tasks[7]));
    assert_eq!(due_dates(&pool).await, [("2026-11-23".to_owned(), 120)]);
}
