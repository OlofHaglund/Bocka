//! Database tests for hiding old events (EV004, `design/events.md` "Old events"): which
//! events `list::list` leaves out of the pane. "Now" is [`NOW`] (2026-11-08 12:00 UTC)
//! unless a test says otherwise. The pages are in `http/old_events.rs`.

use std::time::{Duration, Instant};

use sqlx::PgPool;

use super::{
    NOW, add, at, complete_at, create_tagged, insert_tag, link, tag_handle,
    views::{code, seed_events},
};
use crate::tasks::{
    api::{PinnedItem, TaskList},
    delete::{delete_task, undo_delete_task},
    event_store::{create_event, get_event},
    events::EventForm,
    list::list,
    pin_store::set_pinned,
    recurrence::RecurFields,
    service::{NewTask, create, set_completed},
    tag_store::{add_task_tag, remove_task_tag},
    views::View,
};

/// Creates an event from `start` to `end` with the given tag handles, with a clock that
/// keeps the creation rate out of the way; returns its handle.
pub(super) async fn event(
    pool: &PgPool,
    name: &str,
    start: &str,
    end: &str,
    tags: &[&str],
) -> String {
    let existing: i64 = sqlx::query_scalar("SELECT count(*) FROM events")
        .fetch_one(pool)
        .await
        .unwrap();
    let form = EventForm {
        name,
        start,
        end,
        tags: &tags.join(" "),
        pauses: "",
    };
    create_event(pool, &form, Some(NOW - 100_000 + 61 * existing))
        .await
        .unwrap()
        .id
}

/// An event of last week, over since 2026-11-05.
pub(super) async fn old(pool: &PgPool, name: &str, tags: &[&str]) -> String {
    event(pool, name, "2026-11-01", "2026-11-05", tags).await
}

/// An open task with these tags (linked directly); returns (id, handle).
pub(super) async fn task(pool: &PgPool, title: &str, tags: &[i64]) -> (i64, String) {
    let made = add(pool, title, None, None).await;
    for tag in tags {
        link(pool, made.0, *tag).await;
    }
    made
}

/// The list of `view` in `zone` at `now`.
async fn listed(pool: &PgPool, view: View, zone: &str, now: i64) -> TaskList {
    list(pool, view, zone, Some(now)).await.unwrap()
}

/// The names of the events of a list, in order.
fn names(list: &TaskList) -> Vec<&str> {
    list.events.iter().map(|e| e.name.as_str()).collect()
}

/// The events the pane lists at [`NOW`] in UTC, joined with spaces.
pub(super) async fn pane(pool: &PgPool) -> String {
    names(&listed(pool, View::Today, "UTC", NOW).await).join(" ")
}

/// Everything stored about events.
async fn stored(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT e::text || (SELECT count(*) FROM event_tags t WHERE t.event_id = e.id)
                        || (SELECT count(*) FROM event_pauses p WHERE p.event_id = e.id)
           FROM events e ORDER BY e.id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// EV004: an event that is over is left out when it has no tasks or only completed ones;
/// with an open task, on its last day or later, it is listed. Listing changes nothing.
#[sqlx::test]
async fn only_old_events_without_open_tasks_are_hidden(pool: PgPool) {
    let mut tag = Vec::new();
    for name in ["empty", "done", "half", "last", "next"] {
        tag.push(insert_tag(&pool, name).await);
    }
    let (done, _) = task(&pool, "done", &[tag[1].0]).await;
    complete_at(&pool, done, "2026-11-04 10:00+00").await;
    let (half, _) = task(&pool, "half done", &[tag[2].0]).await;
    complete_at(&pool, half, "2026-11-04 10:00+00").await;
    task(&pool, "half open", &[tag[2].0]).await;
    task(&pool, "no tag", &[]).await;
    old(&pool, "Empty", &[&tag[0].1]).await;
    old(&pool, "Done", &[&tag[1].1]).await;
    old(&pool, "Half", &[&tag[2].1]).await;
    event(&pool, "Yesterday", "2026-11-01", "2026-11-07", &[&tag[0].1]).await;
    event(&pool, "Last", "2026-11-01", "2026-11-08", &[&tag[3].1]).await;
    event(&pool, "Next", "2026-12-01", "2026-12-05", &[&tag[4].1]).await;
    let before = stored(&pool).await;
    assert_eq!(pane(&pool).await, "Half Last Next");
    assert_eq!(stored(&pool).await, before);
}

/// EV004-A1: the day is the owner's, not the server's: an event is listed until its last
/// day is over in the list's zone, west and east of UTC, around midnight.
#[sqlx::test]
async fn the_last_day_ends_at_the_owners_midnight(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "t").await;
    event(&pool, "E", "2026-11-08", "2026-11-08", &[&tag]).await;
    for (zone, last, over) in [
        ("UTC", "2026-11-08 23:59:59+00", "2026-11-09 00:00+00"),
        (
            "Europe/Stockholm",
            "2026-11-08 22:59:59+00",
            "2026-11-08 23:00+00",
        ),
        (
            "America/Los_Angeles",
            "2026-11-09 07:59:59+00",
            "2026-11-09 08:00+00",
        ),
        (
            "Pacific/Kiritimati",
            "2026-11-08 09:59:59+00",
            "2026-11-08 10:00+00",
        ),
    ] {
        let last = listed(&pool, View::All, zone, at(&pool, last).await).await;
        assert_eq!(
            (last.today.as_str(), names(&last)),
            ("2026-11-08", vec!["E"])
        );
        let over = listed(&pool, View::All, zone, at(&pool, over).await).await;
        assert_eq!((over.today.as_str(), names(&over).len()), ("2026-11-09", 0));
    }
}

