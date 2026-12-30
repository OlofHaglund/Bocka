//! Tests for removing the old events that are hidden from the pane (EV005,
//! `design/settings.md` "Old events"). Which events are hidden is tested in
//! `old_events.rs`. "Now" is [`NOW`] (2026-11-08 12:00 UTC), the zone UTC. The page and
//! the server functions are in `http/remove_old_events.rs`.

use super::{
    NOW, UNKNOWN,
    app::{
        create, create_event, delete_event_at, delete_old_events, old_events, set_completed,
        set_pinned,
    },
    at, bounded, complete_at, count, create_tagged, insert_tag,
    old_events::{event, old, pane, task},
    tag_names,
    views::code,
};
use crate::auth::tests::data::{
    change, edit_tasks, event_names, look, phases, remove_tasks, seed_events, seed_views,
    task_called, tasks, world,
};
use crate::{clock, tasks::phases::Phase};
use crate::{
    storage::file::Storage,
    tasks::{
        book::create::NewTask, error::TaskError, events::EventForm, recurrence::RecurFields,
        views::View,
    },
};

/// The names of the events the settings list at [`NOW`], joined with spaces.
async fn listed(storage: &Storage) -> String {
    let events = old_events(storage, "UTC", Some(NOW)).await.unwrap();
    let names: Vec<String> = events.into_iter().map(|e| e.name).collect();
    names.join(" ")
}

/// Confirms the removal of `handles` at [`NOW`].
async fn remove(storage: &Storage, handles: &str) -> Result<u32, TaskError> {
    delete_old_events(storage, handles, "UTC", Some(NOW)).await
}

/// The names of all stored events, oldest first, joined with spaces.
async fn events(storage: &Storage) -> String {
    event_names(storage).await.join(" ")
}

/// Number of tag links, pauses and phases of events.
async fn links(storage: &Storage) -> (usize, usize, usize) {
    let phases = phases(storage).await.len();
    look(storage, move |book| {
        let tags = book.events.iter().map(|(_, event)| event.tags.len()).sum();
        let paused = book
            .events
            .iter()
            .map(|(_, event)| event.paused.len())
            .sum();
        (tags, paused, phases)
    })
    .await
}

/// Everything a removal could touch, as text.
async fn dump(storage: &Storage) -> String {
    world(storage).await
}

/// A weekly task for Mondays, due `due`; returns its handle.
async fn weekly(storage: &Storage, title: &str, due: &str) -> String {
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
    create(storage, &new, Some(NOW - 1000)).await.unwrap()
}

/// EV005: the list has exactly the events the pane leaves out, oldest first, with their
/// dates; the day is the one of the zone.
#[tokio::test]
async fn the_list_has_exactly_the_hidden_events() {
    let storage = Storage::in_memory();
    assert_eq!(listed(&storage).await, "");
    let tag = insert_tag(&storage, "t").await;
    let open_tag = insert_tag(&storage, "open").await;
    task(&storage, "Pay", &[&open_tag]).await;
    event(&storage, "Last", "2026-11-01", "2026-11-08", &[&tag]).await;
    event(&storage, "Second", "2026-11-02", "2026-11-07", &[&tag]).await;
    old(&storage, "Open", &[&open_tag]).await;
    let pinned = old(&storage, "Pinned", &[&tag]).await;
    set_pinned(&storage, &View::Event(pinned), true)
        .await
        .unwrap();
    old(&storage, "Third", &[&tag]).await;
    event(&storage, "Next", "2026-12-01", "2026-12-05", &[&tag]).await;
    assert_eq!(listed(&storage).await, "Second Third");
    assert_eq!(pane(&storage).await, "Last Open Pinned Next");
    let first = &old_events(&storage, "UTC", Some(NOW)).await.unwrap()[0];
    assert_eq!(
        (first.start_date.as_str(), first.end_date.as_str()),
        ("2026-11-02", "2026-11-07")
    );
    // In Kiritimati it is the 9th already.
    let ahead = old_events(&storage, "Pacific/Kiritimati", Some(NOW))
        .await
        .unwrap();
    assert_eq!(ahead.len(), 3);
}

