//! Database test for the task lines of an event template as the create-event
//! dialog lists them (EV002 update, `design/templates.md` "Listing the task
//! lines"): the due date the dialog shows for each line
//! ([`Phase::line_due_preview`] over the lines of `list_templates`) is the due date
//! `create_event` gives its task, for events of several lengths, also shorter than
//! a During line. The rendering is in `http/template_lines.rs`.

use sqlx::PgPool;

use super::{NOW, insert_tag};
use crate::tasks::{
    event_store::create_event_from,
    events::EventForm,
    phases::Phase,
    template_store::{list, save_event_template},
    templates::EventTemplateForm,
    validation::parse_date,
};

/// EV002 update "the dialog's due dates match the tasks created": for every
/// (start, end) pair, each top-level line's preview equals the created task's due
/// date (none for a line without days), including During lines past the end.
#[sqlx::test]
async fn the_dialog_dates_are_the_created_due_dates(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let lines = [
        "before\t3\tPack",
        "before\t0\tCheck list",
        "before\t\tSomeday",
        "sub\t\tFold shirts",
        "start_day\t0\tArrive",
        "start_day\t\tLook around",
        "during\t0\tFirst day",
        "during\t2\tSwim",
        "during\t40\tLong after",
        "during\t\tAny day",
        "after\t0\tUnpack",
        "after\t6\tPhotos",
        "after\t\tThank you",
    ]
    .join("\n");
    let form = EventTemplateForm {
        name: "Open trip",
        length: "",
        tags: &trip,
        pauses: "",
        tasks: &lines,
    };
    let saved = save_event_template(&pool, "", &form, Some(NOW - 5_000))
        .await
        .unwrap();
    let listed = list(&pool).await.unwrap();
    let template = listed
        .events
        .iter()
        .find(|t| t.id == saved.id)
        .expect("listed");
    let periods = [
        ("2027-01-30", "2027-01-30"),
        ("2027-01-30", "2027-02-01"),
        ("2027-12-30", "2028-01-02"),
        ("2028-02-27", "2028-03-31"),
    ];
    for (k, (start, end)) in periods.into_iter().enumerate() {
        sqlx::query("DELETE FROM tasks")
            .execute(&pool)
            .await
            .unwrap();
        let name = format!("Trip {k}");
        let form = EventForm {
            name: &name,
            start,
            end,
            tags: &trip,
            pauses: "",
        };
        create_event_from(&pool, &form, Some(&saved.id), Some(NOW + 61 * k as i64))
            .await
            .unwrap();
        let (s, e) = (
            parse_date(start).unwrap().unwrap(),
            parse_date(end).unwrap().unwrap(),
        );
        let mut compared = 0;
        for line in template.tasks.iter().filter(|l| !l.subtask) {
            let phase = Phase::parse(&line.phase).unwrap();
            let shown = phase
                .line_due_preview(line.days_before, s, Some(e))
                .map(|d| d.to_string());
            let created: Option<String> =
                sqlx::query_scalar("SELECT due_date::text FROM tasks WHERE title = $1")
                    .bind(&line.text)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(shown, created, "{} in {start}..{end}", line.text);
            compared += 1;
        }
        assert_eq!(compared, 12);
        // A During line longer than the event is due on its last day.
        let long: Option<String> =
            sqlx::query_scalar("SELECT due_date::text FROM tasks WHERE title = 'Long after'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(long.as_deref(), Some(end));
    }
}