/// EV004-A1: an open task counts through a sub tag of the event's tag at any level, but
/// not through a parent tag or a tag that only starts with the same letters.
#[sqlx::test]
async fn sub_tags_count_and_look_alikes_do_not(pool: PgPool) {
    for (i, title) in ["one #Deep/x/y", "two #ab", "three #p_q/x", "four #up"]
        .into_iter()
        .enumerate()
    {
        create_tagged(&pool, title, "", Some(NOW - 1000 + i as i64))
            .await
            .unwrap();
    }
    let sub = create_tagged(&pool, "done #up/sub", "", Some(NOW))
        .await
        .unwrap();
    complete_at(&pool, sub, "2026-11-08 10:00+00").await;
    insert_tag(&pool, "a").await;
    // `_` is a plain character: `pxq` is another tag than `p_q`.
    insert_tag(&pool, "pxq").await;
    for (event, tag) in [
        ("Deep", "Deep"),
        ("Middle", "Deep/x"),
        ("A", "a"),
        ("Up", "up/sub"),
        ("Plain", "p_q"),
        ("Other", "pxq"),
    ] {
        old(&pool, event, &[&tag_handle(&pool, tag).await]).await;
    }
    assert_eq!(pane(&pool).await, "Deep Middle Plain");
}

/// EV004: events with several tags and tasks with several tags: one open task through
/// any of the tags keeps the event, and only once.
#[sqlx::test]
async fn any_of_several_tags_keeps_the_event(pool: PgPool) {
    let (a, ha) = insert_tag(&pool, "a").await;
    let (b, hb) = insert_tag(&pool, "b").await;
    let (c, hc) = insert_tag(&pool, "c").await;
    let (both, _) = task(&pool, "a and b", &[a, b]).await;
    let (second, _) = task(&pool, "b and c", &[b, c]).await;
    old(&pool, "AB", &[&ha, &hb]).await;
    old(&pool, "C", &[&hc]).await;
    assert_eq!(pane(&pool).await, "AB C");
    complete_at(&pool, second, "2026-11-08 10:00+00").await;
    assert_eq!(pane(&pool).await, "AB");
    complete_at(&pool, both, "2026-11-08 10:00+00").await;
    assert_eq!(pane(&pool).await, "");
}

/// EV004: an open task of two old events keeps both until it is done. One that is also
/// part of an event that is not over keeps neither, until that event is over too.
#[sqlx::test]
async fn a_shared_task_counts_once_no_current_event_has_it(pool: PgPool) {
    let (trip, tag) = insert_tag(&pool, "trip").await;
    let (_, extra) = insert_tag(&pool, "extra").await;
    let (_, handle) = task(&pool, "Pack", &[trip]).await;
    old(&pool, "First", &[&tag]).await;
    old(&pool, "Second", &[&tag, &extra]).await;
    assert_eq!(pane(&pool).await, "First Second");
    // The new trip is on its last day today.
    event(&pool, "Now", "2026-11-07", "2026-11-08", &[&tag]).await;
    assert_eq!(pane(&pool).await, "Now");
    // A day later it is over, so the task is left over from all three.
    let later = listed(&pool, View::All, "UTC", NOW + 86_400).await;
    assert_eq!(names(&later), ["First", "Second", "Now"]);
    // An event that has not started yet counts as not over.
    event(&pool, "Next", "2026-12-01", "2026-12-05", &[&tag]).await;
    let later = listed(&pool, View::All, "UTC", NOW + 86_400).await;
    assert_eq!(names(&later), ["Next"]);
    set_completed(&pool, &handle, true, "", "UTC", Some(NOW))
        .await
        .unwrap();
    let later = listed(
        &pool,
        View::All,
        "UTC",
        at(&pool, "2027-01-01 12:00+00").await,
    )
    .await;
    assert!(names(&later).is_empty(), "{:?}", names(&later));
}

