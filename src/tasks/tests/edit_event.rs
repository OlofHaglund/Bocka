//! Database tests for editing an event (EV003) and for repeating tasks that go back when
//! an event no longer pauses them, against `event_store::{get_event, update_event,
//! delete_event_at}`, `service::set_completed` and `tag_edit::delete_tag`. Expected
//! values are the validation checks and abuse cases of `user-stories/EV003-Edit-Event.md`
//! and `design/events.md` "Pausing" and "Editing an event". HTTP checks are in
//! `http/edit_event.rs`, the pure date rule in `recurrence_unit.rs`, the backup in
//! `backup/tests/edit_event.rs`. "Now" is [`NOW`] (Sunday 2026-11-08 12:00 UTC); the
//! Mondays after it are 11-09, 16, 23 and 30.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, add, bounded, completed_of, handle_of, insert_tag, link, names_on, tag_handle,
    tag_names,
    views::{code, seed_views},
};
use crate::tasks::{
    api::EventDetail,
    custom_views::ViewForm,
    delay::delay_task,
    delete::{delete_task, undo_delete_task},
    edit::update_dates,
    event_store::{create_event, delete_event_at, get_event, update_event},
    events::EventForm,
    list::list,
    pin_store,
    recurrence::RecurFields,
    service::{NewTask, create, set_completed},
    subtask_store,
    tag_edit::delete_tag,
    tag_store::{add_task_tag, remove_task_tag},
    template_store::save_event_as_template,
    view_store::create_view,
    views::View,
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
pub(super) async fn stored(pool: &PgPool) -> String {
    sqlx::query_scalar(
        "SELECT concat_ws(E'\\n',
                (SELECT string_agg(to_jsonb(e)::text, E'\\n' ORDER BY e.id) FROM events e),
                (SELECT string_agg(to_jsonb(l)::text, E'\\n' ORDER BY l.event_id, l.tag_id)
                   FROM event_tags l),
                (SELECT string_agg(to_jsonb(p)::text, E'\\n' ORDER BY p.event_id, p.task_id)
                   FROM event_pauses p),
                (SELECT string_agg(to_jsonb(f)::text, E'\\n' ORDER BY f.event_id, f.task_id)
                   FROM event_task_phases f),
                (SELECT string_agg(to_jsonb(g)::text, E'\\n' ORDER BY g.id) FROM tags g),
                (SELECT string_agg(to_jsonb(v)::text, E'\\n' ORDER BY v.id) FROM views v),
                (SELECT string_agg(to_jsonb(t)::text, E'\\n' ORDER BY t.id) FROM tasks t),
                (SELECT string_agg(to_jsonb(r)::text, E'\\n' ORDER BY r.task_id)
                   FROM task_recurrence r))",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Noon UTC of a day of November 2026 (31 is 12-01).
fn on(day: i64) -> Option<i64> {
    Some(NOW + (day - 8) * 86_400)
}

/// A repeating task; returns its handle.
async fn repeating(pool: &PgPool, title: &str, due: &str, recur: RecurFields<'_>) -> String {
    starting(pool, title, due, "", recur).await
}

/// A repeating task with a start date; returns its handle.
async fn starting(
    pool: &PgPool,
    title: &str,
    due: &str,
    start: &str,
    recur: RecurFields<'_>,
) -> String {
    let existing = super::count(pool).await;
    let new = NewTask {
        title,
        due,
        start,
        recur,
        ..Default::default()
    };
    let clock = Some(NOW - 1_000_000 + 61 * existing);
    let id = create(pool, &new, clock).await.unwrap();
    handle_of(pool, id).await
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
async fn used_tag(pool: &PgPool) -> String {
    let (_, row) = add(pool, "row", None, None).await;
    add_task_tag(pool, &row, "T", None).await.unwrap();
    tag_handle(pool, "T").await
}

/// Creates the event of `form` with a clock that never trips the creation rate.
async fn event(pool: &PgPool, form: &EventForm<'_>) -> String {
    let existing: i64 =
        sqlx::query_scalar("SELECT (SELECT count(*) FROM views) + (SELECT count(*) FROM events)")
            .fetch_one(pool)
            .await
            .unwrap();
    create_event(pool, form, Some(NOW - 100_000 + 61 * existing))
        .await
        .unwrap()
        .id
}

/// Saves `form` over the event at [`NOW`]; it must succeed.
async fn save(pool: &PgPool, event: &str, form: &EventForm<'_>) {
    update_event(pool, event, form, Some(NOW)).await.unwrap();
}

/// The due date of a task.
async fn due(pool: &PgPool, handle: &str) -> String {
    dates(pool, handle).await.0
}

/// Due and start date of a task (an empty text: none).
async fn dates(pool: &PgPool, handle: &str) -> (String, String) {
    sqlx::query_as(
        "SELECT COALESCE(due_date::text, ''), COALESCE(start_date::text, '')
           FROM tasks WHERE public_id = $1::uuid",
    )
    .bind(handle)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The remembered dates of a task: without pauses, and moved to.
async fn remembered(pool: &PgPool, handle: &str) -> Option<(String, String)> {
    let row: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT r.unpaused_due_date::text, r.moved_due_date::text
           FROM task_recurrence r JOIN tasks t ON t.id = r.task_id
          WHERE t.public_id = $1::uuid",
    )
    .bind(handle)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(row.0.is_some(), row.1.is_some(), "both or neither");
    row.0.zip(row.1)
}

/// Checks (or unchecks) a task at `now`, shown with its stored due date.
async fn check(pool: &PgPool, handle: &str, checked: bool, now: Option<i64>) {
    let shown = due(pool, handle).await;
    set_completed(pool, handle, checked, &shown, "UTC", now)
        .await
        .unwrap();
}

/// The handles of an event's tags as `update_event` takes them.
fn tags_of(event: &EventDetail) -> String {
    let ids: Vec<&str> = event.tags.iter().map(|t| t.id.as_str()).collect();
    ids.join(" ")
}

/// Asserts that `get_event` returns the values of `form`, its tags being `tags`.
async fn assert_reads(pool: &PgPool, handle: &str, form: &EventForm<'_>, tags: &[&str]) {
    let got = get_event(pool, handle).await.unwrap();
    assert_eq!(got.id, handle);
    assert_eq!(
        (&*got.name, &*got.start_date, &*got.end_date),
        (form.name, form.start, form.end)
    );
    let names: Vec<&str> = got.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, tags);
    for tag in &got.tags {
        assert_eq!(tag.id, tag_handle(pool, &tag.name).await);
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
#[sqlx::test]
async fn saving_what_was_read_changes_nothing(pool: PgPool) {
    let (_, work) = insert_tag(&pool, "Work").await;
    let (_, home) = insert_tag(&pool, "home").await;
    let both = format!("{work} {home}");
    let moved = starting(&pool, "moved", "2026-11-09", "2026-11-07", MONDAYS).await;
    let later = repeating(&pool, "later", "2026-11-30", MONDAYS).await;
    let own = repeating(&pool, "put inside", "2026-11-20", AFTER_3_DAYS).await;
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
        events.push(event(&pool, form).await);
    }
    // Inside the first event's period by the owner's choice.
    update_dates(&pool, &own, "2026-11-12", "", &AFTER_3_DAYS, "")
        .await
        .unwrap();
    let before = stored(&pool).await;
    for ((form, tags), handle) in cases.iter().zip(&events) {
        assert_reads(&pool, handle, form, tags).await;
        let read = get_event(&pool, handle).await.unwrap();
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
            let link = update_event(&pool, handle, &same, now).await.unwrap();
            assert_eq!((&link.id, &link.name), (handle, &read.name));
            assert_eq!(
                (&link.start_date, &link.end_date, link.paused as usize),
                (&read.start_date, &read.end_date, read.pauses.len())
            );
            assert_eq!(stored(&pool).await, before, "{}", form.name);
        }
    }
}

/// EV003: name, dates, tags and pauses can each be changed; the handle, pin, creation
/// time, phases and place in the pane stay. A task that is not paused keeps its date,
/// and other events do not change.
#[sqlx::test]
async fn each_field_can_be_changed_and_the_rest_stays(pool: PgPool) {
    let (a_id, a) = insert_tag(&pool, "A").await;
    let (_, b) = insert_tag(&pool, "B").await;
    let (plain_id, plain) = add(&pool, "plain", Some("2026-11-10"), Some("2026-11-09")).await;
    link(&pool, plain_id, a_id).await;
    let p = repeating(&pool, "p", "2027-03-01", MONDAYS).await;
    let q = repeating(&pool, "q", "2027-03-01", MONDAYS).await;
    let unpaused = repeating(&pool, "unpaused", "2026-11-09", MONDAYS).await;
    let first = form("First", "2026-11-09", "2026-11-15", &a, &p);
    let full = form("Edited", "2026-11-09", "2026-11-15", &a, &p);
    let last = form("Last", "2026-11-09", "2026-11-15", &b, &q);
    let first_id = event(&pool, &first).await;
    let edited = event(&pool, &full).await;
    let last_id = event(&pool, &last).await;
    for e in [&edited, &first_id] {
        pin_store::set_pinned(&pool, &View::Event(e.clone()), true)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO event_task_phases (event_id, task_id, phase)
         SELECT e.id, t.id, 'during' FROM events e, tasks t WHERE t.public_id = $1::uuid",
    )
    .bind(&plain)
    .execute(&pool)
    .await
    .unwrap();
    let kept = || async {
        let row: (i64, String, String) = sqlx::query_as(
            "SELECT id, created_at::text, pinned_at::text FROM events WHERE public_id = $1::uuid",
        )
        .bind(&edited)
        .fetch_one(&pool)
        .await
        .unwrap();
        let phases: String = sqlx::query_scalar(
            "SELECT string_agg(to_jsonb(p)::text, ',' ORDER BY event_id) FROM event_task_phases p",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let tasks: String = sqlx::query_scalar(
            "SELECT string_agg(to_jsonb(t)::text, ',' ORDER BY id) FROM tasks t
              WHERE public_id IN ($1::uuid, $2::uuid)",
        )
        .bind(&plain)
        .bind(&unpaused)
        .fetch_one(&pool)
        .await
        .unwrap();
        (row, phases, tasks)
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
        let link = update_event(&pool, &edited, form, Some(NOW)).await.unwrap();
        assert_eq!(link.paused as usize, form.pauses.split_whitespace().count());
        assert_reads(&pool, &edited, form, tags).await;
        assert_eq!(kept().await, before, "step {i}");
        let l = list(&pool, View::Event(edited.clone()), "UTC", Some(NOW))
            .await
            .unwrap();
        assert_eq!(l.event.as_ref(), Some(&link), "step {i}");
        let pane: Vec<&str> = l.events.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(pane, ["First", form.name, "Last"], "step {i}");
        assert_eq!(l.pinned.len(), 2, "step {i}");
        assert_reads(&pool, &first_id, &first, &["A"]).await;
        assert_reads(&pool, &last_id, &last, &["B"]).await;
    }
}

/// EV003: the event may keep its name, also in another case; the name of another event
/// or of a view, in any case, is `view_name_taken` and changes nothing. A name given up
/// by a rename can be used again.
#[sqlx::test]
async fn only_names_of_others_are_taken(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let named = |name| form(name, "2026-12-01", "2026-12-05", &tag, "");
    let mine = event(&pool, &named("Mine")).await;
    event(&pool, &named("Other")).await;
    let view = |name| ViewForm {
        due_from: "2026-11-01",
        ..super::views::base(name)
    };
    create_view(&pool, &view("A view"), Some(NOW))
        .await
        .unwrap();
    for name in ["Mine", "MINE", "  mine  "] {
        let r = update_event(&pool, &mine, &named(name), Some(NOW)).await;
        assert_eq!(r.unwrap().name, name.trim());
        assert_eq!(get_event(&pool, &mine).await.unwrap().name, name.trim());
    }
    let before = stored(&pool).await;
    for name in ["Other", "other", " OTHER ", "A view", "a VIEW"] {
        let change = EventForm {
            end: "2026-12-31",
            ..named(name)
        };
        let r = update_event(&pool, &mine, &change, Some(NOW)).await;
        assert_eq!(code(&r), "view_name_taken", "{name}");
        assert_eq!(stored(&pool).await, before, "{name}");
    }
    save(&pool, &mine, &named("New name")).await;
    let r = create_view(&pool, &view("NEW NAME"), Some(NOW + 100)).await;
    assert_eq!(code(&r), "view_name_taken");
    event(&pool, &named("Mine")).await;
}

/// EV003-A4: whatever `create_event` refuses, `update_event` refuses with the same
/// code, and nothing changes: no event, tag or task.
#[sqlx::test]
async fn every_rule_of_creating_holds_for_an_edit(pool: PgPool) {
    let (_, t) = insert_tag(&pool, "T").await;
    let p = repeating(&pool, "p", "2026-11-09", MONDAYS).await;
    let (_, plain) = add(&pool, "plain", None, None).await;
    let once = RecurFields {
        until: "2026-11-09",
        ..MONDAYS
    };
    let ended = repeating(&pool, "ended", "2026-11-09", once).await;
    check(&pool, &ended, true, Some(NOW)).await;
    let ok = form("Kept", "2026-11-09", "2026-11-15", &t, &p);
    let kept = event(&pool, &ok).await;
    let view = create_view(
        &pool,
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
    let (eleven, fifty_one) = (many(11), many(51));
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
        (fifty_one.as_str(), "event_pauses"),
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
    let before = stored(&pool).await;
    for (form, want) in &cases {
        let what = format!("{form:.200?}");
        let created = create_event(&pool, form, Some(NOW + 1000)).await;
        let changed = update_event(&pool, &kept, form, Some(NOW)).await;
        assert_eq!(code(&created), *want, "{what}");
        assert_eq!(code(&changed), *want, "{what}");
        assert_eq!(stored(&pool).await, before, "{what}");
    }
}

/// EV003: the limits on creating do not apply: an event can be edited when there are 20
/// views and events, many times within a minute, and after the creation rate was used
/// up. Editing does not use up the creation rate either.
#[sqlx::test]
async fn editing_is_not_limited_like_creating(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let old = create_event(&pool, &dated(&tag, "old"), Some(NOW - 3600))
        .await
        .unwrap()
        .id;
    for i in 0..10 {
        let name = format!("edit {i}");
        update_event(&pool, &old, &dated(&tag, &name), None)
            .await
            .unwrap();
    }
    for i in 0..5 {
        let name = format!("new {i}");
        let r = create_event(&pool, &dated(&tag, &name), None).await;
        assert_eq!(code(&r), "ok", "{i}");
    }
    let r = create_event(&pool, &dated(&tag, "sixth"), None).await;
    assert_eq!(code(&r), "view_rate");
    update_event(&pool, &old, &dated(&tag, "rate used up"), None)
        .await
        .unwrap();
    seed_views(&pool, 14).await;
    let later = Some(
        sqlx::query_scalar("SELECT extract(epoch FROM now())::bigint + 1000")
            .fetch_one(&pool)
            .await
            .unwrap(),
    );
    let r = create_event(&pool, &dated(&tag, "21st"), later).await;
    assert_eq!(code(&r), "view_limit");
    update_event(&pool, &old, &dated(&tag, "at the limit"), None)
        .await
        .unwrap();
    assert_eq!(get_event(&pool, &old).await.unwrap().name, "at the limit");
}

/// EV003: a pause of a task that is completed or no longer repeats is not in the dialog
/// and survives an edit, so it works again when the task does.
#[sqlx::test]
async fn pauses_of_finished_tasks_survive(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let once = RecurFields {
        until: "2026-11-09",
        ..MONDAYS
    };
    let done = repeating(&pool, "done", "2026-11-09", once).await;
    let plain = repeating(&pool, "plain", "2026-11-09", MONDAYS).await;
    let active = repeating(&pool, "active", "2026-11-09", MONDAYS).await;
    let all = format!("{done} {plain} {active}");
    let trip = form("Trip", "2026-11-16", "2026-11-22", &tag, &all);
    let ev = event(&pool, &trip).await;
    check(&pool, &done, true, Some(NOW)).await;
    assert!(completed_of(&pool, &done).await.is_some());
    update_dates(&pool, &plain, "2026-11-09", "", &RecurFields::default(), "")
        .await
        .unwrap();
    assert_eq!(get_event(&pool, &ev).await.unwrap().pauses, [active]);

    let edited = EventForm {
        name: "Edited",
        end: "2026-11-23",
        pauses: "",
        ..trip
    };
    save(&pool, &ev, &edited).await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM event_pauses")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 2, "only the active one was taken off");
    check(&pool, &done, false, Some(NOW)).await;
    update_dates(&pool, &plain, "2026-11-09", "", &MONDAYS, "")
        .await
        .unwrap();
    let mut pauses = get_event(&pool, &ev).await.unwrap().pauses;
    pauses.sort();
    let mut want = [done, plain.clone()];
    want.sort();
    assert_eq!(pauses, want);
    check(&pool, &plain, true, Some(NOW)).await;
    assert_eq!(due(&pool, &plain).await, "2026-11-30", "still skipped");
}

/// An event pauses at most 50 tasks (`design/events.md`), also through an edit made
/// while one of them was completed.
#[sqlx::test]
async fn an_edit_never_leaves_more_than_fifty_active_pauses(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let once = RecurFields {
        until: "2026-11-09",
        ..MONDAYS
    };
    let mut tasks = Vec::new();
    for i in 0..51 {
        tasks.push(repeating(&pool, &format!("t{i}"), "2026-11-09", once).await);
    }
    let (first, others) = (tasks[..50].join(" "), tasks[1..].join(" "));
    let trip = form("Trip", "2027-01-01", "2027-01-05", &tag, &first);
    let ev = event(&pool, &trip).await;
    check(&pool, &tasks[0], true, Some(NOW)).await;
    let change = EventForm {
        pauses: &others,
        ..trip
    };
    save(&pool, &ev, &change).await;
    check(&pool, &tasks[0], false, Some(NOW)).await;
    // What the dialog reads must be possible to save again.
    let read = get_event(&pool, &ev).await.unwrap();
    let pauses = read.pauses.join(" ");
    let same = EventForm {
        pauses: &pauses,
        ..trip
    };
    let r = update_event(&pool, &ev, &same, Some(NOW)).await;
    assert_eq!(code(&r), "ok", "{} pauses", read.pauses.len());
}

/// EV003: a tag that only this event used is deleted when removed; one that a task, a
/// view, another event or an event template uses stays, and so does one the event
/// keeps. A refused save deletes no tag.
#[sqlx::test]
async fn only_tags_nothing_else_uses_are_deleted(pool: PgPool) {
    let (_, row) = add(&pool, "row", None, None).await;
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
        add_task_tag(&pool, &row, name, None).await.unwrap();
    }
    let h = |name: &'static str| tag_handle(&pool, name);
    event(&pool, &dated(&h("by-event").await, "Other")).await;
    let source = event(&pool, &dated(&h("by-template").await, "Source")).await;
    save_event_as_template(&pool, &source, None).await.unwrap();
    delete_event_at(&pool, &source, None).await.unwrap();
    let by_view = h("by-view").await;
    let view = ViewForm {
        tags: &by_view,
        ..super::views::base("v")
    };
    create_view(&pool, &view, Some(NOW)).await.unwrap();
    let mut all = Vec::new();
    for name in names {
        all.push(h(name).await);
    }
    let all = all.join(" ");
    let edited = event(&pool, &dated(&all, "Edited")).await;
    for name in names.iter().filter(|n| **n != "by-task") {
        let tag = tag_handle(&pool, name).await;
        remove_task_tag(&pool, &row, &tag).await.unwrap();
    }
    assert_eq!(tag_names(&pool).await.len(), 8, "with the main tag");

    let kept = h("kept").await;
    let before = stored(&pool).await;
    let r = update_event(&pool, &edited, &dated(&kept, "other"), Some(NOW)).await;
    assert_eq!(code(&r), "view_name_taken");
    assert_eq!(stored(&pool).await, before);

    let form = dated(&kept, "Edited");
    save(&pool, &edited, &form).await;
    assert_reads(&pool, &edited, &form, &["kept"]).await;
    assert_eq!(
        tag_names(&pool).await,
        ["by-event", "by-task", "by-template", "by-view", "kept"]
    );
    assert_eq!(names_on(&pool, &row).await, ["by-task"]);
}

/// EV003-A4: only an event can be read or changed: the handle of a view, tag or task, a
/// deleted event and unknown or malformed values are `view_gone` for both functions,
/// and nothing is written.
#[sqlx::test]
async fn anything_but_an_event_is_gone(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let task = repeating(&pool, "p", "2026-11-09", MONDAYS).await;
    let trip = form("Trip", "2026-11-09", "2026-11-15", &tag, &task);
    let ev = event(&pool, &trip).await;
    let deleted = event(
        &pool,
        &EventForm {
            name: "deleted",
            ..trip
        },
    )
    .await;
    delete_event_at(&pool, &deleted, Some(NOW)).await.unwrap();
    let view = ViewForm {
        tags: &tag,
        ..super::views::base("v")
    };
    let view = create_view(&pool, &view, Some(NOW)).await.unwrap().id;
    let id: i64 = sqlx::query_scalar("SELECT id FROM events")
        .fetch_one(&pool)
        .await
        .unwrap();
    let before = stored(&pool).await;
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
        id.to_string(),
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
        let read = get_event(&pool, &handle).await;
        assert_eq!(code(&read), "view_gone", "{handle:.60}");
        let changed = update_event(&pool, &handle, &change, Some(NOW)).await;
        assert_eq!(code(&changed), "view_gone", "{handle:.60}");
    }
    assert_eq!(stored(&pool).await, before);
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
    async fn apply(self, pool: &PgPool, handle: &str, form: &EventForm<'_>, now: Option<i64>) {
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
            End::Deleted => return delete_event_at(pool, handle, now).await.unwrap(),
        };
        update_event(pool, handle, &change, now).await.unwrap();
    }
}

/// EV003: a task that the event moved goes back to its old date when the event is
/// shortened, moved, no longer pauses it or is deleted; its start date keeps its
/// distance, and nothing is remembered any more. Other tasks stay.
#[sqlx::test]
async fn a_moved_task_goes_back(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let (_, plain) = add(&pool, "plain", Some("2026-11-12"), None).await;
    for (i, end) in ENDS.into_iter().enumerate() {
        let weekly = starting(&pool, "weekly", "2026-11-09", "2026-11-07", MONDAYS).await;
        let after = repeating(&pool, "after", "2026-11-12", AFTER_3_DAYS).await;
        let outside = repeating(&pool, "outside", "2026-11-16", MONDAYS).await;
        let pauses = format!("{weekly} {after} {outside}");
        let name = format!("Trip {i}");
        let trip = form(&name, "2026-11-09", "2026-11-15", &tag, &pauses);
        let ev = event(&pool, &trip).await;
        assert_eq!(
            dates(&pool, &weekly).await,
            ("2026-11-16".into(), "2026-11-14".into())
        );
        assert_eq!(due(&pool, &after).await, "2026-11-16");
        assert_eq!(
            remembered(&pool, &weekly).await,
            Some(("2026-11-09".into(), "2026-11-16".into()))
        );
        assert_eq!(remembered(&pool, &outside).await, None);

        end.apply(&pool, &ev, &trip, Some(NOW)).await;
        assert_eq!(
            dates(&pool, &weekly).await,
            ("2026-11-09".into(), "2026-11-07".into()),
            "{end:?}"
        );
        assert_eq!(due(&pool, &after).await, "2026-11-12", "{end:?}");
        assert_eq!(due(&pool, &outside).await, "2026-11-16", "{end:?}");
        for task in [&weekly, &after, &outside] {
            assert_eq!(remembered(&pool, task).await, None, "{end:?}");
        }
        assert_eq!(due(&pool, &plain).await, "2026-11-12");
    }
}

/// EV003, TA004: deleting the only tag of an event deletes the event, and the task it
/// moved goes back; an event with another tag stays and keeps its task where it is.
/// (Far ahead, since `delete_tag` uses the real clock.)
#[sqlx::test]
async fn deleting_the_only_tag_of_an_event_moves_its_task_back(pool: PgPool) {
    let (_, only) = insert_tag(&pool, "only").await;
    let (_, other) = insert_tag(&pool, "other").await;
    let both = format!("{only} {other}");
    let back = starting(&pool, "back", "2090-11-12", "2090-11-02", AFTER_3_DAYS).await;
    let stays = repeating(&pool, "stays", "2090-11-12", AFTER_3_DAYS).await;
    let shared = repeating(&pool, "shared", "2090-11-12", AFTER_3_DAYS).await;
    let (p1, p2) = (format!("{back} {shared}"), format!("{stays} {shared}"));
    let gone = event(&pool, &form("Gone", "2090-11-10", "2090-11-20", &only, &p1)).await;
    event(&pool, &form("Kept", "2090-11-10", "2090-11-15", &both, &p2)).await;
    assert_eq!(due(&pool, &back).await, "2090-11-21");
    assert_eq!(due(&pool, &shared).await, "2090-11-21");
    let before = stored(&pool).await;
    let r = delete_tag(&pool, &only, "").await;
    assert_eq!(code(&r), "tag_confirm");
    assert_eq!(stored(&pool).await, before);
    delete_tag(&pool, &only, &gone).await.unwrap();
    assert_eq!(
        dates(&pool, &back).await,
        ("2090-11-12".into(), "2090-11-02".into())
    );
    assert_eq!(due(&pool, &stays).await, "2090-11-16");
    assert_eq!(due(&pool, &shared).await, "2090-11-16", "as far as allowed");
}

/// EV003-A2: if the old date has passed, the task gets its first date from today on
/// (today included, for `after_done` today itself), for every kind of rule; on the old
/// date itself and before it, the old date comes back. Never a later date than now.
#[sqlx::test]
async fn a_passed_date_becomes_the_first_one_from_today(pool: PgPool) {
    let tag = used_tag(&pool).await;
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
            let task = starting(&pool, "t", "2026-11-09", "2026-11-08", recur).await;
            let trip = form("Trip", "2026-11-09", "2026-11-30", &tag, &task);
            let ev = event(&pool, &trip).await;
            assert_eq!(due(&pool, &task).await, moved, "case {i}");
            // Alternately deleted and unpaused.
            if i % 2 == 0 {
                End::Unpaused.apply(&pool, &ev, &trip, now).await;
            }
            delete_event_at(&pool, &ev, now).await.unwrap();
            assert_eq!(due(&pool, &task).await, want, "case {i} at {now:?}");
            let distance: i32 = sqlx::query_scalar(
                "SELECT due_date - start_date FROM tasks WHERE public_id = $1::uuid",
            )
            .bind(&task)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(distance, 1);
        }
    }
}

