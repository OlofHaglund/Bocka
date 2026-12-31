//! Tests for the order of the tasks (TK017, `design/task-model.md` "Order"): moving in views,
//! event views and lists of subtasks, new tasks, tasks of the same moment and many moves to
//! the same place. HTTP checks are in `http/order.rs`, two devices in `sync/tests/merging.rs`,
//! backups in `backup/tests/order.rs`, and dropping and the context menu in
//! `scripts/browser-test.py`.

use super::{
    NOW, add,
    app::{
        create_event, delete_task, get_detail, list, move_task, save_event_as_template, set_phase,
        undo_delete_task,
    },
    complete_at, create, link,
    subtasks::{at_now, dump, sub, sub_titles, top},
    tag_handle, titles_in_order,
};
use crate::{
    auth::tests::data::{add_many, add_task, change, look, task, tasks},
    clock::{self, DAY, MINUTE, SECOND},
    storage::file::Storage,
    tasks::{
        book::{Book, Moment, records::Task, zone::Zone},
        events::EventForm,
        views::View,
    },
};

/// The titles of the open tasks of `view`, from the top.
async fn shown(storage: &Storage, view: View) -> Vec<String> {
    let (rows, _) = at_now(storage, view).await;
    rows.into_iter().map(|row| row.title).collect()
}

/// Moves a task right above another row of a view, where the newest is first, or below it.
async fn put(storage: &Storage, task: &str, other: &str, above: bool) {
    move_task(storage, task, other, above, None).await.unwrap();
}

/// The handles of the open tasks in All, from the top.
fn all_ids(book: &Book) -> Vec<String> {
    let zone = Zone::or_utc(None);
    let now = Moment {
        at: NOW * SECOND,
        calendar: &zone,
    };
    let list = book.list(&View::All, now);
    list.active.into_iter().map(|row| row.id).collect()
}

/// What a move must do, on a plain list: `task` goes right above `other`, or below it.
fn put_in(list: &mut Vec<String>, task: &str, other: &str, above: bool) {
    if task != other {
        list.retain(|id| id != task);
        let at = list.iter().position(|id| id == other).unwrap();
        list.insert(at + usize::from(!above), task.to_owned());
    }
}

/// The handles of `n` tasks created at the times `at(i)`.
async fn tasks_at(
    storage: &Storage,
    n: i64,
    parent: Option<&str>,
    at: impl Fn(i64) -> i64 + Send + 'static,
) -> Vec<String> {
    let parent = parent.map(str::to_owned);
    let make = move |i| Task {
        title: format!("task {i}"),
        parent: parent.clone(),
        created_at: at(i),
        ..Task::default()
    };
    add_many(storage, n, make).await
}

/// TK017: a moved task is right above or below the other one in every view, also where tasks
/// between them are hidden, and the rest keep their order.
#[tokio::test]
async fn a_moved_task_is_next_to_the_other_in_every_view() {
    let storage = Storage::in_memory();
    super::insert_tag(&storage, "T").await;
    let tag = tag_handle(&storage, "T").await;
    // 1, 3 and 5 are in the view of the tag, 1, 2 and 5 in Today.
    let mut ids = Vec::new();
    for n in 1..=6 {
        let due = [1, 2, 5].contains(&n).then_some("2026-11-08");
        let id = add(&storage, &n.to_string(), due, None).await;
        if n % 2 == 1 {
            link(&storage, &id, &tag).await;
        }
        ids.push(id);
    }
    let views = [View::All, View::Tag(tag), View::Today];
    let assert_shown = async |expected: [&[&str]; 3], what: &str| {
        for (view, expected) in views.iter().zip(expected) {
            assert_eq!(
                shown(&storage, view.clone()).await,
                expected,
                "{what}, {view:?}"
            );
        }
    };
    assert_shown(
        [
            &["6", "5", "4", "3", "2", "1"],
            &["5", "3", "1"],
            &["5", "2", "1"],
        ],
        "at first",
    )
    .await;
    // Below 5 in the view of the tag; 4 is between them in All only.
    put(&storage, &ids[0], &ids[4], false).await;
    assert_shown(
        [
            &["6", "5", "1", "4", "3", "2"],
            &["5", "1", "3"],
            &["5", "1", "2"],
        ],
        "1 below 5",
    )
    .await;
    put(&storage, &ids[1], &ids[4], true).await;
    assert_shown(
        [
            &["6", "2", "5", "1", "4", "3"],
            &["5", "1", "3"],
            &["2", "5", "1"],
        ],
        "2 above 5",
    )
    .await;
    // To both ends.
    put(&storage, &ids[2], &ids[5], true).await;
    put(&storage, &ids[4], &ids[3], false).await;
    assert_shown(
        [
            &["3", "6", "2", "1", "4", "5"],
            &["3", "1", "5"],
            &["2", "1", "5"],
        ],
        "3 to the top and 5 to the bottom",
    )
    .await;
}

