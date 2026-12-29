//! Reminders, the popup, waiting notifications and the owner's time zone: what is due at which
//! second, compared with SQL ([`super::pair`]), and the rules that only the book has.

use serde_json::json;
use sqlx::PgPool;

use super::{
    super::{
        Book,
        records::{SETTINGS, Settings},
        reminders::Fired,
        zone::Zone,
    },
    NOW,
    forms::EventValues,
    moment,
    pair::{Change, Names, New, Pair},
    world::{Random, When, distinct_moments, insert, time},
};
use crate::{
    clock::SECOND,
    storage::{Read, memory::Memory},
    tasks::recurrence::add_days,
};

/// Something done to the book.
type Work<'a> = &'a dyn Fn(&mut Book);

/// One hour in seconds.
const HOUR: i64 = 3600;

/// A new task due on `due` with a reminder at `time`.
fn reminding(title: &str, due: &str, time: &'static str) -> Change {
    Change::Create(Box::new(New {
        title: title.into(),
        due: due.into(),
        remind: time,
        ..New::default()
    }))
}

/// Saves other dates of a task.
fn dates(title: &str, due: &str, time: &'static str) -> Change {
    let new = New {
        due: due.into(),
        remind: time,
        ..New::default()
    };
    Change::Dates(title.into(), Box::new(new))
}

/// The answer of [`Change::Remind`] when `titles` with their times are sent.
fn reminded(titles: &[(&str, &str)], too_old: u32) -> String {
    let payload = |(title, time): &(&str, &str)| {
        json!({"title": format!("Due: {title}"), "time": time}).to_string()
    };
    let payloads: Vec<String> = titles.iter().map(payload).collect();
    format!("{payloads:?}, too old: {too_old}")
}

/// Replaces the tasks with `count` that have reminders around `when`, some handled already,
/// some completed.
async fn fill(pool: &PgPool, random: &mut Random, when: &When, count: usize) {
    sqlx::query("TRUNCATE tasks CASCADE")
        .execute(pool)
        .await
        .unwrap();
    let mut rows = Vec::new();
    for number in 0..count {
        let days = *random.pick(&[-2, -1, -1, 0, 0, 0, 0, 1]);
        let due = add_days(when.today, days).unwrap().to_string();
        // Mostly in the hours after midnight, where the clocks change.
        let last = *random.pick(&[3, 3, 23]);
        let (hour, minute) = (random.between(0, last), 5 * random.between(0, 11));
        let handled = match random.between(0, 9) {
            0..=1 => Some(due.clone()),
            2 => Some("2026-01-01".to_owned()),
            _ => None,
        };
        // Newer tasks are not later in the list of handles.
        let at = (when.now - 90 * 24 * HOUR + number as i64) * SECOND;
        rows.push(json!({
            "id": at, "public_id": random.handle(), "title": format!("task {number}"),
            "due_date": due, "remind_at": format!("{hour:02}:{minute:02}"),
            "reminded_for": handled, "created_at": time(at), "updated_at": time(at),
            "completed_at": random.chance(10).then(|| time(at)),
        }));
    }
    insert(pool, "tasks", rows).await;
}

/// The same reminders are sent in the same order, pass after pass, and the popup shows the
/// same: in zones on both sides of UTC, and on the days when a time doesn't exist or comes
/// twice.
#[sqlx::test]
async fn reminders_are_the_same_in_every_zone(pool: PgPool) {
    let mut random = Random::new(6000);
    let mut most = 0;
    for (zone, local) in [
        ("UTC", "2026-06-15 01:00:00"),
        ("Pacific/Kiritimati", "2026-06-15 03:00:00"),
        ("Pacific/Pago_Pago", "2026-06-15 23:55:00"),
        ("Europe/Stockholm", "2026-03-29 03:10:00"),
        ("Europe/Stockholm", "2026-10-25 02:30:00"),
        ("America/St_Johns", "2026-03-08 03:05:00"),
        ("Australia/Lord_Howe", "2026-04-05 01:45:00"),
        ("Australia/Lord_Howe", "2026-10-04 02:30:00"),
    ] {
        let when = When::at(&pool, zone, local).await;
        fill(&pool, &mut random, &when, 160).await;
        let mut pair = Pair::in_zone(&pool, zone).await;
        for later in [0, 1, 2, 5 * 60, 35 * 60, 60 * 60, 26 * HOUR] {
            let now = when.now + later;
            let answer = pair.done(Change::Remind, now).await;
            most = most.max(answer.matches("Due: ").count());
            pair.check_details(&[], now).await;
        }
    }
    assert!(most > 20, "too few reminders to compare: {most}");
}

