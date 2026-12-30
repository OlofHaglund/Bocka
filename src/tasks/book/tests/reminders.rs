//! Reminders, the popup, waiting notifications and the owner's time zone: what is due at which
//! second.

use std::collections::BTreeSet;

use serde_json::json;

use super::{
    super::{
        super::{
            recurrence::add_days,
            validation::{RemindAt, parse_date},
        },
        Book, Calendar, new_handle,
        records::{Notification, SETTINGS, Settings, Task},
        reminders::Fired,
        zone::Zone,
    },
    NOW,
    forms::EventValues,
    moment,
    pair::{Change, Names, New, Steps},
    world::{Random, When},
};
use crate::{
    clock::SECOND,
    storage::{Read, memory::Memory},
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

/// `count` tasks that have reminders around `when`, some handled already, some completed.
fn fill(random: &mut Random, when: &When, count: i64) -> Book {
    let mut book = Book::empty();
    book.remember_zone(when.zone);
    for number in 0..count {
        let days = *random.pick(&[-2, -1, -1, 0, 0, 0, 0, 1]);
        let due = add_days(when.today, days);
        // Mostly in the hours after midnight, where the clocks change.
        let last = *random.pick(&[3, 3, 23]);
        let (hour, minute) = (random.between(0, last), 5 * random.between(0, 11));
        let reminded_for = match random.between(0, 9) {
            0..=1 => due,
            2 => parse_date("2026-01-01").unwrap(),
            _ => None,
        };
        // Newer tasks are not later in the list of handles.
        let created_at = (when.now - 90 * 24 * HOUR + number) * SECOND;
        let id = random.handle();
        let task = Task {
            title: format!("task {number}"),
            due,
            remind_at: Some(RemindAt {
                hour: hour as u32,
                minute: minute as u32,
            }),
            reminded_for,
            created_at,
            completed_at: random.chance(10).then_some(created_at),
            ..Task::default()
        };
        book.tasks.insert(&id, task);
    }
    book
}

/// How many reminders each pass sends, how many it finds too old, and how many the popup
/// shows: in zones on both sides of UTC, and on the days when a time doesn't exist or comes
/// twice. The numbers are those of the version with Postgres.
#[test]
fn the_right_number_of_reminders_in_every_zone() {
    let mut random = Random::new(6000);
    let expected = [
        (
            "UTC",
            "2026-06-15 01:00:00",
            [
                (27, 23, 18),
                (2, 0, 18),
                (0, 0, 18),
                (0, 0, 18),
                (6, 0, 26),
                (6, 0, 32),
                (32, 9, 23),
            ],
        ),
        (
            "Pacific/Kiritimati",
            "2026-06-15 03:00:00",
            [
                (20, 30, 38),
                (20, 0, 38),
                (0, 0, 38),
                (1, 0, 39),
                (2, 0, 41),
                (4, 0, 44),
                (35, 0, 22),
            ],
        ),
        (
            "Pacific/Pago_Pago",
            "2026-06-15 23:55:00",
            [
                (0, 50, 10),
                (50, 0, 10),
                (2, 0, 10),
                (1, 0, 11),
                (5, 0, 14),
                (1, 0, 15),
                (8, 0, 1),
            ],
        ),
        (
            "Europe/Stockholm",
            "2026-03-29 03:10:00",
            [
                (22, 28, 38),
                (22, 0, 38),
                (0, 0, 38),
                (2, 0, 40),
                (6, 0, 50),
                (5, 0, 50),
                (31, 0, 26),
            ],
        ),
        (
            "Europe/Stockholm",
            "2026-10-25 02:30:00",
            [
                (21, 29, 39),
                (25, 0, 39),
                (0, 0, 39),
                (3, 0, 42),
                (6, 0, 48),
                (7, 0, 50),
                (23, 2, 20),
            ],
        ),
        (
            "America/St_Johns",
            "2026-03-08 03:05:00",
            [
                (22, 28, 33),
                (16, 0, 33),
                (0, 0, 33),
                (4, 0, 37),
                (8, 0, 48),
                (6, 0, 50),
                (26, 2, 24),
            ],
        ),
        (
            "Australia/Lord_Howe",
            "2026-04-05 01:45:00",
            [
                (24, 26, 27),
                (10, 0, 27),
                (0, 0, 27),
                (0, 0, 27),
                (7, 0, 34),
                (4, 0, 37),
                (26, 11, 20),
            ],
        ),
        (
            "Australia/Lord_Howe",
            "2026-10-04 02:30:00",
            [
                (23, 27, 34),
                (15, 0, 34),
                (0, 0, 34),
                (1, 0, 37),
                (10, 0, 48),
                (3, 0, 50),
                (24, 4, 18),
            ],
        ),
    ];
    for (zone, local, expected) in expected {
        let when = When::at(zone, local);
        let mut owner = Steps::with(&fill(&mut random, &when, 160), zone);
        let calendar = Zone::named(zone).unwrap();
        let mut sent = BTreeSet::new();
        let passes = [0, 1, 2, 5 * 60, 35 * 60, 60 * 60, 26 * HOUR].map(|later| {
            let now = when.now + later;
            let before = owner.book();
            let answer = owner.done(Change::Remind, now);
            let mut last = 0;
            let mut stale = 0;
            for (id, task) in owner.book().tasks.iter() {
                if before.tasks.get(id).unwrap().reminded_for != task.reminded_for {
                    // Handled in this pass: it was due, and never before.
                    let due = calendar.moment(task.due.unwrap(), task.remind_at.unwrap());
                    assert!(due <= now * SECOND && sent.insert(id.to_owned()));
                    stale += usize::from(due < (now - 24 * HOUR) * SECOND);
                    last = last.max(due);
                }
            }
            let (_, old) = answer.rsplit_once(", too old: ").unwrap();
            assert_eq!(old, stale.to_string());
            let popup = owner.book().due_reminders(moment(now, &calendar)).len();
            (answer.matches("Due: ").count(), stale, popup)
        });
        assert_eq!(passes, expected, "{zone} {local}");
    }
}

/// A reminder is sent from its second on, and until it is exactly 24 hours old; after that it
/// is only marked. Each is sent once.
#[test]
fn a_reminder_is_sent_once_and_only_within_a_day() {
    let mut owner = Steps::new();
    // NOW is 12:00.
    for (title, day, time) in [
        ("just now", "2026-11-08", "12:00"),
        ("next", "2026-11-08", "12:05"),
        ("a day", "2026-11-07", "12:00"),
    ] {
        owner.done(reminding(title, day, time), NOW - 3 * 24 * HOUR);
    }
    let none = reminded(&[], 0);
    assert_eq!(
        owner.done(Change::Remind, NOW - 24 * HOUR - 1),
        none,
        "a second too early"
    );
    let mut later = owner;
    let both = reminded(&[("a day", "12:00"), ("just now", "12:00")], 0);
    assert_eq!(later.done(Change::Remind, NOW), both);
    assert_eq!(later.done(Change::Remind, NOW), none);
    assert_eq!(later.done(Change::Remind, NOW + 299), none);
    // The third is now a day and a second old.
    let too_late = NOW + 300 + 24 * HOUR + 1;
    assert_eq!(later.done(Change::Remind, too_late), reminded(&[], 1));
    assert_eq!(later.done(Change::Remind, too_late), none);
}

/// Another due date brings the reminder back, and so does the next date of a repeating task;
/// a completed or deleted task has none.
#[test]
fn a_new_date_reminds_again() {
    let mut owner = Steps::new();
    owner.done(reminding("moved", "2026-11-08", "12:00"), NOW - HOUR);
    owner.done(reminding("done", "2026-11-08", "12:00"), NOW - HOUR);
    owner.done(reminding("deleted", "2026-11-08", "12:00"), NOW - HOUR);
    let check = Change::Check("done".into(), "2026-11-08".into(), true);
    owner.done(check, NOW - 60);
    owner.done(Change::Delete("deleted".into()), NOW - 30);
    let sent = reminded(&[("moved", "12:00")], 0);
    assert_eq!(owner.done(Change::Remind, NOW), sent);
    owner.done(dates("moved", "2026-11-09", "12:00"), NOW + 1);
    assert_eq!(owner.done(Change::Remind, NOW + 2), reminded(&[], 0));
    assert_eq!(owner.done(Change::Remind, NOW + 24 * HOUR), sent);
    // What comes back by an undo or an uncheck isn't reminded of the past.
    owner.done(Change::Uncheck("done".into()), NOW + 24 * HOUR + 1);
    owner.run(&Change::Remind, NOW + 24 * HOUR + 2).unwrap();
}

/// At most 50 are sent per pass, the earliest first; the rest waits for the next one. The popup
/// has at most 50 too, also those already sent.
#[test]
fn more_than_fifty_reminders_wait_for_the_next_pass() {
    let mut owner = Steps::new();
    owner.edit(|book| {
        for i in 1..=60 {
            let task = Task {
                title: format!("task {i}"),
                due: parse_date("2026-11-08").unwrap(),
                remind_at: Some(RemindAt {
                    hour: i % 12,
                    minute: 0,
                }),
                created_at: (NOW - i64::from(i) * HOUR) * SECOND,
                ..Task::default()
            };
            book.tasks.insert(&new_handle("test", "").unwrap(), task);
        }
    });
    for expected in [50, 10, 0] {
        let sent = owner.done(Change::Remind, NOW);
        assert_eq!(sent.matches("Due: ").count(), expected);
    }
    let book = owner.book();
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
    let new = super::super::create::NewTask {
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
#[test]
fn notifications_are_taken_in_order() {
    let mut owner = Steps::new();
    // The newest task waits longest; the first two for 24 hours and a second, and exactly 24.
    owner.edit(|book| {
        for i in 1..=62 {
            let title = format!("task {i}");
            let note = Notification {
                title: title.clone(),
                body: "Checked".into(),
                created_at: (NOW - 24 * HOUR + 61 - i) * SECOND,
            };
            let task = Task {
                title,
                created_at: i,
                ..Task::default()
            };
            let id = new_handle("test", "").unwrap();
            book.tasks.insert(&id, task);
            book.notifications.insert(&id, note);
        }
    });
    let sent = owner.done(Change::Notify, NOW);
    assert_eq!(sent.matches("Checked").count(), 49);
    assert!(sent.ends_with(", too old: 1"));
    let first = json!({"title": "task 61", "body": "Checked"}).to_string();
    assert!(sent.starts_with(&format!("[{first:?}")), "{sent}");
    assert_eq!(owner.book().notifications.len(), 12);
    // The queue goes on where it stopped.
    let sent = owner.done(Change::Notify, NOW);
    let first = json!({"title": "task 12", "body": "Checked"}).to_string();
    assert!(sent.starts_with(&format!("[{first:?}")), "{sent}");
    assert_eq!(sent.matches("Checked").count(), 12);
    assert_eq!(owner.done(Change::Notify, NOW), "[], too old: 0");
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

/// Handled reminders and phases follow a task that is moved out of an event.
#[test]
fn a_paused_task_reminds_on_its_new_date() {
    let mut owner = Steps::new();
    let new = New {
        title: "run #a".into(),
        due: "2026-11-08".into(),
        remind: "12:00",
        recur: "interval",
        n: "1",
        unit: "day",
        ..New::default()
    };
    owner.done(Change::Create(Box::new(new)), NOW - HOUR);
    let sent = reminded(&[("run", "12:00")], 0);
    assert_eq!(owner.done(Change::Remind, NOW), sent);
    let event = EventValues::new("e", ("2026-11-08", "2026-11-09"), &["a"], &["run"]);
    owner.done(Change::CreateEvent(event, String::new()), NOW + 1);
    assert_eq!(Names::of(&owner.book()).tasks, ["run"]);
    let none = reminded(&[], 0);
    assert_eq!(owner.done(Change::Remind, NOW + 24 * HOUR), none);
    assert_eq!(owner.done(Change::Remind, NOW + 48 * HOUR), sent);
}