/// When the task with a number was created, after the first moment.
type Time = fn(i64) -> i64;

/// TK017: random moves give the same as on a plain list, whatever the times of creation: a
/// second apart, a microsecond, all the same, or in groups. Nothing but the places changes,
/// they stay where a backup accepts them, and a new task is above all.
#[tokio::test]
async fn random_moves_are_like_those_on_a_plain_list() {
    let start = clock::now() - DAY;
    let times: [(&str, Time); 5] = [
        ("a second apart", |i| i * SECOND),
        ("a microsecond apart", |i| i),
        ("the same moment", |_| 0),
        ("groups of the same moment", |i| i / 7 * 2),
        ("groups a millisecond apart", |i| i / 5 * 1000 + i % 2),
    ];
    for (what, time) in times {
        let storage = Storage::in_memory();
        tasks_at(&storage, 40, None, move |i| start + time(i)).await;
        change(&storage, move |book| {
            let mut expected = all_ids(book);
            let plain = |book: &Book| -> Vec<(String, Task)> {
                let tasks = book.tasks.iter().map(|(id, task)| {
                    let position = None;
                    (
                        id.to_owned(),
                        Task {
                            position,
                            ..task.clone()
                        },
                    )
                });
                tasks.collect()
            };
            let before = plain(book);
            // A fixed sequence that looks random.
            let mut state = 7_u64;
            let mut random = |below: usize| {
                state = state.wrapping_mul(6_364_136_223_846_793_005) + 1_442_695_040_888_963;
                (state >> 33) as usize % below
            };
            for step in 0..600 {
                let ids = expected.clone();
                let (task, above) = (&ids[random(40)], random(2) == 0);
                // Often the same few places.
                let below = [40, 3][random(2)];
                let other = &ids[random(below)];
                // Moves take a while: here 5 seconds each, the last one just before now.
                let now = clock::now() - (600 - step) * 5 * SECOND;
                book.move_task(task, other, above, now).unwrap();
                put_in(&mut expected, task, other, above);
                assert_eq!(all_ids(book), expected, "{what}, step {step}");
                let mut places = book.tasks.iter().filter_map(|(_, task)| task.position);
                assert!(places.all(|at| (start - DAY..=now).contains(&at)));
            }
            assert_eq!(plain(book), before, "{what}: only places change");
        })
        .await;
        let id = create(&storage, "new", "", "", None).await.unwrap();
        assert_eq!(look(&storage, all_ids).await[0], id, "{what}");
    }
}

/// TK017: a hundred moves between the same two tasks, more than there is room for by halving,
/// keep every other task in order; so do as many to the top and to the bottom.
#[tokio::test]
async fn many_moves_to_the_same_place() {
    for (other, above) in [(4, false), (4, true), (0, true), (9, false)] {
        let storage = Storage::in_memory();
        let start = clock::now() - DAY;
        tasks_at(&storage, 10, None, move |i| start + i * SECOND).await;
        change(&storage, move |book| {
            let mut expected = all_ids(book);
            let other = expected[other].clone();
            for step in 0..100 {
                // The one that is the farthest away.
                let at = expected.iter().position(|id| *id == other).unwrap();
                let from = if at < 5 { 9 } else { 0 };
                let task = expected[from].clone();
                book.move_task(&task, &other, above, clock::now()).unwrap();
                put_in(&mut expected, &task, &other, above);
                assert_eq!(all_ids(book), expected, "step {step}");
            }
        })
        .await;
    }
}

/// TK017-A3: a move between tasks of the same moment only touches those without room, and
/// the next move there touches one task.
#[tokio::test]
async fn a_move_without_room_makes_room_once() {
    let storage = Storage::in_memory();
    let start = clock::now() - DAY;
    // 100 tasks of one moment, and ten that are seconds newer.
    tasks_at(&storage, 110, None, move |i| {
        start + (i - 100).max(0) * SECOND
    })
    .await;
    change(&storage, |book| {
        let places = |book: &Book| -> Vec<Option<i64>> {
            book.tasks.iter().map(|(_, task)| task.position).collect()
        };
        let ids = all_ids(book);
        for (from, most) in [(109, 60), (108, 1), (0, 1)] {
            let before = places(book);
            // Row 60 is in the middle of those of the same moment.
            book.move_task(&ids[from], &ids[60], true, clock::now())
                .unwrap();
            let after = places(book);
            let changed = before.iter().zip(&after).filter(|(a, b)| a != b).count();
            assert!((1..=most).contains(&changed), "{changed} of {most}");
        }
        let expected: Vec<&String> = [&ids[1..60], &ids[109..], &ids[108..109], &ids[..1]]
            .concat()
            .into_iter()
            .chain(ids[60..108].iter().cloned())
            .map(|id| ids.iter().find(|other| **other == id).unwrap())
            .collect();
        assert_eq!(all_ids(book).iter().collect::<Vec<_>>(), expected);
    })
    .await;
}