/// EV004: a task that only the old event has still counts when another task is shared
/// with a current event.
#[sqlx::test]
async fn a_task_of_its_own_keeps_the_old_event(pool: PgPool) {
    let (trip, tag) = insert_tag(&pool, "trip").await;
    let (rome, rome_tag) = insert_tag(&pool, "rome").await;
    task(&pool, "shared", &[trip, rome]).await;
    let (own, _) = task(&pool, "Send the photos", &[rome]).await;
    old(&pool, "Rome", &[&rome_tag]).await;
    event(&pool, "Next", "2026-12-01", "2026-12-05", &[&tag]).await;
    assert_eq!(pane(&pool).await, "Rome Next");
    complete_at(&pool, own, "2026-11-08 10:00+00").await;
    assert_eq!(pane(&pool).await, "Next");
}

/// EV004: a repeating task does not keep the event, checked or not. When its rule has
/// ended it is a completed task; an open task whose rule was removed counts.
#[sqlx::test]
async fn repeating_tasks_do_not_keep_the_event(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "t").await;
    let id = create(
        &pool,
        &NewTask {
            title: "Water",
            due: "2026-11-02",
            start: "",
            tags: &tag,
            recur: RecurFields {
                recur: "weekly",
                n: "",
                unit: "",
                weekday: "1",
                month: "",
                day: "",
                until: "2026-11-09",
            },
            remind: "",
        },
        Some(NOW - 1000),
    )
    .await
    .unwrap();
    let handle = super::handle_of(&pool, id).await;
    old(&pool, "E", &[&tag]).await;
    assert_eq!(pane(&pool).await, "");
    // Checked: it moves on to the last time, 2026-11-09, then it is done for good.
    for due in ["2026-11-02", "2026-11-09"] {
        set_completed(&pool, &handle, true, due, "UTC", Some(NOW))
            .await
            .unwrap();
        assert_eq!(pane(&pool).await, "", "{due} checked");
    }
    let (done, active): (bool, bool) = sqlx::query_as(
        "SELECT t.completed_at IS NOT NULL, r.active
           FROM tasks t JOIN task_recurrence r ON r.task_id = t.id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((done, active), (true, false), "the rule has ended");
    sqlx::query("DELETE FROM task_recurrence")
        .execute(&pool)
        .await
        .unwrap();
    set_completed(&pool, &handle, false, "", "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(pane(&pool).await, "E");
}

/// EV004-A1: everything that gives the event an open task brings it back at once:
/// unchecking, undoing a delete, tagging a task, a new task.
#[sqlx::test]
async fn an_open_task_brings_the_event_back(pool: PgPool) {
    let (id, tag) = insert_tag(&pool, "t").await;
    let (_, handle) = task(&pool, "Pack", &[id]).await;
    old(&pool, "E", &[&tag]).await;
    let check = |done: bool| set_completed(&pool, &handle, done, "", "UTC", Some(NOW));
    assert_eq!(pane(&pool).await, "E");
    check(true).await.unwrap();
    assert_eq!(pane(&pool).await, "");
    check(false).await.unwrap();
    assert_eq!(pane(&pool).await, "E");

    let undo = delete_task(&pool, &handle).await.unwrap();
    assert_eq!(pane(&pool).await, "");
    undo_delete_task(&pool, &undo, None).await.unwrap();
    assert_eq!(pane(&pool).await, "E");

    remove_task_tag(&pool, &handle, &tag).await.unwrap();
    assert_eq!(pane(&pool).await, "");
    add_task_tag(&pool, &handle, "t/sub", Some(NOW))
        .await
        .unwrap();
    assert_eq!(pane(&pool).await, "E");
    check(true).await.unwrap();
    assert_eq!(pane(&pool).await, "");
    create_tagged(&pool, "One more", &tag, Some(NOW))
        .await
        .unwrap();
    assert_eq!(pane(&pool).await, "E");
}

/// EV004: a pinned event stays in the pane's lists; unpinned, it is hidden.
#[sqlx::test]
async fn a_pinned_event_stays_until_it_is_unpinned(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "t").await;
    let handle = old(&pool, "E", &[&tag]).await;
    let view = View::Event(handle.clone());
    set_pinned(&pool, &view, true).await.unwrap();
    let l = listed(&pool, View::Today, "UTC", NOW).await;
    assert_eq!(names(&l), ["E"]);
    assert!(
        matches!(&l.pinned[..], [PinnedItem::Event(e)] if e.id == handle),
        "{:?}",
        l.pinned
    );
    set_pinned(&pool, &view, false).await.unwrap();
    let l = listed(&pool, View::Today, "UTC", NOW).await;
    assert!(names(&l).is_empty() && l.pinned.is_empty());
}