/// EV003: "today" is the day in the owner's stored time zone, not in UTC.
#[sqlx::test]
async fn today_is_the_day_in_the_owners_zone(pool: PgPool) {
    let tag = used_tag(&pool).await;
    // Noon UTC on 11-12 is 02:00 on 11-13 in Kiritimati and 01:00 on 11-12 in Niue.
    for (i, (zone, want)) in [
        ("Pacific/Kiritimati", "2026-11-13"),
        ("Pacific/Niue", "2026-11-12"),
    ]
    .into_iter()
    .enumerate()
    {
        sqlx::query("UPDATE instance SET time_zone = $1")
            .bind(zone)
            .execute(&pool)
            .await
            .unwrap();
        let task = repeating(&pool, "t", "2026-11-12", AFTER_3_DAYS).await;
        let name = format!("Trip {i}");
        let ev = event(&pool, &form(&name, "2026-11-10", "2026-11-14", &tag, &task)).await;
        let change = form(&name, "2026-11-10", "2026-11-14", &tag, "");
        update_event(&pool, &ev, &change, on(12)).await.unwrap();
        assert_eq!(due(&pool, &task).await, want, "{zone}");
    }
}

/// EV003: a task moved by a check that skipped the event goes back too, to the date it
/// would have had; undoing that check afterwards still gives the date before it.
#[sqlx::test]
async fn a_check_that_skipped_the_event_is_corrected(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    for (i, end) in ENDS.into_iter().enumerate() {
        let weekly = starting(&pool, "weekly", "2026-11-09", "2026-11-08", MONDAYS).await;
        let after = repeating(&pool, "after", "2026-11-09", AFTER_3_DAYS).await;
        let name = format!("Trip {i}");
        // Checked on 11-15: the next dates are 11-16 and 11-18.
        let pauses = format!("{weekly} {after}");
        let trip = form(&name, "2026-11-16", "2026-11-22", &tag, &pauses);
        let ev = event(&pool, &trip).await;
        for task in [&weekly, &after] {
            assert_eq!(due(&pool, task).await, "2026-11-09");
            check(&pool, task, true, on(15)).await;
            assert_eq!(due(&pool, task).await, "2026-11-23");
        }
        end.apply(&pool, &ev, &trip, on(15)).await;
        assert_eq!(
            dates(&pool, &weekly).await,
            ("2026-11-16".into(), "2026-11-15".into()),
            "{end:?}"
        );
        assert_eq!(due(&pool, &after).await, "2026-11-18", "{end:?}");
        for task in [&weekly, &after] {
            check(&pool, task, false, on(15)).await;
            assert_eq!(due(&pool, task).await, "2026-11-09", "{end:?}");
        }
        assert_eq!(dates(&pool, &weekly).await.1, "2026-11-08");
    }
}

