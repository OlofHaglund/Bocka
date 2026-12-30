//! Tests for hiding old events (EV004, `design/events.md` "Old events"): which
//! events the list leaves out of the pane. "Now" is [`NOW`] (2026-11-08 12:00 UTC)
//! unless a test says otherwise. The pages are in `http/old_events.rs`.

use super::snapshot;
use crate::auth::tests::data::{change, day, edit_rows, edit_task, edit_tasks, look, seed_events};
use crate::clock;
use crate::tasks::book::{new_handle, records::Task};
use std::time::Duration;
use std::time::Instant;

use super::{
    NOW, add,
    app::{
        add_task_tag, create, create_event, delete_task, get_event, list, remove_task_tag,
        set_completed, set_pinned, undo_delete_task,
    },
    at, complete_at, create_tagged, insert_tag, link, tag_handle,
    views::code,
};
use crate::{
    storage::file::Storage,
    tasks::{
        api::{PinnedItem, TaskList},
        book::create::NewTask,
        events::EventForm,
        recurrence::RecurFields,
        views::View,
    },
};

/// Creates an event from `start` to `end` with the given tag handles, with a clock that
/// keeps the creation rate out of the way; returns its handle.
pub(super) async fn event(
    storage: &Storage,
    name: &str,
    start: &str,
    end: &str,
    tags: &[&str],
) -> String {
    let existing = look(storage, |book| book.events.len()).await as i64;
    let form = EventForm {
        name,
        start,
        end,
        tags: &tags.join(" "),
        pauses: "",
    };
    create_event(storage, &form, Some(NOW - 100_000 + 61 * existing))
        .await
        .unwrap()
        .id
}

/// An event of last week, over since 2026-11-05.
pub(super) async fn old(storage: &Storage, name: &str, tags: &[&str]) -> String {
    event(storage, name, "2026-11-01", "2026-11-05", tags).await
}

/// An open task with these tags (linked directly); returns its handle.
pub(super) async fn task(storage: &Storage, title: &str, tags: &[&str]) -> String {
    let made = add(storage, title, None, None).await;
    for tag in tags {
        link(storage, &made, tag).await;
    }
    made
}

/// The list of `view` in `zone` at `now`.
async fn listed(storage: &Storage, view: View, zone: &str, now: i64) -> TaskList {
    list(storage, view, zone, Some(now)).await.unwrap()
}

/// The names of the events of a list, in order.
fn names(list: &TaskList) -> Vec<&str> {
    list.events.iter().map(|e| e.name.as_str()).collect()
}

/// The events the pane lists at [`NOW`] in UTC, joined with spaces.
pub(super) async fn pane(storage: &Storage) -> String {
    names(&listed(storage, View::Today, "UTC", NOW).await).join(" ")
}

/// Everything stored about events.
async fn stored(storage: &Storage) -> Vec<String> {
    look(storage, |book| {
        let events = book.events.iter();
        events.map(|event| format!("{event:?}")).collect()
    })
    .await
}

/// EV004: an event that is over is left out when it has no tasks or only completed ones;
/// with an open task, on its last day or later, it is listed. Listing changes nothing.
#[tokio::test]
async fn only_old_events_without_open_tasks_are_hidden() {
    let storage = Storage::in_memory();
    let mut tag = Vec::new();
    for name in ["empty", "done", "half", "last", "next"] {
        tag.push(insert_tag(&storage, name).await);
    }
    let done = task(&storage, "done", &[&tag[1]]).await;
    complete_at(&storage, done, "2026-11-04 10:00+00").await;
    let half = task(&storage, "half done", &[&tag[2]]).await;
    complete_at(&storage, half, "2026-11-04 10:00+00").await;
    task(&storage, "half open", &[&tag[2]]).await;
    task(&storage, "no tag", &[]).await;
    old(&storage, "Empty", &[&tag[0]]).await;
    old(&storage, "Done", &[&tag[1]]).await;
    old(&storage, "Half", &[&tag[2]]).await;
    event(
        &storage,
        "Yesterday",
        "2026-11-01",
        "2026-11-07",
        &[&tag[0]],
    )
    .await;
    event(&storage, "Last", "2026-11-01", "2026-11-08", &[&tag[3]]).await;
    event(&storage, "Next", "2026-12-01", "2026-12-05", &[&tag[4]]).await;
    let before = stored(&storage).await;
    assert_eq!(pane(&storage).await, "Half Last Next");
    assert_eq!(stored(&storage).await, before);
}

