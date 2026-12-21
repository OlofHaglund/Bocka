//! Database tests for removing the old events that are hidden from the pane (EV005,
//! `design/settings.md` "Old events"): `event_store::old_events` and
//! `event_store::delete_old_events`. Which events are hidden is tested in
//! `old_events.rs`. "Now" is [`NOW`] (2026-11-08 12:00 UTC), the zone UTC. The page and
//! the server functions are in `http/remove_old_events.rs`.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, at, bounded, complete_at, count, create_tagged, insert_tag,
    old_events::{event, old, pane, task},
    tag_names,
    views::{code, seed_events},
};
use crate::tasks::{
    error::TaskError,
    event_store::{create_event, delete_event_at, delete_old_events, old_events},
    events::EventForm,
    pin_store::set_pinned,
    recurrence::RecurFields,
    service::{NewTask, create, set_completed},
    views::View,
};

/// The names of the events the settings list at [`NOW`], joined with spaces.
async fn listed(pool: &PgPool) -> String {
    let events = old_events(pool, "UTC", Some(NOW)).await.unwrap();
    let names: Vec<String> = events.into_iter().map(|e| e.name).collect();
    names.join(" ")
}

/// Confirms the removal of `handles` at [`NOW`].
async fn remove(pool: &PgPool, handles: &str) -> Result<u32, TaskError> {
    delete_old_events(pool, handles, "UTC", Some(NOW)).await
}

/// The names of all stored events, oldest first, joined with spaces.
async fn events(pool: &PgPool) -> String {
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM events ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap();
    names.join(" ")
}

/// Number of tag links, pauses and phases of events.
async fn links(pool: &PgPool) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM event_tags), (SELECT count(*) FROM event_pauses),
                (SELECT count(*) FROM event_task_phases)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Everything a removal could touch, as text.
