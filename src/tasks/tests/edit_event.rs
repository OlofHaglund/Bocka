//! Tests for editing an event (EV003) and for repeating tasks that go back when
//! an event no longer pauses them. Expected
//! values are the validation checks and abuse cases of `user-stories/EV003-Edit-Event.md`
//! and `design/events.md` "Pausing" and "Editing an event". HTTP checks are in
//! `http/edit_event.rs`, the pure date rule in `recurrence_unit.rs`, the backup in
//! `backup/tests/edit_event.rs`. "Now" is [`NOW`] (Sunday 2026-11-08 12:00 UTC); the
//! Mondays after it are 11-09, 16, 23 and 30.

use super::snapshot;
use super::{
    NOW, UNKNOWN, add, app,
    app::{
        add_task_tag, create, create_event, create_view, delay_task, delete_event_at, delete_tag,
        delete_task, get_event, list, remove_task_tag, save_event_as_template, set_completed,
        undo_delete_task, update_dates, update_event,
    },
    bounded, completed_of, insert_tag, link, names_on, tag_handle, tag_names,
    views::code,
};
use crate::auth::tests::data::{
    change, day, edit_task, look, remove_rows, seed_events, tasks, world,
};
use crate::clock::{self, SECOND};
use crate::tasks::{phases::Phase, recurrence::days_between, validation::CalDate};
use crate::{
    storage::file::Storage,
    tasks::{
        api::EventDetail, book::create::NewTask, custom_views::ViewForm, events::EventForm,
        recurrence::RecurFields, views::View,
    },
};

/// Every Monday, forever.
const MONDAYS: RecurFields<'static> = RecurFields {
    recur: "weekly",
    n: "",
    unit: "",
    weekday: "1",
    month: "",
    day: "",
    until: "",
};

/// Three days after the check.
const AFTER_3_DAYS: RecurFields<'static> = RecurFields {
    recur: "after_done",
    n: "3",
    unit: "day",
    weekday: "",
    month: "",
    day: "",
    until: "",
};

/// Everything stored about events, their tasks and tags (every column), to prove that
/// nothing was written.
pub(super) async fn stored(storage: &Storage) -> String {
    world(storage).await
}

/// Noon UTC of a day of November 2026 (31 is 12-01).
fn on(day: i64) -> Option<i64> {
    Some(NOW + (day - 8) * 86_400)
}

/// A repeating task; returns its handle.
async fn repeating(storage: &Storage, title: &str, due: &str, recur: RecurFields<'_>) -> String {
    starting(storage, title, due, "", recur).await
}

/// A repeating task with a start date; returns its handle.
async fn starting(
    storage: &Storage,
    title: &str,
    due: &str,
    start: &str,
    recur: RecurFields<'_>,
) -> String {
    let existing = super::count(storage).await;
    let new = NewTask {
        title,
        due,
        start,
        recur,
        ..Default::default()
    };
    let clock = Some(NOW - 1_000_000 + 61 * existing as i64);
    create(storage, &new, clock).await.unwrap()
}

/// An event form.
fn form<'a>(
    name: &'a str,
    start: &'a str,
    end: &'a str,
    tags: &'a str,
    pauses: &'a str,
) -> EventForm<'a> {
    EventForm {
        name,
        start,
        end,
        tags,
        pauses,
    }
}

/// An event in December with these tags that pauses nothing.
fn dated<'a>(tags: &'a str, name: &'a str) -> EventForm<'a> {
    form(name, "2026-12-01", "2026-12-05", tags, "")
}

/// The handle of a tag that a task has, so it stays when the events are gone.
async fn used_tag(storage: &Storage) -> String {
    let row = add(storage, "row", None, None).await;
    add_task_tag(storage, &row, "T", None).await.unwrap();
    tag_handle(storage, "T").await
}

/// Creates the event of `form` with a clock that never trips the creation rate.
async fn event(storage: &Storage, form: &EventForm<'_>) -> String {
    let existing = look(storage, |book| book.views.len() + book.events.len()).await as i64;
    create_event(storage, form, Some(NOW - 100_000 + 61 * existing))
        .await
        .unwrap()
        .id
}

/// Saves `form` over the event at [`NOW`]; it must succeed.
async fn save(storage: &Storage, event: &str, form: &EventForm<'_>) {
    update_event(storage, event, form, Some(NOW)).await.unwrap();
}

/// The due date of a task.
async fn due(storage: &Storage, handle: &str) -> String {
    dates(storage, handle).await.0
}

/// Due and start date of a task (an empty text: none).
async fn dates(storage: &Storage, handle: &str) -> (String, String) {
    let task = snapshot(storage, handle).await;
    let text = |day: Option<CalDate>| day.map(|day| day.to_string()).unwrap_or_default();
    (text(task.due), text(task.start))
}

/// The remembered dates of a task: without pauses, and moved to.
async fn remembered(storage: &Storage, handle: &str) -> Option<(String, String)> {
    let repeat = snapshot(storage, handle).await.repeat.unwrap();
    let (unpaused, moved) = (repeat.unpaused_due, repeat.moved_due);
    assert_eq!(unpaused.is_some(), moved.is_some(), "both or neither");
    Some((unpaused?.to_string(), moved?.to_string()))
}

/// Checks (or unchecks) a task at `now`, shown with its stored due date.
async fn check(storage: &Storage, handle: &str, checked: bool, now: Option<i64>) {
    let shown = due(storage, handle).await;
    set_completed(storage, handle, checked, &shown, "UTC", now)
        .await
        .unwrap();
}

/// The handles of an event's tags as `update_event` takes them.
fn tags_of(event: &EventDetail) -> String {
    let ids: Vec<&str> = event.tags.iter().map(|t| t.id.as_str()).collect();
    ids.join(" ")
}

/// Asserts that `get_event` returns the values of `form`, its tags being `tags`.
async fn assert_reads(storage: &Storage, handle: &str, form: &EventForm<'_>, tags: &[&str]) {
    let got = get_event(storage, handle).await.unwrap();
    assert_eq!(got.id, handle);
    assert_eq!(
        (&*got.name, &*got.start_date, &*got.end_date),
        (form.name, form.start, form.end)
    );
    let names: Vec<&str> = got.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, tags);
    for tag in &got.tags {
        assert_eq!(tag.id, tag_handle(storage, &tag.name).await);
    }
    let mut have: Vec<&str> = got.pauses.iter().map(String::as_str).collect();
    let mut want: Vec<&str> = form.pauses.split_whitespace().collect();
    have.sort_unstable();
    want.sort_unstable();
    assert_eq!(have, want);
}

// ---- reading and saving --------------------------------------------------------