/// EV004-A1: the day is the owner's, not the server's: an event is listed until its last
/// day is over in the list's zone, west and east of UTC, around midnight.
#[tokio::test]
async fn the_last_day_ends_at_the_owners_midnight() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "t").await;
    event(&storage, "E", "2026-11-08", "2026-11-08", &[&tag]).await;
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
        let last = listed(&storage, View::All, zone, at(last)).await;
        assert_eq!(
            (last.today.as_str(), names(&last)),
            ("2026-11-08", vec!["E"])
        );
        let over = listed(&storage, View::All, zone, at(over)).await;
        assert_eq!((over.today.as_str(), names(&over).len()), ("2026-11-09", 0));
    }
}

/// EV004-A1: an open task counts through a sub tag of the event's tag at any level, but
/// not through a parent tag or a tag that only starts with the same letters.
#[tokio::test]
async fn sub_tags_count_and_look_alikes_do_not() {
    let storage = Storage::in_memory();
    for (i, title) in ["one #Deep/x/y", "two #ab", "three #p_q/x", "four #up"]
        .into_iter()
        .enumerate()
    {
        create_tagged(&storage, title, "", Some(NOW - 1000 + i as i64))
            .await
            .unwrap();
    }
    let sub = create_tagged(&storage, "done #up/sub", "", Some(NOW))
        .await
        .unwrap();
    complete_at(&storage, sub, "2026-11-08 10:00+00").await;
    insert_tag(&storage, "a").await;
    // `_` is a plain character: `pxq` is another tag than `p_q`.
    insert_tag(&storage, "pxq").await;
    for (event, tag) in [
        ("Deep", "Deep"),
        ("Middle", "Deep/x"),
        ("A", "a"),
        ("Up", "up/sub"),
        ("Plain", "p_q"),
        ("Other", "pxq"),
    ] {
        old(&storage, event, &[&tag_handle(&storage, tag).await]).await;
    }
    assert_eq!(pane(&storage).await, "Deep Middle Plain");
}

/// EV004: events with several tags and tasks with several tags: one open task through
/// any of the tags keeps the event, and only once.
#[tokio::test]
async fn any_of_several_tags_keeps_the_event() {
    let storage = Storage::in_memory();
    let ha = insert_tag(&storage, "a").await;
    let hb = insert_tag(&storage, "b").await;
    let hc = insert_tag(&storage, "c").await;
    let both = task(&storage, "a and b", &[&ha, &hb]).await;
    let second = task(&storage, "b and c", &[&hb, &hc]).await;
    old(&storage, "AB", &[&ha, &hb]).await;
    old(&storage, "C", &[&hc]).await;
    assert_eq!(pane(&storage).await, "AB C");
    complete_at(&storage, second, "2026-11-08 10:00+00").await;
    assert_eq!(pane(&storage).await, "AB");
    complete_at(&storage, both, "2026-11-08 10:00+00").await;
    assert_eq!(pane(&storage).await, "");
}

/// EV004: an open task of two old events keeps both until it is done. One that is also
/// part of an event that is not over keeps neither, until that event is over too.
#[tokio::test]
async fn a_shared_task_counts_once_no_current_event_has_it() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "trip").await;
    let extra = insert_tag(&storage, "extra").await;
    let handle = task(&storage, "Pack", &[&tag]).await;
    old(&storage, "First", &[&tag]).await;
    old(&storage, "Second", &[&tag, &extra]).await;
    assert_eq!(pane(&storage).await, "First Second");
    // The new &tag is on its last day today.
    event(&storage, "Now", "2026-11-07", "2026-11-08", &[&tag]).await;
    assert_eq!(pane(&storage).await, "Now");
    // A day later it is over, so the task is left over from all three.
    let later = listed(&storage, View::All, "UTC", NOW + 86_400).await;
    assert_eq!(names(&later), ["First", "Second", "Now"]);
    // An event that has not started yet counts as not over.
    event(&storage, "Next", "2026-12-01", "2026-12-05", &[&tag]).await;
    let later = listed(&storage, View::All, "UTC", NOW + 86_400).await;
    assert_eq!(names(&later), ["Next"]);
    set_completed(&storage, &handle, true, "", "UTC", Some(NOW))
        .await
        .unwrap();
    let later = listed(&storage, View::All, "UTC", at("2027-01-01 12:00+00")).await;
    assert!(names(&later).is_empty(), "{:?}", names(&later));
}