async fn dump(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT 'event ' || e::text FROM events e
         UNION ALL SELECT 'task ' || t::text FROM tasks t
         UNION ALL SELECT 'view ' || v::text FROM views v
         UNION ALL SELECT 'tag ' || g::text FROM tags g
         UNION ALL SELECT 'event tag ' || x::text FROM event_tags x
         UNION ALL SELECT 'task tag ' || x::text FROM task_tags x
         ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// A weekly task for Mondays, due `due`; returns its handle.
async fn weekly(pool: &PgPool, title: &str, due: &str) -> String {
    let new = NewTask {
        title,
        due,
        start: "",
        tags: "",
        recur: RecurFields {
            recur: "weekly",
            n: "",
            unit: "",
            weekday: "1",
            month: "",
            day: "",
            until: "",
        },
        remind: "",
    };
    let id = create(pool, &new, Some(NOW - 1000)).await.unwrap();
    super::handle_of(pool, id).await
}

/// EV005: the list has exactly the events the pane leaves out, oldest first, with their
/// dates; the day is the one of the zone.
#[sqlx::test]
async fn the_list_has_exactly_the_hidden_events(pool: PgPool) {
    assert_eq!(listed(&pool).await, "");
    let (_, tag) = insert_tag(&pool, "t").await;
    let (open, open_tag) = insert_tag(&pool, "open").await;
    task(&pool, "Pay", &[open]).await;
    event(&pool, "Last", "2026-11-01", "2026-11-08", &[&tag]).await;
    event(&pool, "Second", "2026-11-02", "2026-11-07", &[&tag]).await;
    old(&pool, "Open", &[&open_tag]).await;
    let pinned = old(&pool, "Pinned", &[&tag]).await;
    set_pinned(&pool, &View::Event(pinned), true).await.unwrap();
    old(&pool, "Third", &[&tag]).await;
    event(&pool, "Next", "2026-12-01", "2026-12-05", &[&tag]).await;
    assert_eq!(listed(&pool).await, "Second Third");
    assert_eq!(pane(&pool).await, "Last Open Pinned Next");
    let first = &old_events(&pool, "UTC", Some(NOW)).await.unwrap()[0];
    assert_eq!(
        (first.start_date.as_str(), first.end_date.as_str()),
        ("2026-11-02", "2026-11-07")
    );
    // In Kiritimati it is the 9th already.
    let ahead = old_events(&pool, "Pacific/Kiritimati", Some(NOW))
        .await
        .unwrap();
    assert_eq!(ahead.len(), 3);
}

/// EV005: removing deletes the events with their tags, pauses and phases and cleans up
/// the tags nothing uses any more. All tasks stay, completed ones too, and so do other
/// events with everything they have.
#[sqlx::test]
async fn removing_deletes_the_events_and_keeps_the_tasks(pool: PgPool) {
    let (used, used_tag) = insert_tag(&pool, "used").await;
    let (_, unused_tag) = insert_tag(&pool, "unused").await;
    let (done, _) = task(&pool, "Pack", &[used]).await;
    complete_at(&pool, done, "2026-11-04 10:00+00").await;
    let pause = weekly(&pool, "Water", "2026-12-07").await;
    let one = old(&pool, "One", &[&used_tag, &unused_tag]).await;
    let two = old(&pool, "Two", &[&unused_tag]).await;
    event(&pool, "Next", "2026-12-01", "2026-12-05", &[&used_tag]).await;
    for sql in [
        "INSERT INTO event_pauses (event_id, task_id)
         SELECT e.id, t.id FROM events e, tasks t WHERE t.public_id = $1::uuid",
        "INSERT INTO event_task_phases (event_id, task_id, phase)
         SELECT e.id, t.id, 'after' FROM events e, tasks t WHERE t.public_id <> $1::uuid",
    ] {
        sqlx::query(sql).bind(&pause).execute(&pool).await.unwrap();
    }
    assert_eq!(links(&pool).await, (4, 3, 3));
    let tasks = || async {
        let mut all = dump(&pool).await;
        all.retain(|row| row.starts_with("task"));
        all
    };
    let before = tasks().await;
    // A handle written twice or in capitals is still one event.
    let handles = format!("{one} {two}  {two} {}", one.to_uppercase());
    assert_eq!(remove(&pool, &handles).await.unwrap(), 2);
    assert_eq!(events(&pool).await, "Next");
    assert_eq!(links(&pool).await, (1, 1, 1));
    assert_eq!(tasks().await, before);
    assert_eq!(tag_names(&pool).await, ["used"]);
    assert_eq!(listed(&pool).await, "");
    // The same confirmation again removes nothing and is no error.
    assert_eq!(remove(&pool, &handles).await.unwrap(), 0);
}

/// EV005-A1: an event that is in use again when the removal is confirmed stays, and so
/// does one that became hidden after the page was read.
#[sqlx::test]
async fn only_events_that_were_shown_and_are_still_hidden_go(pool: PgPool) {
    let (a, tag_a) = insert_tag(&pool, "a").await;
    let (b, tag_b) = insert_tag(&pool, "b").await;
    let (id, again) = task(&pool, "again", &[a]).await;
    complete_at(&pool, id, "2026-11-04 10:00+00").await;
    let (_, later) = task(&pool, "later", &[b]).await;
    let (_, free) = insert_tag(&pool, "free").await;
    old(&pool, "Again", &[&tag_a]).await;
    old(&pool, "Later", &[&tag_b]).await;
    old(&pool, "Plain", &[&free]).await;
    let pin = old(&pool, "Pin", &[&free]).await;
    let shown: Vec<String> = old_events(&pool, "UTC", Some(NOW))
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(listed(&pool).await, "Again Plain Pin");
    // Meanwhile, on another device.
    for (handle, done) in [(&again, false), (&later, true)] {
        set_completed(&pool, handle, done, "", "UTC", Some(NOW))
            .await
            .unwrap();
    }
    set_pinned(&pool, &View::Event(pin), true).await.unwrap();
    assert_eq!(remove(&pool, &shown.join(" ")).await.unwrap(), 1);
    assert_eq!(events(&pool).await, "Again Later Pin");
    assert_eq!(listed(&pool).await, "Later");
}

/// EV005-A3: the handles of a current or pinned event, an old one with an open task, a
/// view, a tag, a task, or nothing at all delete nothing. A malformed handle or more
/// than 100 is refused, also when the others are right; 100 are fine.
#[sqlx::test]
async fn other_handles_delete_nothing(pool: PgPool) {
    let (id, tag) = insert_tag(&pool, "t").await;
    let (_, free) = insert_tag(&pool, "free").await;
    let (_, task) = task(&pool, "open", &[id]).await;
    let hidden = old(&pool, "Hidden", &[&free]).await;
    let open = old(&pool, "Open", &[&tag]).await;
    let next = event(&pool, "Next", "2026-12-01", "2026-12-05", &[&free]).await;
    let pinned = old(&pool, "Pinned", &[&free]).await;
    set_pinned(&pool, &View::Event(pinned.clone()), true)
        .await
        .unwrap();
    super::views::seed_views(&pool, 1).await;
    let view: String = sqlx::query_scalar("SELECT public_id::text FROM views")
        .fetch_one(&pool)
        .await
        .unwrap();
    let before = dump(&pool).await;
    let all = [&open, &next, &pinned, &view, &tag, &task, UNKNOWN].join(" ");
    for handles in [all.as_str(), "", "  "] {
        assert_eq!(remove(&pool, handles).await.unwrap(), 0, "{handles:?}");
    }
    let unknown = |n: usize| -> String {
        (0..n)
            .map(|i| format!(" 00000000-0000-4000-8000-{i:012}"))
            .collect()
    };
    for bad in [
        format!("{hidden} event:{hidden}"),
        format!("{hidden},{hidden}"),
        format!("{hidden} x' OR 1=1 --"),
        format!("{hidden} %"),
        format!("{hidden}\u{a0}{hidden}"),
        format!("{hidden}{}", unknown(100)),
        format!("{hidden}{}", unknown(10_000)),
    ] {
        let r = remove(&pool, &bad).await;
        assert_eq!(code(&r), "view_gone", "{bad:.60}");
    }
    assert_eq!(dump(&pool).await, before);
    let most = format!("{hidden}{}", unknown(99));
    assert_eq!(remove(&pool, &most).await.unwrap(), 1);
}

/// EV005-A3: more than 100 handles are refused also when the first ones are repeated.
#[sqlx::test]
async fn repeated_handles_do_not_hide_the_rest(pool: PgPool) {
    let (_, free) = insert_tag(&pool, "free").await;
    let hidden = old(&pool, "Hidden", &[&free]).await;
    let many = format!("{hidden} ").repeat(101);
    let r = remove(&pool, &format!("{many} not-a-handle")).await;
    assert_eq!(code(&r), "view_gone");
    assert_eq!(events(&pool).await, "Hidden");
}

/// EV005: removing frees the name and the room under the limit of 100 events.
#[sqlx::test]
async fn removing_frees_the_name_and_the_room(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "t").await;
    let trip = old(&pool, "Trip", &[&tag]).await;
    seed_events(&pool, 99).await;
    let form = |name| EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags: &tag,
        pauses: "",
    };
    // The tag is also in use elsewhere, so it outlives the event.
    create_tagged(&pool, "task", &tag, Some(NOW)).await.unwrap();
    super::backdate(&pool).await;
    sqlx::query("UPDATE tasks SET completed_at = now()")
        .execute(&pool)
        .await
        .unwrap();
    let full = create_event(&pool, &form("Trip"), None).await;
    assert_ne!(code(&full), "ok");
    assert_eq!(remove(&pool, &trip).await.unwrap(), 1);
    let made = create_event(&pool, &form("Trip"), None).await;
    assert_eq!(code(&made), "ok");
}