/// TK017: subtasks change places within their parent, in the list and in its detail view, and
/// no other row does. A new subtask comes last.
#[tokio::test]
async fn subtasks_change_places_within_their_parent() {
    let storage = Storage::in_memory();
    let other = add(&storage, "other", None, None).await;
    let parent = add(&storage, "parent", None, None).await;
    let mut ids = Vec::new();
    for (n, title) in (1..).zip(["a", "b", "c", "d"]) {
        ids.push(sub(&storage, &parent, title, n).await);
    }
    let assert_order = async |expected: &[&str]| {
        let (rows, _) = at_now(&storage, View::All).await;
        assert_eq!(titles_in_order(&rows), ["parent", "other"]);
        assert_eq!(sub_titles(top(&rows, &parent)), expected);
        let detail = get_detail(&storage, &parent).await.unwrap();
        let titles: Vec<String> = detail.subtasks.into_iter().map(|s| s.title).collect();
        assert_eq!(titles, expected);
    };
    // The oldest subtask is first, so the older side is above.
    for (task, next, newer, expected) in [
        (3, 0, false, ["d", "a", "b", "c"]),
        (0, 2, true, ["d", "b", "c", "a"]),
        (2, 1, false, ["d", "c", "b", "a"]),
        (1, 2, true, ["d", "c", "b", "a"]),
    ] {
        move_task(&storage, &ids[task], &ids[next], newer, None)
            .await
            .unwrap();
        assert_order(&expected).await;
    }
    super::app::create_subtask(&storage, &parent, "e", None)
        .await
        .unwrap();
    assert_order(&["d", "c", "b", "a", "e"]).await;
    // Moving the parent takes them along.
    put(&storage, &parent, &other, false).await;
    let (rows, _) = at_now(&storage, View::All).await;
    assert_eq!(titles_in_order(&rows), ["other", "parent"]);
    assert_eq!(sub_titles(top(&rows, &parent)), ["d", "c", "b", "a", "e"]);
}

/// TK017: a move between subtasks of the same moment keeps the others in order.
#[tokio::test]
async fn subtasks_of_the_same_moment_keep_their_order() {
    let storage = Storage::in_memory();
    let parent = add(&storage, "parent", None, None).await;
    let start = clock::now() - DAY;
    tasks_at(&storage, 6, Some(&parent), move |_| start).await;
    let handles = async || {
        let (rows, _) = at_now(&storage, View::All).await;
        let subtasks = top(&rows, &parent).subtasks.iter();
        subtasks.map(|row| row.id.clone()).collect::<Vec<_>>()
    };
    let mut expected = handles().await;
    let (task, other) = (expected[5].clone(), expected[2].clone());
    move_task(&storage, &task, &other, false, None)
        .await
        .unwrap();
    put_in(&mut expected, &task, &other, true);
    assert_eq!(handles().await, expected);
}

/// TK017: a new task is above all others, also right after moves to the top, and one that
/// was never moved has no place.
#[tokio::test]
async fn a_new_task_is_on_top() {
    let storage = Storage::in_memory();
    let start = clock::now() - DAY;
    let old = tasks_at(&storage, 3, None, move |i| start + i * SECOND).await;
    for n in 0..5 {
        let first = look(&storage, all_ids).await.remove(0);
        put(&storage, &old[n % 2], &first, true).await;
        let new = create(&storage, &format!("new {n}"), "", "", None).await;
        let new = new.unwrap();
        assert_eq!(look(&storage, all_ids).await[0], new, "{n}");
        assert_eq!(task(&storage, &new).await.position, None);
    }
}

/// TK017: moving a task next to itself, or to where it is, changes nothing that is seen; the
/// first writes nothing at all.
#[tokio::test]
async fn a_move_to_the_same_place_changes_nothing() {
    let storage = Storage::in_memory();
    let mut ids = Vec::new();
    for title in ["c", "b", "a"] {
        ids.push(add(&storage, title, None, None).await);
    }
    let before = dump(&storage).await;
    for newer in [true, false] {
        for id in &ids {
            move_task(&storage, id, id, newer, None).await.unwrap();
        }
    }
    assert_eq!(dump(&storage).await, before);
    put(&storage, &ids[1], &ids[2], false).await;
    put(&storage, &ids[1], &ids[0], true).await;
    assert_eq!(shown(&storage, View::All).await, ["a", "b", "c"]);
}