/// EV005: removing deletes the events with their tags, pauses and phases and cleans up
/// the tags nothing uses any more. All tasks stay, completed ones too, and so do other
/// events with everything they have.
#[tokio::test]
async fn removing_deletes_the_events_and_keeps_the_tasks() {
    let storage = Storage::in_memory();
    let used_tag = insert_tag(&storage, "used").await;
    let unused_tag = insert_tag(&storage, "unused").await;
    let done = task(&storage, "Pack", &[&used_tag]).await;
    complete_at(&storage, &done, "2026-11-04 10:00+00").await;
    let pause = weekly(&storage, "Water", "2026-12-07").await;
    let one = old(&storage, "One", &[&used_tag, &unused_tag]).await;
    let two = old(&storage, "Two", &[&unused_tag]).await;
    event(&storage, "Next", "2026-12-01", "2026-12-05", &[&used_tag]).await;
    let paused = pause.clone();
    let phased = done.clone();
    change(&storage, move |book| {
        let ids: Vec<String> = book.events.iter().map(|(id, _)| id.to_owned()).collect();
        for id in ids {
            book.events.get_mut(&id).unwrap().paused = vec![paused.clone()];
            let phases = &mut book.tasks.get_mut(&phased).unwrap().phases;
            phases.insert(id, Phase::After);
        }
    })
    .await;
    assert_eq!(links(&storage).await, (4, 3, 3));
    let tasks = async || {
        let mut all = tasks(&storage).await;
        for (_, task) in &mut all {
            task.phases.clear();
        }
        all
    };
    let before = tasks().await;
    // A handle written twice or in capitals is still one event.
    let handles = format!("{one} {two}  {two} {}", one.to_uppercase());
    assert_eq!(remove(&storage, &handles).await.unwrap(), 2);
    assert_eq!(events(&storage).await, "Next");
    assert_eq!(links(&storage).await, (1, 1, 1));
    assert_eq!(tasks().await, before);
    assert_eq!(tag_names(&storage).await, ["used"]);
    assert_eq!(listed(&storage).await, "");
    // The same confirmation again removes nothing and is no error.
    assert_eq!(remove(&storage, &handles).await.unwrap(), 0);
}

/// EV005-A1: an event that is in use again when the removal is confirmed stays, and so
/// does one that became hidden after the page was read.
#[tokio::test]
async fn only_events_that_were_shown_and_are_still_hidden_go() {
    let storage = Storage::in_memory();
    let tag_a = insert_tag(&storage, "a").await;
    let tag_b = insert_tag(&storage, "b").await;
    let again = task(&storage, "again", &[&tag_a]).await;
    complete_at(&storage, &again, "2026-11-04 10:00+00").await;
    let later = task(&storage, "later", &[&tag_b]).await;
    let free = insert_tag(&storage, "free").await;
    old(&storage, "Again", &[&tag_a]).await;
    old(&storage, "Later", &[&tag_b]).await;
    old(&storage, "Plain", &[&free]).await;
    let pin = old(&storage, "Pin", &[&free]).await;
    let shown: Vec<String> = old_events(&storage, "UTC", Some(NOW))
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(listed(&storage).await, "Again Plain Pin");
    // Meanwhile, on another device.
    for (handle, done) in [(&again, false), (&later, true)] {
        set_completed(&storage, handle, done, "", "UTC", Some(NOW))
            .await
            .unwrap();
    }
    set_pinned(&storage, &View::Event(pin), true).await.unwrap();
    assert_eq!(remove(&storage, &shown.join(" ")).await.unwrap(), 1);
    assert_eq!(events(&storage).await, "Again Later Pin");
    assert_eq!(listed(&storage).await, "Later");
}

/// EV005-A3: the handles of a current or pinned event, an old one with an open task, a
/// view, a tag, a task, or nothing at all delete nothing. A malformed handle or more
/// than 100 is refused, also when the others are right; 100 are fine.
#[tokio::test]
async fn other_handles_delete_nothing() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "t").await;
    let free = insert_tag(&storage, "free").await;
    let task = task(&storage, "open", &[&tag]).await;
    let hidden = old(&storage, "Hidden", &[&free]).await;
    let open = old(&storage, "Open", &[&tag]).await;
    let next = event(&storage, "Next", "2026-12-01", "2026-12-05", &[&free]).await;
    let pinned = old(&storage, "Pinned", &[&free]).await;
    set_pinned(&storage, &View::Event(pinned.clone()), true)
        .await
        .unwrap();
    seed_views(&storage, 1).await;
    let view = look(&storage, |book| {
        book.views.iter().next().unwrap().0.to_owned()
    })
    .await;
    let before = dump(&storage).await;
    let all = [&open, &next, &pinned, &view, &tag, &task, UNKNOWN].join(" ");
    for handles in [all.as_str(), "", "  "] {
        assert_eq!(remove(&storage, handles).await.unwrap(), 0, "{handles:?}");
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
        let r = remove(&storage, &bad).await;
        assert_eq!(code(&r), "view_gone", "{bad:.60}");
    }
    assert_eq!(dump(&storage).await, before);
    let most = format!("{hidden}{}", unknown(99));
    assert_eq!(remove(&storage, &most).await.unwrap(), 1);
}