/// EV005, EV003: a repeating task that an old event had moved gets the same dates,
/// and forgets the same, as when the event is deleted on its own.
#[sqlx::test]
async fn moved_tasks_go_back_as_with_delete_event(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "t").await;
    let (_, keep) = insert_tag(&pool, "keep").await;
    let mut states = Vec::new();
    for round in ["deleted", "removed"] {
        let moved = weekly(&pool, "Water", "2026-11-02").await;
        let other = weekly(&pool, "Not moved", "2026-11-16").await;
        // Two old events, so one settles while the other still pauses the tasks, and a
        // current one that goes on pausing them.
        let mut handles = Vec::new();
        for (name, start, end) in [
            ("First", "2026-11-01", "2026-11-03"),
            ("Second", "2026-11-02", "2026-11-05"),
            ("Now", "2026-11-08", "2026-11-15"),
        ] {
            let form = EventForm {
                name,
                start,
                end,
                tags: &format!("{tag} {keep}"),
                pauses: &format!("{moved} {other}"),
            };
            let at = NOW - 90_000 + 61 * handles.len() as i64;
            handles.push(create_event(&pool, &form, Some(at)).await.unwrap().id);
        }
        create_tagged(&pool, "holds the tags", &format!("{tag} {keep}"), Some(NOW))
            .await
            .unwrap();
        sqlx::query("UPDATE tasks SET completed_at = now() WHERE title LIKE 'holds%'")
            .execute(&pool)
            .await
            .unwrap();
        let state = || async {
            sqlx::query_scalar::<_, String>(
                "SELECT concat_ws('|', t.title, t.due_date, t.start_date, r.unpaused_due_date,
                                  r.moved_due_date, r.active)
                   FROM tasks t JOIN task_recurrence r ON r.task_id = t.id ORDER BY t.id",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        };
        assert_eq!(
            state().await[0],
            "Water|2026-11-16|2026-11-02|2026-11-16|t",
            "moved out of all three"
        );
        if round == "deleted" {
            for handle in &handles[..2] {
                delete_event_at(&pool, handle, Some(NOW)).await.unwrap();
            }
        } else {
            assert_eq!(remove(&pool, &handles.join(" ")).await.unwrap(), 2);
        }
        states.push(state().await);
        assert_eq!(events(&pool).await, "Now");
        delete_event_at(&pool, &handles[2], Some(NOW))
            .await
            .unwrap();
        states.push(state().await);
        sqlx::query("DELETE FROM tasks")
            .execute(&pool)
            .await
            .unwrap();
    }
    println!("{states:?}");
    assert_eq!(states[..2], states[2..]);
}