/// A reminder is sent from its second on, and until it is exactly 24 hours old; after that it
/// is only marked. Each is sent once.
#[sqlx::test]
async fn a_reminder_is_sent_once_and_only_within_a_day(pool: PgPool) {
    let mut pair = Pair::new(&pool).await;
    // NOW is 12:00.
    for (title, day, time) in [
        ("just now", "2026-11-08", "12:00"),
        ("next", "2026-11-08", "12:05"),
        ("a day", "2026-11-07", "12:00"),
    ] {
        pair.done(reminding(title, day, time), NOW - 3 * 24 * HOUR)
            .await;
    }
    let none = reminded(&[], 0);
    assert_eq!(
        pair.done(Change::Remind, NOW - 24 * HOUR - 1).await,
        none,
        "a second too early"
    );
    let mut later = Pair::new(&pool).await;
    let both = reminded(&[("a day", "12:00"), ("just now", "12:00")], 0);
    assert_eq!(later.done(Change::Remind, NOW).await, both);
    assert_eq!(later.done(Change::Remind, NOW).await, none);
    assert_eq!(later.done(Change::Remind, NOW + 299).await, none);
    // The third is now a day and a second old.
    let too_late = NOW + 300 + 24 * HOUR + 1;
    assert_eq!(later.done(Change::Remind, too_late).await, reminded(&[], 1));
    assert_eq!(later.done(Change::Remind, too_late).await, none);
}

/// Another due date brings the reminder back, and so does the next date of a repeating task;
/// a completed or deleted task has none.
#[sqlx::test]
async fn a_new_date_reminds_again(pool: PgPool) {
    let mut pair = Pair::new(&pool).await;
    pair.done(reminding("moved", "2026-11-08", "12:00"), NOW - HOUR)
        .await;
    pair.done(reminding("done", "2026-11-08", "12:00"), NOW - HOUR)
        .await;
    pair.done(reminding("deleted", "2026-11-08", "12:00"), NOW - HOUR)
        .await;
    let check = Change::Check("done".into(), "2026-11-08".into(), true);
    pair.done(check, NOW - 60).await;
    pair.done(Change::Delete("deleted".into()), NOW - 30).await;
    let sent = reminded(&[("moved", "12:00")], 0);
    assert_eq!(pair.done(Change::Remind, NOW).await, sent);
    pair.done(dates("moved", "2026-11-09", "12:00"), NOW + 1)
        .await;
    assert_eq!(pair.done(Change::Remind, NOW + 2).await, reminded(&[], 0));
    assert_eq!(pair.done(Change::Remind, NOW + 24 * HOUR).await, sent);
    // What comes back by an undo or an uncheck isn't reminded of the past.
    pair.done(Change::Uncheck("done".into()), NOW + 24 * HOUR + 1)
        .await;
    pair.run(&Change::Remind, NOW + 24 * HOUR + 2)
        .await
        .unwrap();
}