/// `design/events.md`: undoing a check gives the old dates back, but not the remembered
/// date, so the task then stays; what the undone check remembered has no effect.
#[sqlx::test]
async fn after_an_undone_check_the_task_stays(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let moved = repeating(&pool, "moved", "2026-11-09", MONDAYS).await;
    let skipped = repeating(&pool, "skipped", "2026-11-02", MONDAYS).await;
    let both = format!("{moved} {skipped}");
    let ev = event(
        &pool,
        &form("Trip", "2026-11-09", "2026-11-15", &tag, &both),
    )
    .await;
    for (task, shown, next) in [
        (&moved, "2026-11-16", "2026-11-23"),
        (&skipped, "2026-11-02", "2026-11-16"),
    ] {
        assert_eq!(due(&pool, task).await, shown);
        check(&pool, task, true, Some(NOW)).await;
        assert_eq!(due(&pool, task).await, next);
        check(&pool, task, false, Some(NOW)).await;
        assert_eq!(due(&pool, task).await, shown);
    }
    delete_event_at(&pool, &ev, Some(NOW)).await.unwrap();
    assert_eq!(due(&pool, &moved).await, "2026-11-16");
    assert_eq!(due(&pool, &skipped).await, "2026-11-02");
    // The next check does not skip any more.
    check(&pool, &skipped, true, Some(NOW)).await;
    assert_eq!(due(&pool, &skipped).await, "2026-11-09");
}