/// TK017: deleting and its undo bring a moved task back to its place; completed tasks are
/// sorted by when they were checked.
#[tokio::test]
async fn deleting_and_completed_tasks() {
    let storage = Storage::in_memory();
    let mut ids = Vec::new();
    for title in ["d", "c", "b", "a"] {
        ids.push(add(&storage, title, None, None).await);
    }
    put(&storage, &ids[0], &ids[3], false).await;
    assert_eq!(shown(&storage, View::All).await, ["a", "d", "b", "c"]);
    let token = delete_task(&storage, &ids[0]).await.unwrap();
    assert_eq!(shown(&storage, View::All).await, ["a", "b", "c"]);
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(shown(&storage, View::All).await, ["a", "d", "b", "c"]);
    complete_at(&storage, &ids[0], "2026-11-08 09:00+00").await;
    complete_at(&storage, &ids[3], "2026-11-08 10:00+00").await;
    put(&storage, &ids[0], &ids[3], true).await;
    let (active, completed) = at_now(&storage, View::All).await;
    assert_eq!(titles_in_order(&active), ["b", "c"]);
    assert_eq!(titles_in_order(&completed), ["a", "d"]);
}

/// TK017: a move in a phase of an event view, where a task of another phase is in between,
/// keeps the phases, and a template of the event has the order of the view, also of subtasks.
#[tokio::test]
async fn event_views_and_their_templates_have_the_order() {
    let storage = Storage::in_memory();
    super::insert_tag(&storage, "Trip").await;
    let tag = tag_handle(&storage, "Trip").await;
    let form = EventForm {
        name: "Holiday",
        start: "2026-12-20",
        end: "2026-12-26",
        tags: &tag,
        pauses: "",
    };
    let event = create_event(&storage, &form, Some(NOW)).await.unwrap().id;
    let mut ids = Vec::new();
    for title in ["pack", "swim", "book", "ski", "plan"] {
        let id = add(&storage, title, None, None).await;
        link(&storage, &id, &tag).await;
        if title.starts_with('s') {
            set_phase(&storage, &id, &event, "during").await.unwrap();
        }
        ids.push(id);
    }
    let shoes = sub(&storage, &ids[0], "shoes", 1).await;
    let socks = sub(&storage, &ids[0], "socks", 2).await;
    let in_phases = async || {
        let view = View::Event(event.clone());
        let rows = list(&storage, view, "UTC", Some(NOW)).await.unwrap().active;
        let of = |phase: &str| -> Vec<String> {
            let rows = rows.iter().filter(|r| r.phase.as_deref() == Some(phase));
            rows.map(|r| r.title.clone()).collect()
        };
        (of("before"), of("during"))
    };
    let expect = |before: [&str; 3], during: [&str; 2]| {
        (
            before.map(str::to_owned).to_vec(),
            during.map(str::to_owned).to_vec(),
        )
    };
    let now = in_phases().await;
    assert_eq!(now, expect(["plan", "book", "pack"], ["ski", "swim"]));
    put(&storage, &ids[0], &ids[2], true).await;
    put(&storage, &ids[1], &ids[3], true).await;
    move_task(&storage, &socks, &shoes, false, None)
        .await
        .unwrap();
    let now = in_phases().await;
    assert_eq!(now, expect(["plan", "pack", "book"], ["swim", "ski"]));

    let saved = save_event_as_template(&storage, &event, Some(NOW + 1000)).await;
    let saved = saved.unwrap().tasks;
    let lines = |phase: &str| -> Vec<String> {
        let lines = saved.iter().filter(|line| line.phase.as_str() == phase);
        lines.map(|line| line.text.clone()).collect()
    };
    assert_eq!(
        lines("before"),
        ["plan", "pack", "socks", "shoes", "book"],
        "{saved:?}"
    );
    assert_eq!(lines("during"), ["swim", "ski"]);
}

/// TK017-A1: a task that a backup has put up to a day ahead stays there for that time only,
/// and moves around it stay where a backup accepts them. The same for the lowest place.
#[tokio::test]
async fn moves_next_to_the_ends_of_what_a_backup_accepts() {
    let storage = Storage::in_memory();
    let now = clock::now();
    let at = |title: &str, position| Task {
        title: title.into(),
        created_at: now - MINUTE,
        position: Some(position),
        ..Task::default()
    };
    let high = add_task(&storage, at("high", now + DAY)).await;
    let low = add_task(&storage, at("low", MINUTE)).await;
    let a = add(&storage, "a", None, None).await;
    let b = add(&storage, "b", None, None).await;
    assert_eq!(shown(&storage, View::All).await, ["high", "b", "a", "low"]);
    put(&storage, &a, &high, true).await;
    put(&storage, &b, &low, false).await;
    assert_eq!(shown(&storage, View::All).await, ["a", "high", "low", "b"]);
    let end = clock::now() + DAY;
    for (_, task) in tasks(&storage).await {
        assert!((0..=end).contains(&task.position.unwrap()), "{task:?}");
    }
}