/// EV005-A3: more than 100 handles are refused also when the first ones are repeated.
#[tokio::test]
async fn repeated_handles_do_not_hide_the_rest() {
    let storage = Storage::in_memory();
    let free = insert_tag(&storage, "free").await;
    let hidden = old(&storage, "Hidden", &[&free]).await;
    let many = format!("{hidden} ").repeat(101);
    let r = remove(&storage, &format!("{many} not-a-handle")).await;
    assert_eq!(code(&r), "view_gone");
    assert_eq!(events(&storage).await, "Hidden");
}

/// EV005: removing frees the name and the room under the limit of 100 events.
#[tokio::test]
async fn removing_frees_the_name_and_the_room() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "t").await;
    let trip = old(&storage, "Trip", &[&tag]).await;
    seed_events(&storage, 99).await;
    let form = |name| EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags: &tag,
        pauses: "",
    };
    // The tag is also in use elsewhere, so it outlives the event.
    create_tagged(&storage, "task", &tag, Some(NOW))
        .await
        .unwrap();
    super::backdate(&storage).await;
    edit_tasks(&storage, |task| task.completed_at = Some(clock::now())).await;
    let full = create_event(&storage, &form("Trip"), None).await;
    assert_ne!(code(&full), "ok");
    assert_eq!(remove(&storage, &trip).await.unwrap(), 1);
    let made = create_event(&storage, &form("Trip"), None).await;
    assert_eq!(code(&made), "ok");
}

/// EV005, EV003: a repeating task that an old event had moved gets the same dates,
/// and forgets the same, as when the event is deleted on its own.
#[tokio::test]
async fn moved_tasks_go_back_as_with_delete_event() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "t").await;
    let keep = insert_tag(&storage, "keep").await;
    let mut states = Vec::new();
    for round in ["deleted", "removed"] {
        let moved = weekly(&storage, "Water", "2026-11-02").await;
        let other = weekly(&storage, "Not moved", "2026-11-16").await;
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
            handles.push(create_event(&storage, &form, Some(at)).await.unwrap().id);
        }
        create_tagged(
            &storage,
            "holds the tags",
            &format!("{tag} {keep}"),
            Some(NOW),
        )
        .await
        .unwrap();
        let (holds, _) = task_called(&storage, "holds the tags").await;
        complete_at(&storage, &holds, "now").await;
        let state = || async {
            let mut rows = Vec::new();
            for (_, task) in tasks(&storage).await {
                if let Some(repeat) = task.repeat {
                    let dates = [task.due, task.start, repeat.unpaused_due, repeat.moved_due];
                    let dates = dates.into_iter().flatten().map(|day| format!("{day}|"));
                    rows.push(format!(
                        "{}|{}{}",
                        task.title,
                        dates.collect::<String>(),
                        repeat.active
                    ));
                }
            }
            rows
        };
        assert_eq!(
            state().await[0],
            "Water|2026-11-16|2026-11-02|2026-11-16|true",
            "moved out of all three"
        );
        if round == "deleted" {
            for handle in &handles[..2] {
                delete_event_at(&storage, handle, Some(NOW)).await.unwrap();
            }
        } else {
            assert_eq!(remove(&storage, &handles.join(" ")).await.unwrap(), 2);
        }
        states.push(state().await);
        assert_eq!(events(&storage).await, "Now");
        delete_event_at(&storage, &handles[2], Some(NOW))
            .await
            .unwrap();
        states.push(state().await);
        remove_tasks(&storage).await;
    }
    println!("{states:?}");
    assert_eq!(states[..2], states[2..]);
}

/// EV005-A1: two devices that confirm the same events at once remove each event once; the
/// two answers add up, and both succeed.
#[tokio::test]
async fn two_removals_at_once_remove_each_event_once() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "t").await;
    let mut handles = Vec::new();
    for i in 0..10 {
        handles.push(old(&storage, &format!("e{i}"), &[&tag]).await);
    }
    let forward = handles.join(" ");
    handles.reverse();
    let (a, b) = bounded(async {
        let backward = handles.join(" ");
        tokio::join!(remove(&storage, &forward), remove(&storage, &backward))
    })
    .await;
    assert_eq!(a.unwrap() + b.unwrap(), 10);
    assert_eq!(events(&storage).await, "");
    assert!(tag_names(&storage).await.is_empty());
    assert_eq!(count(&storage).await, 0);
}

/// EV005-A1: the removal uses the owner's day, like the list: on its last day there an
/// event stays, although it is over elsewhere.
#[tokio::test]
async fn the_removal_uses_the_zone() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "t").await;
    let handle = event(&storage, "E", "2026-11-07", "2026-11-07", &[&tag]).await;
    let now = Some(at("2026-11-08 07:59+00"));
    let west = delete_old_events(&storage, &handle, "America/Los_Angeles", now).await;
    assert_eq!(west.unwrap(), 0);
    let utc = delete_old_events(&storage, &handle, "UTC", now).await;
    assert_eq!(utc.unwrap(), 1);
}