/// EV003: with two events pausing the task, removing one only moves it as far back as
/// the other allows; removing both, in either order, brings the first date back.
#[sqlx::test]
async fn two_events_release_a_task_step_by_step(pool: PgPool) {
    let t = used_tag(&pool).await;
    let (week1, week2) = (("2026-11-09", "2026-11-15"), ("2026-11-16", "2026-11-22"));
    let long = ("2026-11-09", "2026-11-22");
    // First and second event, then the dates after removing the first, the second.
    for (a, b, without_a, without_b) in [
        (week1, week2, "2026-11-09", "2026-11-16"),
        (week1, long, "2026-11-23", "2026-11-16"),
        (long, long, "2026-11-23", "2026-11-23"),
    ] {
        for first in [true, false] {
            let task = repeating(&pool, "t", "2026-11-09", MONDAYS).await;
            let fa = form("A", a.0, a.1, &t, &task);
            let fb = form("B", b.0, b.1, &t, &task);
            let (ea, eb) = (event(&pool, &fa).await, event(&pool, &fb).await);
            assert_eq!(due(&pool, &task).await, "2026-11-23");
            let (one, two, want) = if first {
                (&ea, &eb, without_a)
            } else {
                (&eb, &ea, without_b)
            };
            delete_event_at(&pool, one, Some(NOW)).await.unwrap();
            assert_eq!(due(&pool, &task).await, want, "{a:?} {b:?} {first}");
            delete_event_at(&pool, two, Some(NOW)).await.unwrap();
            assert_eq!(due(&pool, &task).await, "2026-11-09", "{a:?} {b:?} {first}");
            assert_eq!(remembered(&pool, &task).await, None);
        }
    }
    // A check that skipped both, released in two steps.
    let task = repeating(&pool, "checked", "2026-11-02", MONDAYS).await;
    let ea = event(&pool, &form("A", week1.0, week1.1, &t, &task)).await;
    let eb = event(&pool, &form("B", week2.0, week2.1, &t, &task)).await;
    check(&pool, &task, true, Some(NOW)).await;
    assert_eq!(due(&pool, &task).await, "2026-11-23");
    save(&pool, &eb, &form("B", week2.0, week2.1, &t, "")).await;
    assert_eq!(due(&pool, &task).await, "2026-11-16");
    save(&pool, &ea, &form("A", week1.0, week1.1, &t, "")).await;
    assert_eq!(due(&pool, &task).await, "2026-11-09");
}