/// EV003: `get_event` returns exactly what was stored (tags by name), and saving those
/// values changes nothing: no row of the event, no task date, not even of a task the
/// owner put inside the period.
#[tokio::test]
async fn saving_what_was_read_changes_nothing() {
    let storage = Storage::in_memory();
    let work = insert_tag(&storage, "Work").await;
    let home = insert_tag(&storage, "home").await;
    let both = format!("{work} {home}");
    let moved = starting(&storage, "moved", "2026-11-09", "2026-11-07", MONDAYS).await;
    let later = repeating(&storage, "later", "2026-11-30", MONDAYS).await;
    let own = repeating(&storage, "put inside", "2026-11-20", AFTER_3_DAYS).await;
    let pauses = format!("{moved} {later} {own}");
    let cases = [
        (
            form("Trip", "2026-11-09", "2026-11-15", &both, &pauses),
            vec!["home", "Work"],
        ),
        (
            form(
                "\"<b>\" ' \u{00C5}\u{4E2D}",
                "2000-01-01",
                "2000-01-01",
                &work,
                "",
            ),
            vec!["Work"],
        ),
        (
            form("Last day", "2100-12-31", "2100-12-31", &home, &later),
            vec!["home"],
        ),
    ];
    let mut events = Vec::new();
    for (form, _) in &cases {
        events.push(event(&storage, form).await);
    }
    // Inside the first event's period by the owner's choice.
    update_dates(&storage, &own, "2026-11-12", "", &AFTER_3_DAYS, "")
        .await
        .unwrap();
    let before = stored(&storage).await;
    for ((form, tags), handle) in cases.iter().zip(&events) {
        assert_reads(&storage, handle, form, tags).await;
        let read = get_event(&storage, handle).await.unwrap();
        let (tags, pauses) = (tags_of(&read), read.pauses.join(" "));
        let same = EventForm {
            name: &read.name,
            start: &read.start_date,
            end: &read.end_date,
            tags: &tags,
            pauses: &pauses,
        };
        // Also a week later, when the old date of `moved` has passed.
        for now in [Some(NOW), on(20), None] {
            let link = update_event(&storage, handle, &same, now).await.unwrap();
            assert_eq!((&link.id, &link.name), (handle, &read.name));
            assert_eq!(
                (&link.start_date, &link.end_date, link.paused as usize),
                (&read.start_date, &read.end_date, read.pauses.len())
            );
            assert_eq!(stored(&storage).await, before, "{}", form.name);
        }
    }
}

/// EV003: name, dates, tags and pauses can each be changed; the handle, pin, creation
/// time, phases and place in the pane stay. A task that is not paused keeps its date,
/// and other events do not change.
#[tokio::test]
async fn each_field_can_be_changed_and_the_rest_stays() {
    let storage = Storage::in_memory();
    let a = insert_tag(&storage, "A").await;
    let b = insert_tag(&storage, "B").await;
    let plain = add(&storage, "plain", Some("2026-11-10"), Some("2026-11-09")).await;
    link(&storage, &plain, &a).await;
    let p = repeating(&storage, "p", "2027-03-01", MONDAYS).await;
    let q = repeating(&storage, "q", "2027-03-01", MONDAYS).await;
    let unpaused = repeating(&storage, "unpaused", "2026-11-09", MONDAYS).await;
    let first = form("First", "2026-11-09", "2026-11-15", &a, &p);
    let full = form("Edited", "2026-11-09", "2026-11-15", &a, &p);
    let last = form("Last", "2026-11-09", "2026-11-15", &b, &q);
    let first_id = event(&storage, &first).await;
    let edited = event(&storage, &full).await;
    let last_id = event(&storage, &last).await;
    for e in [&edited, &first_id] {
        app::set_pinned(&storage, &View::Event(e.clone()), true)
            .await
            .unwrap();
    }
    let events = [first_id.clone(), edited.clone(), last_id.clone()];
    edit_task(&storage, &plain, |task| {
        task.phases = events.map(|event| (event, Phase::During)).into();
    })
    .await;
    let kept = || async {
        let id = edited.clone();
        let event = look(&storage, move |book| book.events.get(&id).unwrap().clone()).await;
        let plain = snapshot(&storage, &plain).await;
        let unpaused = snapshot(&storage, &unpaused).await;
        (event.created_at, event.pinned_at, plain, unpaused)
    };
    let before = kept().await;
    let (ab, pq) = (format!("{a} {b}"), format!("{p} {q}"));
    let steps = [
        (
            EventForm {
                name: "Renamed",
                ..full
            },
            vec!["A"],
        ),
        (
            EventForm {
                start: "2026-11-01",
                ..full
            },
            vec!["A"],
        ),
        (
            EventForm {
                end: "2026-12-24",
                ..full
            },
            vec!["A"],
        ),
        (
            EventForm {
                start: "2031-01-01",
                end: "2031-01-01",
                ..full
            },
            vec!["A"],
        ),
        (EventForm { tags: &ab, ..full }, vec!["A", "B"]),
        // Without the tag of the task that has a phase: the phase is kept.
        (EventForm { tags: &b, ..full }, vec!["B"]),
        (
            EventForm {
                pauses: &pq,
                ..full
            },
            vec!["A"],
        ),
        (EventForm { pauses: &q, ..full }, vec!["A"]),
        (EventForm { pauses: "", ..full }, vec!["A"]),
        (full, vec!["A"]),
    ];
    for (i, (form, tags)) in steps.iter().enumerate() {
        let link = update_event(&storage, &edited, form, Some(NOW))
            .await
            .unwrap();
        assert_eq!(link.paused as usize, form.pauses.split_whitespace().count());
        assert_reads(&storage, &edited, form, tags).await;
        assert_eq!(kept().await, before, "step {i}");
        let l = list(&storage, View::Event(edited.clone()), "UTC", Some(NOW))
            .await
            .unwrap();
        assert_eq!(l.event.as_ref(), Some(&link), "step {i}");
        let pane: Vec<&str> = l.events.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(pane, ["First", form.name, "Last"], "step {i}");
        assert_eq!(l.pinned.len(), 2, "step {i}");
        assert_reads(&storage, &first_id, &first, &["A"]).await;
        assert_reads(&storage, &last_id, &last, &["B"]).await;
    }
}

/// EV003: the event may keep its name, also in another case; the name of another event
/// or of a view, in any case, is `view_name_taken` and changes nothing. A name given up
/// by a rename can be used again.
#[tokio::test]
async fn only_names_of_others_are_taken() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let named = |name| form(name, "2026-12-01", "2026-12-05", &tag, "");
    let mine = event(&storage, &named("Mine")).await;
    event(&storage, &named("Other")).await;
    let view = |name| ViewForm {
        due_from: "2026-11-01",
        ..super::views::base(name)
    };
    create_view(&storage, &view("A view"), Some(NOW))
        .await
        .unwrap();
    for name in ["Mine", "MINE", "  mine  "] {
        let r = update_event(&storage, &mine, &named(name), Some(NOW)).await;
        assert_eq!(r.unwrap().name, name.trim());
        assert_eq!(get_event(&storage, &mine).await.unwrap().name, name.trim());
    }
    let before = stored(&storage).await;
    for name in ["Other", "other", " OTHER ", "A view", "a VIEW"] {
        let change = EventForm {
            end: "2026-12-31",
            ..named(name)
        };
        let r = update_event(&storage, &mine, &change, Some(NOW)).await;
        assert_eq!(code(&r), "view_name_taken", "{name}");
        assert_eq!(stored(&storage).await, before, "{name}");
    }
    save(&storage, &mine, &named("New name")).await;
    let r = create_view(&storage, &view("NEW NAME"), Some(NOW + 100)).await;
    assert_eq!(code(&r), "view_name_taken");
    event(&storage, &named("Mine")).await;
}