/// At most 50 are sent per pass, the earliest first; the rest waits for the next one. The popup
/// has at most 50 too, also those already sent.
#[sqlx::test]
async fn more_than_fifty_reminders_wait_for_the_next_pass(pool: PgPool) {
    distinct_moments(&pool).await;
    sqlx::query(
        "INSERT INTO tasks (title, created_at, due_date, remind_at)
         SELECT 'task ' || g, to_timestamp($1) - g * interval '1 hour', '2026-11-08',
                make_time(g % 12, 0, 0)
           FROM generate_series(1, 60) AS g",
    )
    .bind(NOW as f64)
    .execute(&pool)
    .await
    .unwrap();
    let mut pair = Pair::new(&pool).await;
    pair.check_details(&[], NOW).await;
    for expected in [50, 10, 0] {
        let sent = pair.done(Change::Remind, NOW).await;
        assert_eq!(sent.matches("Due: ").count(), expected);
        pair.check_details(&[], NOW).await;
    }
    let book = pair.book();
    let popup = book.due_reminders(moment(NOW, &Zone::or_utc(None)));
    assert_eq!(popup.len(), 50);
    // Those of 00:00 are exactly 12 hours old and are not shown any more.
    assert_eq!(popup[0].time, "01:00");
    let popup = book.due_reminders(moment(NOW - 1, &Zone::or_utc(None)));
    assert_eq!(popup[0].time, "00:00");
}