/// EV003: a longer event, or a newly paused task due inside it, moves the task out, to
/// the first date after it; moving it twice still remembers the first date.
#[sqlx::test]
async fn a_task_moves_out_of_the_changed_period(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let task = starting(&pool, "t", "2026-11-09", "2026-11-06", MONDAYS).await;
    let outside = repeating(&pool, "outside", "2026-11-30", MONDAYS).await;
    let both = format!("{task} {outside}");
    let trip = form("Trip", "2026-11-09", "2026-11-15", &tag, "");
    let ev = event(&pool, &trip).await;
    assert_eq!(due(&pool, &task).await, "2026-11-09", "not paused");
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
        save(&pool, &ev, &change).await;
        assert_eq!(due(&pool, &task).await, want, "{start} {end}");
        let memory = remembered(&pool, &task).await;
        assert_eq!(
            memory.map(|m| m.0),
            first().filter(|f| f != want),
            "{start} {end}"
        );
        assert_eq!(due(&pool, &outside).await, "2026-11-30");
    }
    assert_eq!(dates(&pool, &task).await.1, "2026-11-06");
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
#[sqlx::test]
async fn what_the_owner_changed_stays(pool: PgPool) {
    let tag = used_tag(&pool).await;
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
            let task = repeating(&pool, "t", "2026-11-09", recur).await;
            let name = format!("Trip {k}");
            let trip = form(&name, "2026-11-09", "2026-11-15", &tag, &task);
            let ev = event(&pool, &trip).await;
            assert_eq!(due(&pool, &task).await, "2026-11-16");
            let set = async |due: &str, recur: &RecurFields<'_>| {
                update_dates(&pool, &task, due, "", recur, "")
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
                    delay_task(&pool, &task, "2026-11-20", "UTC", Some(NOW))
                        .await
                        .unwrap();
                }
                Own::Check | Own::Complete => check(&pool, &task, true, Some(NOW)).await,
            }
            let before = dates(&pool, &task).await;
            // The dialog leaves out a task that is done or does not repeat.
            let finished = matches!(own, Own::NoRule | Own::Complete);
            let saved = EventForm {
                pauses: if finished { "" } else { &task },
                ..trip
            };
            end.apply(&pool, &ev, &saved, Some(NOW)).await;
            assert_eq!(dates(&pool, &task).await, before, "{own:?} {end:?}");
            let done = completed_of(&pool, &task).await.is_some();
            assert_eq!(done, matches!(own, Own::Complete), "{own:?} {end:?}");
            sqlx::query("DELETE FROM events")
                .execute(&pool)
                .await
                .unwrap();
        }
    }
}