/// EV003-A4: whatever `create_event` refuses, `update_event` refuses with the same
/// code, and nothing changes: no event, tag or task.
#[tokio::test]
async fn every_rule_of_creating_holds_for_an_edit() {
    let storage = Storage::in_memory();
    let t = insert_tag(&storage, "T").await;
    let p = repeating(&storage, "p", "2026-11-09", MONDAYS).await;
    let plain = add(&storage, "plain", None, None).await;
    let once = RecurFields {
        until: "2026-11-09",
        ..MONDAYS
    };
    let ended = repeating(&storage, "ended", "2026-11-09", once).await;
    check(&storage, &ended, true, Some(NOW)).await;
    let ok = form("Kept", "2026-11-09", "2026-11-15", &t, &p);
    let kept = event(&storage, &ok).await;
    let view = create_view(
        &storage,
        &ViewForm {
            tags: &t,
            ..super::views::base("v")
        },
        Some(NOW),
    )
    .await
    .unwrap()
    .id;
    let many = |n: u32| {
        (1..=n)
            .map(|i| format!("00000000-0000-4000-8000-{i:012x}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (long, huge) = ("n".repeat(51), "x".repeat(10_000));
    let eleven = many(11);
    let tag_unknown = format!("{t} {UNKNOWN}");
    let task_unknown = format!("{p} {UNKNOWN}");
    let task_plain = format!("{p} {plain}");
    let x = EventForm {
        name: "x",
        end: "2026-11-30",
        ..ok
    };
    let mut cases = Vec::new();
    for (name, want) in [
        ("", "view_name_empty"),
        (" \u{3000} ", "view_name_empty"),
        (&long, "view_name_long"),
        (&huge, "view_name_long"),
        ("a\nb", "view_name_chars"),
        ("a\u{202E}b", "view_name_chars"),
        ("a\0b", "view_name_chars"),
    ] {
        cases.push((EventForm { name, ..x }, want));
    }
    for (start, end, want) in [
        ("2026-12-06", "2026-12-05", "date_order"),
        ("1999-12-31", "2026-12-05", "date_range"),
        ("2026-12-01", "2101-01-01", "date_range"),
        ("2026-02-30", "2026-12-05", "date_invalid"),
        ("2026-12-01", "2026-12-05'; --", "date_invalid"),
        ("2026-12-01", "infinity", "date_invalid"),
        ("", "2026-12-05", "date_invalid"),
        ("2026-12-01", "", "date_invalid"),
    ] {
        cases.push((EventForm { start, end, ..x }, want));
    }
    for (tags, want) in [
        ("", "event_tags"),
        ("  ", "event_tags"),
        (eleven.as_str(), "view_tags"),
        (&tag_unknown, "tag_gone"),
        ("zzz", "tag_gone"),
        (&kept, "tag_gone"),
        (&view, "tag_gone"),
        (&p, "tag_gone"),
    ] {
        cases.push((EventForm { tags, ..x }, want));
    }
    for (pauses, want) in [
        (UNKNOWN, "task_gone"),
        ("1", "task_gone"),
        ("'; DROP TABLE tasks;--", "task_gone"),
        (&plain, "task_gone"),
        (&ended, "task_gone"),
        (&task_unknown, "task_gone"),
        (&task_plain, "task_gone"),
        (&t, "task_gone"),
    ] {
        cases.push((EventForm { pauses, ..x }, want));
    }
    let before = stored(&storage).await;
    for (form, want) in &cases {
        let what = format!("{form:.200?}");
        let created = create_event(&storage, form, Some(NOW + 1000)).await;
        let changed = update_event(&storage, &kept, form, Some(NOW)).await;
        assert_eq!(code(&created), *want, "{what}");
        assert_eq!(code(&changed), *want, "{what}");
        assert_eq!(stored(&storage).await, before, "{what}");
    }
}

/// EV003: the limits on creating do not apply: an event can be edited when there are 100
/// events, many times within a minute, and after the creation rate was used
/// up. Editing does not use up the creation rate either.
#[tokio::test]
async fn editing_is_not_limited_like_creating() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let old = create_event(&storage, &dated(&tag, "old"), Some(NOW - 3600))
        .await
        .unwrap()
        .id;
    for i in 0..10 {
        let name = format!("edit {i}");
        update_event(&storage, &old, &dated(&tag, &name), None)
            .await
            .unwrap();
    }
    for i in 0..5 {
        let name = format!("new {i}");
        let r = create_event(&storage, &dated(&tag, &name), None).await;
        assert_eq!(code(&r), "ok", "{i}");
    }
    let r = create_event(&storage, &dated(&tag, "sixth"), None).await;
    assert_eq!(code(&r), "view_rate");
    update_event(&storage, &old, &dated(&tag, "rate used up"), None)
        .await
        .unwrap();
    seed_events(&storage, 94).await;
    let later = Some(clock::now() / SECOND + 1000);
    let r = create_event(&storage, &dated(&tag, "101st"), later).await;
    assert_eq!(code(&r), "event_limit");
    update_event(&storage, &old, &dated(&tag, "at the limit"), None)
        .await
        .unwrap();
    assert_eq!(
        get_event(&storage, &old).await.unwrap().name,
        "at the limit"
    );
}

/// EV003: a pause of a task that is completed or no longer repeats is not in the dialog
/// and survives an edit, so it works again when the task does.
#[tokio::test]
async fn pauses_of_finished_tasks_survive() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let once = RecurFields {
        until: "2026-11-09",
        ..MONDAYS
    };
    let done = repeating(&storage, "done", "2026-11-09", once).await;
    let plain = repeating(&storage, "plain", "2026-11-09", MONDAYS).await;
    let active = repeating(&storage, "active", "2026-11-09", MONDAYS).await;
    let all = format!("{done} {plain} {active}");
    let trip = form("Trip", "2026-11-16", "2026-11-22", &tag, &all);
    let ev = event(&storage, &trip).await;
    check(&storage, &done, true, Some(NOW)).await;
    assert!(completed_of(&storage, &done).await.is_some());
    update_dates(
        &storage,
        &plain,
        "2026-11-09",
        "",
        &RecurFields::default(),
        "",
    )
    .await
    .unwrap();
    assert_eq!(get_event(&storage, &ev).await.unwrap().pauses, [active]);

    let edited = EventForm {
        name: "Edited",
        end: "2026-11-23",
        pauses: "",
        ..trip
    };
    save(&storage, &ev, &edited).await;
    let id = ev.clone();
    let rows = look(&storage, move |book| {
        book.events.get(&id).unwrap().paused.len()
    })
    .await;
    assert_eq!(rows, 2, "only the active one was taken off");
    check(&storage, &done, false, Some(NOW)).await;
    update_dates(&storage, &plain, "2026-11-09", "", &MONDAYS, "")
        .await
        .unwrap();
    let mut pauses = get_event(&storage, &ev).await.unwrap().pauses;
    pauses.sort();
    let mut want = [done, plain.clone()];
    want.sort();
    assert_eq!(pauses, want);
    check(&storage, &plain, true, Some(NOW)).await;
    assert_eq!(due(&storage, &plain).await, "2026-11-30", "still skipped");
}

/// EV003: a tag that only this event used is deleted when removed; one that a task, a
/// view, another event or an event template uses stays, and so does one the event
/// keeps. A refused save deletes no tag.
#[tokio::test]
async fn only_tags_nothing_else_uses_are_deleted() {
    let storage = Storage::in_memory();
    let row = add(&storage, "row", None, None).await;
    let names = [
        "alone",
        "by-event",
        "by-task",
        "by-template",
        "by-view",
        "kept",
        "main/sub",
    ];
    for name in names {
        add_task_tag(&storage, &row, name, None).await.unwrap();
    }
    let h = |name: &'static str| tag_handle(&storage, name);
    event(&storage, &dated(&h("by-event").await, "Other")).await;
    let source = event(&storage, &dated(&h("by-template").await, "Source")).await;
    save_event_as_template(&storage, &source, None)
        .await
        .unwrap();
    delete_event_at(&storage, &source, None).await.unwrap();
    let by_view = h("by-view").await;
    let view = ViewForm {
        tags: &by_view,
        ..super::views::base("v")
    };
    create_view(&storage, &view, Some(NOW)).await.unwrap();
    let mut all = Vec::new();
    for name in names {
        all.push(h(name).await);
    }
    let all = all.join(" ");
    let edited = event(&storage, &dated(&all, "Edited")).await;
    for name in names.iter().filter(|n| **n != "by-task") {
        let tag = tag_handle(&storage, name).await;
        remove_task_tag(&storage, &row, &tag).await.unwrap();
    }
    assert_eq!(tag_names(&storage).await.len(), 8, "with the main tag");

    let kept = h("kept").await;
    let before = stored(&storage).await;
    let r = update_event(&storage, &edited, &dated(&kept, "other"), Some(NOW)).await;
    assert_eq!(code(&r), "view_name_taken");
    assert_eq!(stored(&storage).await, before);

    let form = dated(&kept, "Edited");
    save(&storage, &edited, &form).await;
    assert_reads(&storage, &edited, &form, &["kept"]).await;
    assert_eq!(
        tag_names(&storage).await,
        ["by-event", "by-task", "by-template", "by-view", "kept"]
    );
    assert_eq!(names_on(&storage, &row).await, ["by-task"]);
}

/// EV003-A4: only an event can be read or changed: the handle of a view, tag or task, a
/// deleted event and unknown or malformed values are `view_gone` for both functions,
/// and nothing is written.
#[tokio::test]
async fn anything_but_an_event_is_gone() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let task = repeating(&storage, "p", "2026-11-09", MONDAYS).await;
    let trip = form("Trip", "2026-11-09", "2026-11-15", &tag, &task);
    let ev = event(&storage, &trip).await;
    let deleted = event(
        &storage,
        &EventForm {
            name: "deleted",
            ..trip
        },
    )
    .await;
    delete_event_at(&storage, &deleted, Some(NOW))
        .await
        .unwrap();
    let view = ViewForm {
        tags: &tag,
        ..super::views::base("v")
    };
    let view = create_view(&storage, &view, Some(NOW)).await.unwrap().id;

    let before = stored(&storage).await;
    let change = EventForm {
        name: "changed",
        pauses: "",
        ..trip
    };
    for handle in [
        view,
        tag.clone(),
        task.clone(),
        deleted,
        UNKNOWN.to_owned(),
        ev[1..].to_owned(),
        format!("event:{ev}"),
        format!("{{{ev}}}"),
        format!(" {ev}"),
        format!("{ev}\0"),
        format!("{ev}' OR '1'='1"),
        ev.replace('-', ""),
        "today".to_owned(),
        "all".to_owned(),
        String::new(),
        "%".to_owned(),
        "a".repeat(10_000),
    ] {
        let read = get_event(&storage, &handle).await;
        assert_eq!(code(&read), "view_gone", "{handle:.60}");
        let changed = update_event(&storage, &handle, &change, Some(NOW)).await;
        assert_eq!(code(&changed), "view_gone", "{handle:.60}");
    }
    assert_eq!(stored(&storage).await, before);
}