/// EV004: a hidden event can still be opened, with its tasks, and is in the pane while it
/// is shown, also when its link is written in capitals; another hidden one is not.
#[sqlx::test]
async fn the_open_event_is_in_the_pane(pool: PgPool) {
    let (id, tag) = insert_tag(&pool, "t").await;
    let (done, _) = task(&pool, "Pack", &[id]).await;
    complete_at(&pool, done, "2026-11-08 10:00+00").await;
    let handle = old(&pool, "E", &[&tag]).await;
    old(&pool, "Other", &[&tag]).await;
    for raw in [handle.clone(), handle.to_uppercase()] {
        let l = listed(&pool, View::parse(&format!("event:{raw}")), "UTC", NOW).await;
        assert_eq!(l.view, format!("event:{handle}"));
        assert_eq!(names(&l), ["E"]);
        assert_eq!(l.event.unwrap().name, "E");
        assert_eq!(l.completed.len(), 1);
    }
    // A tag view is not the event, also not with the same tag.
    let l = listed(&pool, View::Tag(tag), "UTC", NOW).await;
    assert!(names(&l).is_empty());
    assert_eq!(get_event(&pool, &handle).await.unwrap().name, "E");
}

/// EV004: a hidden event keeps its name and counts towards the limit of 100.
#[sqlx::test]
async fn hidden_events_keep_their_name_and_their_place(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "t").await;
    old(&pool, "Trip", &[&tag]).await;
    let form = |name| EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags: &tag,
        pauses: "",
    };
    let same = create_event(&pool, &form("trip"), Some(NOW)).await;
    let taken = code(&same);
    assert_ne!(taken, "ok");
    seed_events(&pool, 99).await;
    sqlx::query("UPDATE events SET start_date = '2026-11-01', end_date = '2026-11-05'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(pane(&pool).await, "");
    let more = create_event(&pool, &form("One more"), Some(NOW)).await;
    let full = code(&more);
    assert_ne!(full, "ok");
    assert_ne!(full, taken);
}

/// EV004-A2: at the limits (100 old events with 10 tags each, 500 open tasks with 10 tags)
/// the list answers in a small part of the time allowed here, and nothing is hidden;
/// with all tasks done, everything is.
#[sqlx::test]
async fn the_list_is_quick_at_the_limits(pool: PgPool) {
    seed_events(&pool, 100).await;
    for sql in [
        "UPDATE events SET start_date = '2026-11-01', end_date = '2026-11-05'",
        // 10 main tags with 9 sub tags each, so the events' tags match through prefixes.
        "INSERT INTO tags (name, name_key) SELECT 'm' || g, 'm' || g FROM generate_series(0, 9) g",
        "INSERT INTO tags (name, name_key, parent_id)
         SELECT t.name || '/s' || g, t.name || '/s' || g, t.id
           FROM tags t, generate_series(1, 9) g",
        "INSERT INTO event_tags (event_id, tag_id)
         SELECT e.id, t.id FROM events e, tags t WHERE t.parent_id IS NULL",
        "INSERT INTO tasks (title, created_at)
         SELECT 't' || g, now() - interval '1 hour' FROM generate_series(1, 500) g",
        "INSERT INTO task_tags (task_id, tag_id)
         SELECT t.id, g.id FROM tasks t
           JOIN LATERAL (SELECT id, row_number() OVER (ORDER BY id) AS n FROM tags) g
             ON (g.n + t.id) % 10 = 0",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    let start = Instant::now();
    let l = listed(&pool, View::Today, "UTC", NOW).await;
    let took = start.elapsed();
    println!("100 old events, 500 open tasks: {took:?}");
    assert_eq!(l.events.len(), 100);
    assert!(took < Duration::from_secs(20), "{took:?}");
    sqlx::query("UPDATE tasks SET completed_at = now()")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(pane(&pool).await, "");
}