/// EV003-A2: a date the owner chose is never lost: an event that then covers it moves
/// the task out, and it comes back to the owner's date, not to an older one. Changing
/// only the reminder or the last day does not count as another date.
#[sqlx::test]
async fn the_owners_date_is_the_one_that_comes_back(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let delayed = repeating(&pool, "delayed", "2026-11-09", MONDAYS).await;
    let reminded = repeating(&pool, "reminded", "2026-11-09", MONDAYS).await;
    let both = format!("{delayed} {reminded}");
    let trip = form("Trip", "2026-11-09", "2026-11-15", &tag, &both);
    let ev = event(&pool, &trip).await;
    delay_task(&pool, &delayed, "2026-11-20", "UTC", Some(NOW))
        .await
        .unwrap();
    let until = RecurFields {
        until: "2027-06-30",
        ..MONDAYS
    };
    update_dates(&pool, &reminded, "2026-11-16", "", &until, "08:00")
        .await
        .unwrap();
    let longer = EventForm {
        end: "2026-11-22",
        ..trip
    };
    save(&pool, &ev, &longer).await;
    for task in [&delayed, &reminded] {
        assert_eq!(due(&pool, task).await, "2026-11-23");
    }
    delete_event_at(&pool, &ev, Some(NOW)).await.unwrap();
    assert_eq!(due(&pool, &delayed).await, "2026-11-20");
    assert_eq!(due(&pool, &reminded).await, "2026-11-09");
}