// ---- moving back ---------------------------------------------------------------

/// The ways an event stops pausing a task due on 11-09 that it moved to 11-16.
#[derive(Debug, Clone, Copy)]
enum End {
    /// Its start moves past the old date.
    Shortened,
    /// The whole period moves away.
    Moved,
    /// The task is no longer paused.
    Unpaused,
    /// The event is deleted.
    Deleted,
}

const ENDS: [End; 4] = [End::Shortened, End::Moved, End::Unpaused, End::Deleted];

impl End {
    /// Does it to the event `handle` that was made from `form`.
    async fn apply(self, storage: &Storage, handle: &str, form: &EventForm<'_>, now: Option<i64>) {
        let change = match self {
            End::Shortened => EventForm {
                start: form.end,
                ..*form
            },
            End::Moved => EventForm {
                start: "2027-06-01",
                end: "2027-06-05",
                ..*form
            },
            End::Unpaused => EventForm {
                pauses: "",
                ..*form
            },
            End::Deleted => return delete_event_at(storage, handle, now).await.unwrap(),
        };
        update_event(storage, handle, &change, now).await.unwrap();
    }
}

/// EV003: a task that the event moved goes back to its old date when the event is
/// shortened, moved, no longer pauses it or is deleted; its start date keeps its
/// distance, and nothing is remembered any more. Other tasks stay.
#[tokio::test]
async fn a_moved_task_goes_back() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let plain = add(&storage, "plain", Some("2026-11-12"), None).await;
    for (i, end) in ENDS.into_iter().enumerate() {
        let weekly = starting(&storage, "weekly", "2026-11-09", "2026-11-07", MONDAYS).await;
        let after = repeating(&storage, "after", "2026-11-12", AFTER_3_DAYS).await;
        let outside = repeating(&storage, "outside", "2026-11-16", MONDAYS).await;
        let pauses = format!("{weekly} {after} {outside}");
        let name = format!("Trip {i}");
        let trip = form(&name, "2026-11-09", "2026-11-15", &tag, &pauses);
        let ev = event(&storage, &trip).await;
        assert_eq!(
            dates(&storage, &weekly).await,
            ("2026-11-16".into(), "2026-11-14".into())
        );
        assert_eq!(due(&storage, &after).await, "2026-11-16");
        assert_eq!(
            remembered(&storage, &weekly).await,
            Some(("2026-11-09".into(), "2026-11-16".into()))
        );
        assert_eq!(remembered(&storage, &outside).await, None);

        end.apply(&storage, &ev, &trip, Some(NOW)).await;
        assert_eq!(
            dates(&storage, &weekly).await,
            ("2026-11-09".into(), "2026-11-07".into()),
            "{end:?}"
        );
        assert_eq!(due(&storage, &after).await, "2026-11-12", "{end:?}");
        assert_eq!(due(&storage, &outside).await, "2026-11-16", "{end:?}");
        for task in [&weekly, &after, &outside] {
            assert_eq!(remembered(&storage, task).await, None, "{end:?}");
        }
        assert_eq!(due(&storage, &plain).await, "2026-11-12");
    }
}

/// EV003, TA004: deleting the only tag of an event deletes the event, and the task it
/// moved goes back; an event with another tag stays and keeps its task where it is.
/// (Far ahead, since `delete_tag` uses the real clock.)
#[tokio::test]
async fn deleting_the_only_tag_of_an_event_moves_its_task_back() {
    let storage = Storage::in_memory();
    let only = insert_tag(&storage, "only").await;
    let other = insert_tag(&storage, "other").await;
    let both = format!("{only} {other}");
    let back = starting(&storage, "back", "2090-11-12", "2090-11-02", AFTER_3_DAYS).await;
    let stays = repeating(&storage, "stays", "2090-11-12", AFTER_3_DAYS).await;
    let shared = repeating(&storage, "shared", "2090-11-12", AFTER_3_DAYS).await;
    let (p1, p2) = (format!("{back} {shared}"), format!("{stays} {shared}"));
    let gone = event(
        &storage,
        &form("Gone", "2090-11-10", "2090-11-20", &only, &p1),
    )
    .await;
    event(
        &storage,
        &form("Kept", "2090-11-10", "2090-11-15", &both, &p2),
    )
    .await;
    assert_eq!(due(&storage, &back).await, "2090-11-21");
    assert_eq!(due(&storage, &shared).await, "2090-11-21");
    let before = stored(&storage).await;
    let r = delete_tag(&storage, &only, "").await;
    assert_eq!(code(&r), "tag_confirm");
    assert_eq!(stored(&storage).await, before);
    delete_tag(&storage, &only, &gone).await.unwrap();
    assert_eq!(
        dates(&storage, &back).await,
        ("2090-11-12".into(), "2090-11-02".into())
    );
    assert_eq!(due(&storage, &stays).await, "2090-11-16");
    assert_eq!(
        due(&storage, &shared).await,
        "2090-11-16",
        "as far as allowed"
    );
}