/// EV005-A1: two devices that confirm the same events at once remove each event once; the
/// two answers add up, and both succeed.
#[sqlx::test]
async fn two_removals_at_once_remove_each_event_once(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "t").await;
    let mut handles = Vec::new();
    for i in 0..10 {
        handles.push(old(&pool, &format!("e{i}"), &[&tag]).await);
    }
    let forward = handles.join(" ");
    handles.reverse();
    let (a, b) = bounded(async {
        let backward = handles.join(" ");
        tokio::join!(remove(&pool, &forward), remove(&pool, &backward))
    })
    .await;
    assert_eq!(a.unwrap() + b.unwrap(), 10);
    assert_eq!(events(&pool).await, "");
    assert!(tag_names(&pool).await.is_empty());
    assert_eq!(count(&pool).await, 0);
}

/// EV005-A1: the removal uses the owner's day, like the list: on its last day there an
/// event stays, although it is over elsewhere.
#[sqlx::test]
async fn the_removal_uses_the_zone(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "t").await;
    let handle = event(&pool, "E", "2026-11-07", "2026-11-07", &[&tag]).await;
    let now = Some(at(&pool, "2026-11-08 07:59+00").await);
    let west = delete_old_events(&pool, &handle, "America/Los_Angeles", now).await;
    assert_eq!(west.unwrap(), 0);
    let utc = delete_old_events(&pool, &handle, "UTC", now).await;
    assert_eq!(utc.unwrap(), 1);
}