/// EV001, EV003: creating or renaming an event leaves a task alone that the owner put
/// inside the period of another event, or of this one.
#[sqlx::test]
async fn a_date_put_inside_a_period_stays(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let task = repeating(&pool, "t", "2026-11-09", MONDAYS).await;
    let trip = form("Trip", "2026-11-09", "2026-11-15", &tag, &task);
    let ev = event(&pool, &trip).await;
    update_dates(&pool, &task, "2026-11-11", "", &MONDAYS, "")
        .await
        .unwrap();
    event(
        &pool,
        &form("Elsewhere", "2026-12-01", "2026-12-05", &tag, &task),
    )
    .await;
    let renamed = EventForm {
        name: "Renamed",
        ..trip
    };
    save(&pool, &ev, &renamed).await;
    assert_eq!(due(&pool, &task).await, "2026-11-11");
}

/// EV003: a task the owner put inside event B stays there when event A, which pauses it
/// too, is shortened, moved, stops pausing it or is deleted, also through deleting its
/// only tag (TA004), and also after A had moved it. Only A's new period moves it out.
#[sqlx::test]
async fn a_date_put_inside_another_event_stays(pool: PgPool) {
    let tag = used_tag(&pool).await;
    for (i, end) in ENDS.into_iter().map(Some).chain([None]).enumerate() {
        let (_, only) = insert_tag(&pool, &format!("only{i}")).await;
        let task = starting(&pool, "t", "2026-11-09", "2026-11-07", MONDAYS).await;
        let b = form("B", "2026-11-23", "2026-11-29", &tag, &task);
        event(&pool, &b).await;
        let a = form("A", "2026-11-09", "2026-11-15", &only, &task);
        let ev = event(&pool, &a).await;
        assert_eq!(due(&pool, &task).await, "2026-11-16", "moved by A");
        update_dates(&pool, &task, "2026-11-25", "2026-11-24", &MONDAYS, "")
            .await
            .unwrap();
        match end {
            Some(end) => end.apply(&pool, &ev, &a, Some(NOW)).await,
            None => {
                delete_tag(&pool, &only, &ev).await.unwrap();
                assert_eq!(code(&get_event(&pool, &ev).await), "view_gone");
            }
        }
        let want = ("2026-11-25".to_owned(), "2026-11-24".to_owned());
        assert_eq!(dates(&pool, &task).await, want, "{end:?}");
        assert_eq!(remembered(&pool, &task).await, None, "{end:?}");
        if matches!(end, Some(End::Shortened)) {
            let longer = EventForm {
                end: "2026-11-25",
                ..a
            };
            save(&pool, &ev, &longer).await;
            assert_eq!(due(&pool, &task).await, "2026-11-30", "past A and B");
        }
        sqlx::query("DELETE FROM events")
            .execute(&pool)
            .await
            .unwrap();
    }
}

/// EV003, TK007: a moved task that is deleted and brought back still goes back when the
/// event is deleted afterwards.
#[sqlx::test]
async fn undoing_a_deletion_keeps_the_remembered_date(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let task = starting(&pool, "t", "2026-11-09", "2026-11-08", MONDAYS).await;
    let trip = form("Trip", "2026-11-09", "2026-11-15", &tag, &task);
    let ev = event(&pool, &trip).await;
    let before = remembered(&pool, &task).await;
    assert!(before.is_some());
    let token = delete_task(&pool, &task).await.unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(remembered(&pool, &task).await, before);
    delete_event_at(&pool, &ev, Some(NOW)).await.unwrap();
    assert_eq!(
        dates(&pool, &task).await,
        ("2026-11-09".into(), "2026-11-08".into())
    );
}

/// EV003 with a last day (TK001): a task moved past its last day comes back before it
/// and repeats as before; a task that a check completed, because the event skipped its
/// last dates, stays completed.
#[sqlx::test]
async fn the_last_day_does_not_stop_a_task_from_going_back(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let until = |until| RecurFields { until, ..MONDAYS };
    let moved = repeating(&pool, "moved", "2026-11-09", until("2026-11-16")).await;
    let ended = repeating(&pool, "ended", "2026-11-02", until("2026-11-16")).await;
    let both = format!("{moved} {ended}");
    let ev = event(
        &pool,
        &form("Trip", "2026-11-09", "2026-11-22", &tag, &both),
    )
    .await;
    assert_eq!(due(&pool, &moved).await, "2026-11-23");
    check(&pool, &ended, true, Some(NOW)).await;
    assert!(completed_of(&pool, &ended).await.is_some());
    delete_event_at(&pool, &ev, Some(NOW)).await.unwrap();
    assert_eq!(due(&pool, &moved).await, "2026-11-09");
    check(&pool, &moved, true, Some(NOW)).await;
    assert_eq!(due(&pool, &moved).await, "2026-11-16");
    assert!(completed_of(&pool, &moved).await.is_none());
    assert_eq!(due(&pool, &ended).await, "2026-11-02");
    assert!(completed_of(&pool, &ended).await.is_some());
}