/// EV003-A2: if the old date has passed, the task gets its first date from today on
/// (today included, for `after_done` today itself), for every kind of rule; on the old
/// date itself and before it, the old date comes back. Never a later date than now.
#[tokio::test]
async fn a_passed_date_becomes_the_first_one_from_today() {
    let storage = Storage::in_memory();
    let tag = used_tag(&storage).await;
    let rule = |recur, n, unit, weekday, month, day| RecurFields {
        recur,
        n,
        unit,
        weekday,
        month,
        day,
        until: "",
    };
    // Due 11-09, paused 11-09 to 11-30; deleted on Wednesday 11-18.
    let cases = [
        (MONDAYS, "2026-12-07", "2026-11-23"),
        (
            rule("weekly", "", "", "135", "", ""),
            "2026-12-02",
            "2026-11-18",
        ),
        (
            rule("monthly_day", "", "", "", "", "20"),
            "2026-12-20",
            "2026-11-20",
        ),
        (
            rule("monthly_day", "", "", "", "", "18"),
            "2026-12-18",
            "2026-11-18",
        ),
        (
            rule("monthly_first", "", "", "", "", ""),
            "2026-12-01",
            "2026-12-01",
        ),
        (
            rule("monthly_last", "", "", "", "", ""),
            "2026-12-31",
            "2026-11-30",
        ),
        (
            rule("yearly", "", "", "", "11", "25"),
            "2027-11-25",
            "2026-11-25",
        ),
        (
            rule("yearly", "", "", "", "11", "9"),
            "2027-11-09",
            "2027-11-09",
        ),
        (
            rule("interval", "2", "day", "", "", ""),
            "2026-12-01",
            "2026-11-19",
        ),
        (
            rule("interval", "1", "week", "", "", ""),
            "2026-12-07",
            "2026-11-23",
        ),
        (
            rule("interval", "1", "month", "", "", ""),
            "2026-12-09",
            "2026-12-09",
        ),
        (AFTER_3_DAYS, "2026-12-01", "2026-11-18"),
    ];
    for (i, (recur, moved, back)) in cases.into_iter().enumerate() {
        for (now, want) in [
            (Some(NOW), "2026-11-09"),
            (on(9), "2026-11-09"),
            (on(18), back),
            // After the event (12-10, or 2028 for a yearly rule) the task stays.
            (Some(NOW + 800 * 86_400), moved),
        ] {
            let task = starting(&storage, "t", "2026-11-09", "2026-11-08", recur).await;
            let trip = form("Trip", "2026-11-09", "2026-11-30", &tag, &task);
            let ev = event(&storage, &trip).await;
            assert_eq!(due(&storage, &task).await, moved, "case {i}");
            // Alternately deleted and unpaused.
            if i % 2 == 0 {
                End::Unpaused.apply(&storage, &ev, &trip, now).await;
            }
            delete_event_at(&storage, &ev, now).await.unwrap();
            assert_eq!(due(&storage, &task).await, want, "case {i} at {now:?}");
            let dates = snapshot(&storage, &task).await;
            let distance = days_between(dates.start.unwrap(), dates.due.unwrap());
            assert_eq!(distance, 1);
        }
    }
}

/// EV003: "today" is the day in the owner's stored time zone, not in UTC.
#[tokio::test]
async fn today_is_the_day_in_the_owners_zone() {
    let storage = Storage::in_memory();
    let tag = used_tag(&storage).await;
    // Noon UTC on 11-12 is 02:00 on 11-13 in Kiritimati and 01:00 on 11-12 in Niue.
    for (i, (zone, want)) in [
        ("Pacific/Kiritimati", "2026-11-13"),
        ("Pacific/Niue", "2026-11-12"),
    ]
    .into_iter()
    .enumerate()
    {
        change(&storage, move |book| book.remember_zone(zone)).await;
        let task = repeating(&storage, "t", "2026-11-12", AFTER_3_DAYS).await;
        let name = format!("Trip {i}");
        let ev = event(
            &storage,
            &form(&name, "2026-11-10", "2026-11-14", &tag, &task),
        )
        .await;
        let edited = form(&name, "2026-11-10", "2026-11-14", &tag, "");
        update_event(&storage, &ev, &edited, on(12)).await.unwrap();
        assert_eq!(due(&storage, &task).await, want, "{zone}");
    }
}

/// EV003: a task moved by a check that skipped the event goes back too, to the date it
/// would have had; undoing that check afterwards still gives the date before it.
#[tokio::test]
async fn a_check_that_skipped_the_event_is_corrected() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    for (i, end) in ENDS.into_iter().enumerate() {
        let weekly = starting(&storage, "weekly", "2026-11-09", "2026-11-08", MONDAYS).await;
        let after = repeating(&storage, "after", "2026-11-09", AFTER_3_DAYS).await;
        let name = format!("Trip {i}");
        // Checked on 11-15: the next dates are 11-16 and 11-18.
        let pauses = format!("{weekly} {after}");
        let trip = form(&name, "2026-11-16", "2026-11-22", &tag, &pauses);
        let ev = event(&storage, &trip).await;
        for task in [&weekly, &after] {
            assert_eq!(due(&storage, task).await, "2026-11-09");
            check(&storage, task, true, on(15)).await;
            assert_eq!(due(&storage, task).await, "2026-11-23");
        }
        end.apply(&storage, &ev, &trip, on(15)).await;
        assert_eq!(
            dates(&storage, &weekly).await,
            ("2026-11-16".into(), "2026-11-15".into()),
            "{end:?}"
        );
        assert_eq!(due(&storage, &after).await, "2026-11-18", "{end:?}");
        for task in [&weekly, &after] {
            check(&storage, task, false, on(15)).await;
            assert_eq!(due(&storage, task).await, "2026-11-09", "{end:?}");
        }
        assert_eq!(dates(&storage, &weekly).await.1, "2026-11-08");
    }
}

/// `design/events.md`: undoing a check gives the old dates back, but not the remembered
/// date, so the task then stays; what the undone check remembered has no effect.
#[tokio::test]
async fn after_an_undone_check_the_task_stays() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let moved = repeating(&storage, "moved", "2026-11-09", MONDAYS).await;
    let skipped = repeating(&storage, "skipped", "2026-11-02", MONDAYS).await;
    let both = format!("{moved} {skipped}");
    let ev = event(
        &storage,
        &form("Trip", "2026-11-09", "2026-11-15", &tag, &both),
    )
    .await;
    for (task, shown, next) in [
        (&moved, "2026-11-16", "2026-11-23"),
        (&skipped, "2026-11-02", "2026-11-16"),
    ] {
        assert_eq!(due(&storage, task).await, shown);
        check(&storage, task, true, Some(NOW)).await;
        assert_eq!(due(&storage, task).await, next);
        check(&storage, task, false, Some(NOW)).await;
        assert_eq!(due(&storage, task).await, shown);
    }
    delete_event_at(&storage, &ev, Some(NOW)).await.unwrap();
    assert_eq!(due(&storage, &moved).await, "2026-11-16");
    assert_eq!(due(&storage, &skipped).await, "2026-11-02");
    // The next check does not skip any more.
    check(&storage, &skipped, true, Some(NOW)).await;
    assert_eq!(due(&storage, &skipped).await, "2026-11-09");
}