/// EV004: a task that only the old event has still counts when another task is shared
/// with a current event.
#[tokio::test]
async fn a_task_of_its_own_keeps_the_old_event() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "trip").await;
    let rome_tag = insert_tag(&storage, "rome").await;
    task(&storage, "shared", &[&tag, &rome_tag]).await;
    let own = task(&storage, "Send the photos", &[&rome_tag]).await;
    old(&storage, "Rome", &[&rome_tag]).await;
    event(&storage, "Next", "2026-12-01", "2026-12-05", &[&tag]).await;
    assert_eq!(pane(&storage).await, "Rome Next");
    complete_at(&storage, own, "2026-11-08 10:00+00").await;
    assert_eq!(pane(&storage).await, "Next");
}

/// EV004: a repeating task does not keep the event, checked or not. When its rule has
/// ended it is a completed task; an open task whose rule was removed counts.
#[tokio::test]
async fn repeating_tasks_do_not_keep_the_event() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "t").await;
    let id = create(
        &storage,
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
    let handle = id;
    old(&storage, "E", &[&tag]).await;
    assert_eq!(pane(&storage).await, "");
    // Checked: it moves on to the last time, 2026-11-09, then it is done for good.
    for due in ["2026-11-02", "2026-11-09"] {
        set_completed(&storage, &handle, true, due, "UTC", Some(NOW))
            .await
            .unwrap();
        assert_eq!(pane(&storage).await, "", "{due} checked");
    }
    let ended = snapshot(&storage, &handle).await;
    let (done, active) = (ended.completed_at.is_some(), ended.repeat.unwrap().active);
    assert_eq!((done, active), (true, false), "the rule has ended");
    edit_task(&storage, &handle, |task| task.repeat = None).await;
    set_completed(&storage, &handle, false, "", "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(pane(&storage).await, "E");
}

/// EV004-A1: everything that gives the event an open task brings it back at once:
/// unchecking, undoing a delete, tagging a task, a new task.
#[tokio::test]
async fn an_open_task_brings_the_event_back() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "t").await;
    let handle = task(&storage, "Pack", &[&tag]).await;
    old(&storage, "E", &[&tag]).await;
    let check = |done: bool| set_completed(&storage, &handle, done, "", "UTC", Some(NOW));
    assert_eq!(pane(&storage).await, "E");
    check(true).await.unwrap();
    assert_eq!(pane(&storage).await, "");
    check(false).await.unwrap();
    assert_eq!(pane(&storage).await, "E");

    let undo = delete_task(&storage, &handle).await.unwrap();
    assert_eq!(pane(&storage).await, "");
    undo_delete_task(&storage, &undo, None).await.unwrap();
    assert_eq!(pane(&storage).await, "E");

    remove_task_tag(&storage, &handle, &tag).await.unwrap();
    assert_eq!(pane(&storage).await, "");
    add_task_tag(&storage, &handle, "t/sub", Some(NOW))
        .await
        .unwrap();
    assert_eq!(pane(&storage).await, "E");
    check(true).await.unwrap();
    assert_eq!(pane(&storage).await, "");
    create_tagged(&storage, "One more", &tag, Some(NOW))
        .await
        .unwrap();
    assert_eq!(pane(&storage).await, "E");
}

/// EV004: a pinned event stays in the pane's lists; unpinned, it is hidden.
#[tokio::test]
async fn a_pinned_event_stays_until_it_is_unpinned() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "t").await;
    let handle = old(&storage, "E", &[&tag]).await;
    let view = View::Event(handle.clone());
    set_pinned(&storage, &view, true).await.unwrap();
    let l = listed(&storage, View::Today, "UTC", NOW).await;
    assert_eq!(names(&l), ["E"]);
    assert!(
        matches!(&l.pinned[..], [PinnedItem::Event(e)] if e.id == handle),
        "{:?}",
        l.pinned
    );
    set_pinned(&storage, &view, false).await.unwrap();
    let l = listed(&storage, View::Today, "UTC", NOW).await;
    assert!(names(&l).is_empty() && l.pinned.is_empty());
}