/// EV003, TK009: only the repeating parent moves out and back; its subtasks, open or
/// done, keep their dates and state.
#[sqlx::test]
async fn subtasks_do_not_move_with_their_parent(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let parent = repeating(&pool, "parent", "2026-11-09", MONDAYS).await;
    for title in ["open", "done"] {
        subtask_store::create(&pool, &parent, title, Some(NOW))
            .await
            .unwrap();
    }
    sqlx::query(
        "UPDATE tasks SET due_date = '2026-11-09',
                completed_at = CASE WHEN title = 'done' THEN now() END
          WHERE parent_id IS NOT NULL",
    )
    .execute(&pool)
    .await
    .unwrap();
    let subs = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT string_agg(to_jsonb(t)::text, ',' ORDER BY id) FROM tasks t
              WHERE parent_id IS NOT NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let before = subs().await;
    let ev = event(
        &pool,
        &form("Trip", "2026-11-09", "2026-11-15", &tag, &parent),
    )
    .await;
    assert_eq!(due(&pool, &parent).await, "2026-11-16");
    assert_eq!(subs().await, before);
    delete_event_at(&pool, &ev, Some(NOW)).await.unwrap();
    assert_eq!(due(&pool, &parent).await, "2026-11-09");
    assert_eq!(subs().await, before);
}

/// AS-51, EV003: a task with no date after the event (past 2100-12-31) stays as it is,
/// and the edit still works, also for the other tasks.
#[sqlx::test]
async fn without_a_date_after_the_event_a_task_stays(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let stuck = repeating(&pool, "stuck", "2100-12-20", MONDAYS).await;
    let other = repeating(&pool, "other", "2100-01-04", MONDAYS).await;
    let both = format!("{stuck} {other}");
    let trip = form("Trip", "2100-12-19", "2100-12-21", &tag, &both);
    let ev = event(&pool, &trip).await;
    assert_eq!(due(&pool, &stuck).await, "2100-12-27");
    let change = EventForm {
        start: "2100-12-01",
        end: "2100-12-31",
        ..trip
    };
    save(&pool, &ev, &change).await;
    assert_eq!(due(&pool, &stuck).await, "2100-12-27", "no date to go to");
    assert_eq!(due(&pool, &other).await, "2100-01-04");
    delete_event_at(&pool, &ev, Some(NOW)).await.unwrap();
    assert_eq!(due(&pool, &stuck).await, "2100-12-20");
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
#[sqlx::test]
async fn simultaneous_saves_leave_one_complete_version(pool: PgPool) {
    let (_, row) = add(&pool, "row", None, None).await;
    for name in ["a", "b"] {
        add_task_tag(&pool, &row, name, None).await.unwrap();
    }
    let (a, b) = (tag_handle(&pool, "a").await, tag_handle(&pool, "b").await);
    let always = repeating(&pool, "always", "2026-11-09", MONDAYS).await;
    let only_b = repeating(&pool, "only b", "2026-11-09", MONDAYS).await;
    let both = format!("{always} {only_b}");
    let ev = event(&pool, &versions(&a, &b, &always, &both)[0]).await;
    for round in 0..8 {
        bounded(async {
            let mut joins = Vec::new();
            for i in 0..10 {
                let pool = pool.clone();
                let (ev, a, b) = (ev.clone(), a.clone(), b.clone());
                let (always, both) = (always.clone(), both.clone());
                joins.push(tokio::spawn(async move {
                    let forms = versions(&a, &b, &always, &both);
                    if i % 3 == 2 {
                        let got = get_event(&pool, &ev).await.unwrap();
                        assert!(forms.iter().any(|f| is_version(&got, f)), "mixed {got:?}");
                    } else {
                        let r = update_event(&pool, &ev, &forms[i % 2], Some(NOW)).await;
                        assert_eq!(code(&r), "ok");
                    }
                }));
            }
            for join in joins {
                join.await.unwrap();
            }
        })
        .await;
        let got = get_event(&pool, &ev).await.unwrap();
        let forms = versions(&a, &b, &always, &both);
        let version = forms.iter().position(|f| is_version(&got, f));
        let want = match version {
            Some(0) => ("2026-11-16", "2026-11-09"),
            Some(_) => ("2026-11-23", "2026-11-23"),
            None => panic!("{round}: mixed {got:?}"),
        };
        let dues = (due(&pool, &always).await, due(&pool, &only_b).await);
        assert_eq!((&*dues.0, &*dues.1), want, "round {round}");
    }
}

/// EV003-A2: a check at the same time as a save or a deletion counts once, on the date
/// that was shown, or not at all; the result is that of one order or the other.
#[sqlx::test]
async fn a_check_during_a_save_or_deletion_is_not_mixed(pool: PgPool) {
    let tag = used_tag(&pool).await;
    for round in 0..20 {
        let task = repeating(&pool, "t", "2026-11-09", MONDAYS).await;
        let name = format!("Trip {round}");
        let trip = form(&name, "2026-11-09", "2026-11-15", &tag, &task);
        let ev = event(&pool, &trip).await;
        let unpaused = EventForm { pauses: "", ..trip };
        bounded(async {
            let check = set_completed(&pool, &task, true, "2026-11-16", "UTC", Some(NOW));
            if round % 2 == 0 {
                let (c, r) = tokio::join!(check, delete_event_at(&pool, &ev, Some(NOW)));
                assert_eq!((code(&c), code(&r)), ("ok".into(), "ok".into()));
            } else {
                let save = update_event(&pool, &ev, &unpaused, Some(NOW));
                let (c, r) = tokio::join!(check, save);
                assert_eq!((code(&c), code(&r)), ("ok".into(), "ok".into()));
            }
        })
        .await;
        // Checked first: moved on to 11-23. Released first: 11-09, the check is stale.
        let got = due(&pool, &task).await;
        assert!(["2026-11-23", "2026-11-09"].contains(&&*got), "{got}");
        sqlx::query("DELETE FROM events")
            .execute(&pool)
            .await
            .unwrap();
    }
}

/// EV003-A2, A4: two events renamed to one name at the same time: one gets it, the
/// other is `view_name_taken` (no server error) and keeps its old version.
#[sqlx::test]
async fn simultaneous_renames_to_one_name_have_one_winner(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let named = |name| form(name, "2026-12-01", "2026-12-05", &tag, "");
    let one = event(&pool, &named("one")).await;
    let two = event(&pool, &named("two")).await;
    let (x, y) = (named("Same"), named("SAME"));
    let (r1, r2) = bounded(async {
        tokio::join!(
            update_event(&pool, &one, &x, Some(NOW)),
            update_event(&pool, &two, &y, Some(NOW))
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
    assert_eq!(get_event(&pool, loser).await.unwrap().name, name);
}