/// EV003: with two events pausing the task, removing one only moves it as far back as
/// the other allows; removing both, in either order, brings the first date back.
#[tokio::test]
async fn two_events_release_a_task_step_by_step() {
    let storage = Storage::in_memory();
    let t = used_tag(&storage).await;
    let (week1, week2) = (("2026-11-09", "2026-11-15"), ("2026-11-16", "2026-11-22"));
    let long = ("2026-11-09", "2026-11-22");
    // First and second event, then the dates after removing the first, the second.
    for (a, b, without_a, without_b) in [
        (week1, week2, "2026-11-09", "2026-11-16"),
        (week1, long, "2026-11-23", "2026-11-16"),
        (long, long, "2026-11-23", "2026-11-23"),
    ] {
        for first in [true, false] {
            let task = repeating(&storage, "t", "2026-11-09", MONDAYS).await;
            let fa = form("A", a.0, a.1, &t, &task);
            let fb = form("B", b.0, b.1, &t, &task);
            let (ea, eb) = (event(&storage, &fa).await, event(&storage, &fb).await);
            assert_eq!(due(&storage, &task).await, "2026-11-23");
            let (one, two, want) = if first {
                (&ea, &eb, without_a)
            } else {
                (&eb, &ea, without_b)
            };
            delete_event_at(&storage, one, Some(NOW)).await.unwrap();
            assert_eq!(due(&storage, &task).await, want, "{a:?} {b:?} {first}");
            delete_event_at(&storage, two, Some(NOW)).await.unwrap();
            assert_eq!(
                due(&storage, &task).await,
                "2026-11-09",
                "{a:?} {b:?} {first}"
            );
            assert_eq!(remembered(&storage, &task).await, None);
        }
    }
    // A check that skipped both, released in two steps.
    let task = repeating(&storage, "checked", "2026-11-02", MONDAYS).await;
    let ea = event(&storage, &form("A", week1.0, week1.1, &t, &task)).await;
    let eb = event(&storage, &form("B", week2.0, week2.1, &t, &task)).await;
    check(&storage, &task, true, Some(NOW)).await;
    assert_eq!(due(&storage, &task).await, "2026-11-23");
    save(&storage, &eb, &form("B", week2.0, week2.1, &t, "")).await;
    assert_eq!(due(&storage, &task).await, "2026-11-16");
    save(&storage, &ea, &form("A", week1.0, week1.1, &t, "")).await;
    assert_eq!(due(&storage, &task).await, "2026-11-09");
}

/// EV003: a longer event, or a newly paused task due inside it, moves the task out, to
/// the first date after it; moving it twice still remembers the first date.
#[tokio::test]
async fn a_task_moves_out_of_the_changed_period() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let task = starting(&storage, "t", "2026-11-09", "2026-11-06", MONDAYS).await;
    let outside = repeating(&storage, "outside", "2026-11-30", MONDAYS).await;
    let both = format!("{task} {outside}");
    let trip = form("Trip", "2026-11-09", "2026-11-15", &tag, "");
    let ev = event(&storage, &trip).await;
    assert_eq!(due(&storage, &task).await, "2026-11-09", "not paused");
    let first = || Some("2026-11-09".to_owned());
    for (start, end, pauses, want) in [
        ("2026-11-09", "2026-11-15", both.as_str(), "2026-11-16"),
        ("2026-11-09", "2026-11-16", &both, "2026-11-23"),
        ("2026-11-01", "2026-11-29", &both, "2026-11-30"),
        ("2026-11-09", "2026-11-22", &both, "2026-11-23"),
        ("2026-11-10", "2026-11-22", &both, "2026-11-09"),
        ("2026-11-08", "2026-11-09", &both, "2026-11-16"),
        ("2026-11-08", "2026-11-09", &outside, "2026-11-09"),
    ] {
        let change = EventForm {
            start,
            end,
            pauses,
            ..trip
        };
        save(&storage, &ev, &change).await;
        assert_eq!(due(&storage, &task).await, want, "{start} {end}");
        let memory = remembered(&storage, &task).await;
        assert_eq!(
            memory.map(|m| m.0),
            first().filter(|f| f != want),
            "{start} {end}"
        );
        assert_eq!(due(&storage, &outside).await, "2026-11-30");
    }
    assert_eq!(dates(&storage, &task).await.1, "2026-11-06");
}

/// What the owner can do with a task that the event moved to 11-16, so that its date is
/// his own.
#[derive(Debug, Clone, Copy)]
enum Own {
    /// Another due date.
    Date,
    /// Another due date and then the moved one again.
    DateAndBack,
    /// Another rule, same date.
    Rule,
    /// No rule.
    NoRule,
    /// Delayed (TK011).
    Delay,
    /// Checked, which moves it on.
    Check,
    /// Checked for good: its last day has passed.
    Complete,
}

/// EV003-A2: a task whose date or rule the owner changed, a delayed, a checked and a
/// completed task stay where they are, whatever happens to the event.
#[tokio::test]
async fn what_the_owner_changed_stays() {
    let storage = Storage::in_memory();
    let tag = used_tag(&storage).await;
    let mut k = 0;
    for own in [
        Own::Date,
        Own::DateAndBack,
        Own::Rule,
        Own::NoRule,
        Own::Delay,
        Own::Check,
        Own::Complete,
    ] {
        for end in ENDS {
            k += 1;
            let recur = match own {
                Own::Complete => RecurFields {
                    until: "2026-11-10",
                    ..MONDAYS
                },
                _ => MONDAYS,
            };
            let task = repeating(&storage, "t", "2026-11-09", recur).await;
            let name = format!("Trip {k}");
            let trip = form(&name, "2026-11-09", "2026-11-15", &tag, &task);
            let ev = event(&storage, &trip).await;
            assert_eq!(due(&storage, &task).await, "2026-11-16");
            let set = async |due: &str, recur: &RecurFields<'_>| {
                update_dates(&storage, &task, due, "", recur, "")
                    .await
                    .unwrap();
            };
            match own {
                Own::Date => set("2026-11-18", &MONDAYS).await,
                Own::DateAndBack => {
                    set("2026-11-18", &MONDAYS).await;
                    set("2026-11-16", &MONDAYS).await;
                }
                Own::Rule => set("2026-11-16", &AFTER_3_DAYS).await,
                Own::NoRule => set("2026-11-16", &RecurFields::default()).await,
                Own::Delay => {
                    delay_task(&storage, &task, "2026-11-20", "UTC", Some(NOW))
                        .await
                        .unwrap();
                }
                Own::Check | Own::Complete => check(&storage, &task, true, Some(NOW)).await,
            }
            let before = dates(&storage, &task).await;
            // The dialog leaves out a task that is done or does not repeat.
            let finished = matches!(own, Own::NoRule | Own::Complete);
            let saved = EventForm {
                pauses: if finished { "" } else { &task },
                ..trip
            };
            end.apply(&storage, &ev, &saved, Some(NOW)).await;
            assert_eq!(dates(&storage, &task).await, before, "{own:?} {end:?}");
            let done = completed_of(&storage, &task).await.is_some();
            assert_eq!(done, matches!(own, Own::Complete), "{own:?} {end:?}");
            remove_rows(&storage, |book| &mut book.events, |_| true).await;
        }
    }
}