/// Between marking and sending, the title is read again: a task that was completed, moved or
/// deleted, or has another time, is not sent; one with a new title is, with that.
#[test]
fn a_reminder_is_looked_at_again_before_it_is_sent() {
    let utc = Zone::or_utc(None);
    let now = moment(NOW, &utc);
    let mut book = Book::empty();
    let new = super::super::super::service::NewTask {
        title: "a task",
        due: "2026-11-08",
        remind: "12:00",
        ..Default::default()
    };
    let id = book.create_task(&new, now.at - SECOND).unwrap();
    let taken = book.take_due_reminders(now);
    let expected = Fired {
        task: id.clone(),
        due: super::super::super::validation::parse_date("2026-11-08")
            .unwrap()
            .unwrap(),
        time: super::super::super::validation::parse_remind_at("12:00")
            .unwrap()
            .unwrap(),
        is_stale: false,
    };
    assert_eq!(taken, [expected]);
    let title = |change: &dyn Fn(&mut Book)| {
        let mut book = book.clone();
        change(&mut book);
        book.title_if_still_due(&taken[0]).map(str::to_owned)
    };
    let recur = Default::default();
    assert_eq!(title(&|_| ()).as_deref(), Some("a task"));
    let renamed = title(&|book| drop(book.update_title(&id, "new", now.at).unwrap()));
    assert_eq!(renamed.as_deref(), Some("new"));
    let changes: [(&str, Work<'_>); 7] = [
        ("completed", &|book| {
            book.check_task(&id, "2026-11-08", true, now).unwrap();
        }),
        ("moved", &|book| {
            book.delay_task(&id, "2026-11-09", now).unwrap();
        }),
        ("other time", &|book| {
            let saved = book.update_dates(&id, "2026-11-08", "", &recur, "12:05");
            saved.unwrap();
        }),
        ("reminded at another time", &|book| {
            let saved = book.update_dates(&id, "2026-11-08", "", &recur, "12:05");
            saved.unwrap();
            let later = moment(NOW + 300, &utc);
            assert_eq!(book.take_due_reminders(later).len(), 1);
        }),
        ("no time", &|book| {
            book.update_dates(&id, "2026-11-08", "", &recur, "")
                .unwrap();
        }),
        ("no date", &|book| {
            book.update_dates(&id, "", "", &recur, "").unwrap();
        }),
        ("deleted", &|book| {
            book.delete_task(&id, now.at).unwrap();
        }),
    ];
    for (what, change) in changes {
        assert_eq!(title(change), None, "{what}");
    }
}

/// Notifications are sent the oldest first, 50 per pass, and the rest stays in the queue. One
/// that waited more than 24 hours is dropped.
#[sqlx::test]
async fn notifications_are_taken_in_order(pool: PgPool) {
    sqlx::raw_sql(
        "INSERT INTO tasks (title, created_at)
         SELECT 'task ' || g, '2026-01-01'::timestamptz + g * interval '1 second'
           FROM generate_series(1, 62) AS g;",
    )
    .execute(&pool)
    .await
    .unwrap();
    // The newest task waits longest; the first two for 24 hours and a second, and exactly 24.
    sqlx::query(
        "INSERT INTO action_notifications (task_id, title, body, created_at)
         SELECT id, title, 'Checked', to_timestamp($1) - interval '24 hours'
                + (row_number() OVER (ORDER BY created_at DESC) - 2) * interval '1 second'
           FROM tasks",
    )
    .bind(NOW as f64)
    .execute(&pool)
    .await
    .unwrap();
    let mut pair = Pair::new(&pool).await;
    let sent = pair.done(Change::Notify, NOW).await;
    assert_eq!(sent.matches("Checked").count(), 49);
    assert!(sent.ends_with(", too old: 1"));
    let first = json!({"title": "task 61", "body": "Checked"}).to_string();
    assert!(sent.starts_with(&format!("[{first:?}")), "{sent}");
    assert_eq!(pair.book().notifications.len(), 12);
    // The queue goes on where it stopped.
    let sent = pair.done(Change::Notify, NOW).await;
    let first = json!({"title": "task 12", "body": "Checked"}).to_string();
    assert!(sent.starts_with(&format!("[{first:?}")), "{sent}");
    assert_eq!(sent.matches("Checked").count(), 12);
    assert_eq!(pair.done(Change::Notify, NOW).await, "[], too old: 0");
}

/// The zone is stored once, with the other settings left alone, and those leave it alone.
/// Without one it is UTC.
#[test]
fn the_time_zone_is_one_of_the_settings() {
    let mut memory = Memory::default();
    let mut book = Book::load(&memory).unwrap();
    assert_eq!(book.settings().time_zone, None);
    assert_eq!(Zone::or_utc(None).name(), "UTC");
    assert_eq!(Zone::or_utc(Some("Nowhere/Else")).name(), "UTC");
    book.set_keep_completed("never", NOW * SECOND).unwrap();
    let before = book.settings();
    book.remember_zone("Europe/Stockholm");
    book.save(&mut memory).unwrap();
    let expected = Settings {
        time_zone: Some("Europe/Stockholm".into()),
        ..before
    };
    let stored = |memory: &Memory| memory.get(&SETTINGS, "settings").unwrap();
    assert_eq!(stored(&memory), Some(expected.clone()));

    // The same zone again: nothing to save.
    let saved = memory.into_changes();
    let load = || {
        let mut memory = Memory::default();
        for ((table, key), text) in &saved {
            memory.load(table, key.clone(), text.clone().unwrap());
        }
        memory
    };
    let mut memory = load();
    let mut book = Book::load(&memory).unwrap();
    book.remember_zone("Europe/Stockholm");
    book.save(&mut memory).unwrap();
    assert!(memory.into_changes().is_empty());

    let mut memory = load();
    let mut book = Book::load(&memory).unwrap();
    book.set_keep_completed("month", NOW * SECOND).unwrap();
    let zone = book.settings().time_zone;
    assert_eq!(zone.as_deref(), Some("Europe/Stockholm"));
    book.remember_zone("UTC");
    book.save(&mut memory).unwrap();
    let settings = stored(&memory).unwrap();
    assert_eq!(settings.time_zone.as_deref(), Some("UTC"));
    assert!(!settings.keep_completed);
}

/// Handled reminders and phases follow a task that is moved out of an event, as with SQL.
#[sqlx::test]
async fn a_paused_task_reminds_on_its_new_date(pool: PgPool) {
    distinct_moments(&pool).await;
    let mut pair = Pair::new(&pool).await;
    let new = New {
        title: "run #a".into(),
        due: "2026-11-08".into(),
        remind: "12:00",
        recur: "interval",
        n: "1",
        unit: "day",
        ..New::default()
    };
    pair.done(Change::Create(Box::new(new)), NOW - HOUR).await;
    let sent = reminded(&[("run", "12:00")], 0);
    assert_eq!(pair.done(Change::Remind, NOW).await, sent);
    let event = EventValues::new("e", ("2026-11-08", "2026-11-09"), &["a"], &["run"]);
    pair.done(Change::CreateEvent(event, String::new()), NOW + 1)
        .await;
    assert_eq!(Names::of(&pair.book()).tasks, ["run"]);
    let none = reminded(&[], 0);
    assert_eq!(pair.done(Change::Remind, NOW + 24 * HOUR).await, none);
    assert_eq!(pair.done(Change::Remind, NOW + 48 * HOUR).await, sent);
}