/// EV004: a hidden event can still be opened, with its tasks, and is in the pane while it
/// is shown, also when its link is written in capitals; another hidden one is not.
#[tokio::test]
async fn the_open_event_is_in_the_pane() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "t").await;
    let done = task(&storage, "Pack", &[&tag]).await;
    complete_at(&storage, done, "2026-11-08 10:00+00").await;
    let handle = old(&storage, "E", &[&tag]).await;
    old(&storage, "Other", &[&tag]).await;
    for raw in [handle.clone(), handle.to_uppercase()] {
        let l = listed(&storage, View::parse(&format!("event:{raw}")), "UTC", NOW).await;
        assert_eq!(l.view, format!("event:{handle}"));
        assert_eq!(names(&l), ["E"]);
        assert_eq!(l.event.unwrap().name, "E");
        assert_eq!(l.completed.len(), 1);
    }
    // A tag view is not the event, also not with the same tag.
    let l = listed(&storage, View::Tag(tag), "UTC", NOW).await;
    assert!(names(&l).is_empty());
    assert_eq!(get_event(&storage, &handle).await.unwrap().name, "E");
}

/// EV004: a hidden event keeps its name and counts towards the limit of 100.
#[tokio::test]
async fn hidden_events_keep_their_name_and_their_place() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "t").await;
    old(&storage, "Trip", &[&tag]).await;
    let form = |name| EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags: &tag,
        pauses: "",
    };
    let same = create_event(&storage, &form("trip"), Some(NOW)).await;
    let taken = code(&same);
    assert_ne!(taken, "ok");
    seed_events(&storage, 99).await;
    make_old(&storage).await;
    assert_eq!(pane(&storage).await, "");
    let more = create_event(&storage, &form("One more"), Some(NOW)).await;
    let full = code(&more);
    assert_ne!(full, "ok");
    assert_ne!(full, taken);
}

/// Makes every event end on 2026-11-05.
async fn make_old(storage: &Storage) {
    edit_rows(
        storage,
        |book| &mut book.events,
        |event| {
            (event.start, event.end) = (day("2026-11-01"), day("2026-11-05"));
        },
    )
    .await;
}

/// EV004-A2: at the limits (100 old events with 10 tags each, 500 open tasks with 10 tags)
/// the list answers in a small part of the time allowed here, and nothing is hidden;
/// with all tasks done, everything is.
#[tokio::test]
async fn the_list_is_quick_at_the_limits() {
    let storage = Storage::in_memory();
    seed_events(&storage, 100).await;
    make_old(&storage).await;
    change(&storage, |book| {
        // 10 main tags with 9 sub tags each, so the events' tags match through prefixes.
        let names = (0..10).flat_map(|m| {
            let subs = (1..10).map(move |s| format!("m{m}/s{s}"));
            std::iter::once(format!("m{m}")).chain(subs)
        });
        let names: Vec<String> = names.collect();
        // Ten at a time, with two minutes between them for the rate limit.
        let some = |(k, names): (usize, &[String])| {
            let at = k as i64 * 2 * crate::clock::MINUTE;
            book.find_or_create_tags(names, at).unwrap()
        };
        let tags: Vec<String> = names.chunks(10).enumerate().flat_map(some).collect();
        let main: Vec<String> = tags.iter().step_by(10).cloned().collect();
        let events: Vec<String> = book.events.iter().map(|(id, _)| id.to_owned()).collect();
        for id in events {
            book.events.get_mut(&id).unwrap().tags = main.clone();
        }
        for n in 0..500 {
            let task = Task {
                title: format!("t{n}"),
                tags: tags.iter().skip(n % 10).step_by(10).cloned().collect(),
                created_at: 1,
                ..Task::default()
            };
            book.tasks.insert(&new_handle("test", "").unwrap(), task);
        }
    })
    .await;
    let start = Instant::now();
    let l = listed(&storage, View::Today, "UTC", NOW).await;
    let took = start.elapsed();
    println!("100 old events, 500 open tasks: {took:?}");
    assert_eq!(l.events.len(), 100);
    assert!(took < Duration::from_secs(20), "{took:?}");
    edit_tasks(&storage, |task| task.completed_at = Some(clock::now())).await;
    assert_eq!(pane(&storage).await, "");
}