/// EV003-A2: a date the owner chose is never lost: an event that then covers it moves
/// the task out, and it comes back to the owner's date, not to an older one. Changing
/// only the reminder or the last day does not count as another date.
#[tokio::test]
async fn the_owners_date_is_the_one_that_comes_back() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let delayed = repeating(&storage, "delayed", "2026-11-09", MONDAYS).await;
    let reminded = repeating(&storage, "reminded", "2026-11-09", MONDAYS).await;
    let both = format!("{delayed} {reminded}");
    let trip = form("Trip", "2026-11-09", "2026-11-15", &tag, &both);
    let ev = event(&storage, &trip).await;
    delay_task(&storage, &delayed, "2026-11-20", "UTC", Some(NOW))
        .await
        .unwrap();
    let until = RecurFields {
        until: "2027-06-30",
        ..MONDAYS
    };
    update_dates(&storage, &reminded, "2026-11-16", "", &until, "08:00")
        .await
        .unwrap();
    let longer = EventForm {
        end: "2026-11-22",
        ..trip
    };
    save(&storage, &ev, &longer).await;
    for task in [&delayed, &reminded] {
        assert_eq!(due(&storage, task).await, "2026-11-23");
    }
    delete_event_at(&storage, &ev, Some(NOW)).await.unwrap();
    assert_eq!(due(&storage, &delayed).await, "2026-11-20");
    assert_eq!(due(&storage, &reminded).await, "2026-11-09");
}

/// EV001, EV003: creating or renaming an event leaves a task alone that the owner put
/// inside the period of another event, or of this one.
#[tokio::test]
async fn a_date_put_inside_a_period_stays() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let task = repeating(&storage, "t", "2026-11-09", MONDAYS).await;
    let trip = form("Trip", "2026-11-09", "2026-11-15", &tag, &task);
    let ev = event(&storage, &trip).await;
    update_dates(&storage, &task, "2026-11-11", "", &MONDAYS, "")
        .await
        .unwrap();
    event(
        &storage,
        &form("Elsewhere", "2026-12-01", "2026-12-05", &tag, &task),
    )
    .await;
    let renamed = EventForm {
        name: "Renamed",
        ..trip
    };
    save(&storage, &ev, &renamed).await;
    assert_eq!(due(&storage, &task).await, "2026-11-11");
}

/// EV003: a task the owner put inside event B stays there when event A, which pauses it
/// too, is shortened, moved, stops pausing it or is deleted, also through deleting its
/// only tag (TA004), and also after A had moved it. Only A's new period moves it out.
#[tokio::test]
async fn a_date_put_inside_another_event_stays() {
    let storage = Storage::in_memory();
    let tag = used_tag(&storage).await;
    for (i, end) in ENDS.into_iter().map(Some).chain([None]).enumerate() {
        let only = insert_tag(&storage, &format!("only{i}")).await;
        let task = starting(&storage, "t", "2026-11-09", "2026-11-07", MONDAYS).await;
        let b = form("B", "2026-11-23", "2026-11-29", &tag, &task);
        event(&storage, &b).await;
        let a = form("A", "2026-11-09", "2026-11-15", &only, &task);
        let ev = event(&storage, &a).await;
        assert_eq!(due(&storage, &task).await, "2026-11-16", "moved by A");
        update_dates(&storage, &task, "2026-11-25", "2026-11-24", &MONDAYS, "")
            .await
            .unwrap();
        match end {
            Some(end) => end.apply(&storage, &ev, &a, Some(NOW)).await,
            None => {
                delete_tag(&storage, &only, &ev).await.unwrap();
                assert_eq!(code(&get_event(&storage, &ev).await), "view_gone");
            }
        }
        let want = ("2026-11-25".to_owned(), "2026-11-24".to_owned());
        assert_eq!(dates(&storage, &task).await, want, "{end:?}");
        assert_eq!(remembered(&storage, &task).await, None, "{end:?}");
        if matches!(end, Some(End::Shortened)) {
            let longer = EventForm {
                end: "2026-11-25",
                ..a
            };
            save(&storage, &ev, &longer).await;
            assert_eq!(due(&storage, &task).await, "2026-11-30", "past A and B");
        }
        remove_rows(&storage, |book| &mut book.events, |_| true).await;
    }
}

/// EV003, TK007: a moved task that is deleted and brought back still goes back when the
/// event is deleted afterwards.
#[tokio::test]
async fn undoing_a_deletion_keeps_the_remembered_date() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let task = starting(&storage, "t", "2026-11-09", "2026-11-08", MONDAYS).await;
    let trip = form("Trip", "2026-11-09", "2026-11-15", &tag, &task);
    let ev = event(&storage, &trip).await;
    let before = remembered(&storage, &task).await;
    assert!(before.is_some());
    let token = delete_task(&storage, &task).await.unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(remembered(&storage, &task).await, before);
    delete_event_at(&storage, &ev, Some(NOW)).await.unwrap();
    assert_eq!(
        dates(&storage, &task).await,
        ("2026-11-09".into(), "2026-11-08".into())
    );
}

/// EV003 with a last day (TK001): a task moved past its last day comes back before it
/// and repeats as before; a task that a check completed, because the event skipped its
/// last dates, stays completed.
#[tokio::test]
async fn the_last_day_does_not_stop_a_task_from_going_back() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let until = |until| RecurFields { until, ..MONDAYS };
    let moved = repeating(&storage, "moved", "2026-11-09", until("2026-11-16")).await;
    let ended = repeating(&storage, "ended", "2026-11-02", until("2026-11-16")).await;
    let both = format!("{moved} {ended}");
    let ev = event(
        &storage,
        &form("Trip", "2026-11-09", "2026-11-22", &tag, &both),
    )
    .await;
    assert_eq!(due(&storage, &moved).await, "2026-11-23");
    check(&storage, &ended, true, Some(NOW)).await;
    assert!(completed_of(&storage, &ended).await.is_some());
    delete_event_at(&storage, &ev, Some(NOW)).await.unwrap();
    assert_eq!(due(&storage, &moved).await, "2026-11-09");
    check(&storage, &moved, true, Some(NOW)).await;
    assert_eq!(due(&storage, &moved).await, "2026-11-16");
    assert!(completed_of(&storage, &moved).await.is_none());
    assert_eq!(due(&storage, &ended).await, "2026-11-02");
    assert!(completed_of(&storage, &ended).await.is_some());
}

/// EV003, TK009: only the repeating parent moves out and back; its subtasks, open or
/// done, keep their dates and state.
#[tokio::test]
async fn subtasks_do_not_move_with_their_parent() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let parent = repeating(&storage, "parent", "2026-11-09", MONDAYS).await;
    for title in ["open", "done"] {
        app::create_subtask(&storage, &parent, title, Some(NOW))
            .await
            .unwrap();
    }
    let made: Vec<_> = tasks(&storage).await;
    let ids = made.into_iter().filter(|(_, task)| task.parent.is_some());
    let ids: Vec<String> = ids.map(|(id, _)| id).collect();
    for id in &ids {
        edit_task(&storage, id, |task| {
            task.due = Some(day("2026-11-09"));
            task.completed_at = (task.title == "done").then_some(NOW);
        })
        .await;
    }
    let subs = || async {
        let all = tasks(&storage).await.into_iter();
        all.filter(|(id, _)| ids.contains(id)).collect::<Vec<_>>()
    };
    let before = subs().await;
    let ev = event(
        &storage,
        &form("Trip", "2026-11-09", "2026-11-15", &tag, &parent),
    )
    .await;
    assert_eq!(due(&storage, &parent).await, "2026-11-16");
    assert_eq!(subs().await, before);
    delete_event_at(&storage, &ev, Some(NOW)).await.unwrap();
    assert_eq!(due(&storage, &parent).await, "2026-11-09");
    assert_eq!(subs().await, before);
}

/// EV003: a task with no date after the event (past 2100-12-31) stays as it is,
/// and the edit still works, also for the other tasks.
#[tokio::test]
async fn without_a_date_after_the_event_a_task_stays() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let stuck = repeating(&storage, "stuck", "2100-12-20", MONDAYS).await;
    let other = repeating(&storage, "other", "2100-01-04", MONDAYS).await;
    let both = format!("{stuck} {other}");
    let trip = form("Trip", "2100-12-19", "2100-12-21", &tag, &both);
    let ev = event(&storage, &trip).await;
    assert_eq!(due(&storage, &stuck).await, "2100-12-27");
    let change = EventForm {
        start: "2100-12-01",
        end: "2100-12-31",
        ..trip
    };
    save(&storage, &ev, &change).await;
    assert_eq!(
        due(&storage, &stuck).await,
        "2100-12-27",
        "no date to go to"
    );
    assert_eq!(due(&storage, &other).await, "2100-01-04");
    delete_event_at(&storage, &ev, Some(NOW)).await.unwrap();
    assert_eq!(due(&storage, &stuck).await, "2100-12-20");
}

// ---- at the same time ----------------------------------------------------------

/// Two versions of one event that differ in name, end, tags and the second pause.
fn versions<'a>(a: &'a str, b: &'a str, one: &'a str, two: &'a str) -> [EventForm<'a>; 2] {
    [
        form("Version A", "2026-11-09", "2026-11-15", a, one),
        form("Version B", "2026-11-09", "2026-11-22", b, two),
    ]
}

/// Whether `got` is `form` in every field.
fn is_version(got: &EventDetail, form: &EventForm<'_>) -> bool {
    let sorted = |text: &str| {
        let mut list: Vec<String> = text.split(' ').map(str::to_owned).collect();
        list.sort();
        list
    };
    (&*got.name, &*got.start_date, &*got.end_date) == (form.name, form.start, form.end)
        && sorted(&tags_of(got)) == sorted(form.tags)
        && sorted(&got.pauses.join(" ")) == sorted(form.pauses)
}

/// EV003-A2: simultaneous saves all succeed and leave one of the two versions,
/// complete, and the dates of the tasks fit it. Reading meanwhile never gives a mix.
#[tokio::test]
async fn simultaneous_saves_leave_one_complete_version() {
    let storage = Storage::in_memory();
    let row = add(&storage, "row", None, None).await;
    for name in ["a", "b"] {
        add_task_tag(&storage, &row, name, None).await.unwrap();
    }
    let (a, b) = (
        tag_handle(&storage, "a").await,
        tag_handle(&storage, "b").await,
    );
    let always = repeating(&storage, "always", "2026-11-09", MONDAYS).await;
    let only_b = repeating(&storage, "only b", "2026-11-09", MONDAYS).await;
    let both = format!("{always} {only_b}");
    let ev = event(&storage, &versions(&a, &b, &always, &both)[0]).await;
    for round in 0..8 {
        bounded(async {
            let mut joins = Vec::new();
            for i in 0..10 {
                let storage = storage.clone();
                let (ev, a, b) = (ev.clone(), a.clone(), b.clone());
                let (always, both) = (always.clone(), both.clone());
                joins.push(tokio::spawn(async move {
                    let forms = versions(&a, &b, &always, &both);
                    if i % 3 == 2 {
                        let got = get_event(&storage, &ev).await.unwrap();
                        assert!(forms.iter().any(|f| is_version(&got, f)), "mixed {got:?}");
                    } else {
                        let r = update_event(&storage, &ev, &forms[i % 2], Some(NOW)).await;
                        assert_eq!(code(&r), "ok");
                    }
                }));
            }
            for join in joins {
                join.await.unwrap();
            }
        })
        .await;
        let got = get_event(&storage, &ev).await.unwrap();
        let forms = versions(&a, &b, &always, &both);
        let version = forms.iter().position(|f| is_version(&got, f));
        let want = match version {
            Some(0) => ("2026-11-16", "2026-11-09"),
            Some(_) => ("2026-11-23", "2026-11-23"),
            None => panic!("{round}: mixed {got:?}"),
        };
        let dues = (due(&storage, &always).await, due(&storage, &only_b).await);
        assert_eq!((&*dues.0, &*dues.1), want, "round {round}");
    }
}

/// EV003-A2: a check at the same time as a save or a deletion counts once, on the date
/// that was shown, or not at all; the result is that of one order or the other.
#[tokio::test]
async fn a_check_during_a_save_or_deletion_is_not_mixed() {
    let storage = Storage::in_memory();
    let tag = used_tag(&storage).await;
    for round in 0..20 {
        let task = repeating(&storage, "t", "2026-11-09", MONDAYS).await;
        let name = format!("Trip {round}");
        let trip = form(&name, "2026-11-09", "2026-11-15", &tag, &task);
        let ev = event(&storage, &trip).await;
        let unpaused = EventForm { pauses: "", ..trip };
        bounded(async {
            let check = set_completed(&storage, &task, true, "2026-11-16", "UTC", Some(NOW));
            if round % 2 == 0 {
                let (c, r) = tokio::join!(check, delete_event_at(&storage, &ev, Some(NOW)));
                assert_eq!((code(&c), code(&r)), ("ok".into(), "ok".into()));
            } else {
                let save = update_event(&storage, &ev, &unpaused, Some(NOW));
                let (c, r) = tokio::join!(check, save);
                assert_eq!((code(&c), code(&r)), ("ok".into(), "ok".into()));
            }
        })
        .await;
        // Checked first: moved on to 11-23. Released first: 11-09, the check is stale.
        let got = due(&storage, &task).await;
        assert!(["2026-11-23", "2026-11-09"].contains(&&*got), "{got}");
        remove_rows(&storage, |book| &mut book.events, |_| true).await;
    }
}

/// EV003-A2, A4: two events renamed to one name at the same time: one gets it, the
/// other is `view_name_taken` (no server error) and keeps its old version.
#[tokio::test]
async fn simultaneous_renames_to_one_name_have_one_winner() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    let named = |name| form(name, "2026-12-01", "2026-12-05", &tag, "");
    let one = event(&storage, &named("one")).await;
    let two = event(&storage, &named("two")).await;
    let (x, y) = (named("Same"), named("SAME"));
    let (r1, r2) = bounded(async {
        tokio::join!(
            update_event(&storage, &one, &x, Some(NOW)),
            update_event(&storage, &two, &y, Some(NOW))
        )
    })
    .await;
    let mut codes = [code(&r1), code(&r2)];
    codes.sort();
    assert_eq!(codes, ["ok", "view_name_taken"]);
    let (loser, name) = if r1.is_err() {
        (&one, "one")
    } else {
        (&two, "two")
    };
    assert_eq!(get_event(&storage, loser).await.unwrap().name, name);
}
