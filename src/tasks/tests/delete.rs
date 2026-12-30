//! Tests for deleting tasks and undo (TK007) and deleting views and events
//! (VL003), written from `user-stories/TK007-Delete-Tasks.md`,
//! `user-stories/VL003-Delete-View.md`, and `design/deleting.md`.
//! HTTP checks (Origin, session, status codes, markup) are in
//! `http/delete.rs`.

use super::snapshot;
use super::{
    NOW, UNKNOWN, active_count, add,
    app::{
        create, create_event, create_view, delete_event, delete_event_at, delete_task, delete_view,
        purge_deleted, set_completed, undo_delete_task,
    },
    bounded, complete_at, count, insert_tag, link, seed, seed_completed, tag_count, tag_names,
};
use crate::auth::tests::data::{
    change, day, due_of, edit_task, look, remove_rows, remove_tasks, task_called, task_titles,
    tasks, time, world,
};
use crate::clock::{self, MINUTE, SECOND};
use crate::tasks::{
    book::records::Task,
    recurrence::{Rule, Weekdays},
    validation::parse_remind_at,
};
use crate::{
    backup::{book::restore, check, format, v1},
    storage::file::Storage,
    tasks::{
        book::{create::NewTask, delete::UNDO_SECS, tags::MAX_TAGS, views::MAX_VIEWS, zone::Zone},
        custom_views::ViewForm,
        error::TaskError,
        events::EventForm,
        recurrence::RecurFields,
    },
};

/// The error code of a result, `"ok"` for success.
fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

const WEEKLY_MON: RecurFields<'static> = RecurFields {
    recur: "weekly",
    n: "",
    unit: "",
    weekday: "1",
    month: "",
    day: "",
    until: "",
};

/// A recurring weekly task due `due` with optional title tags; returns its handle.
async fn recurring(storage: &Storage, title: &str, due: &str) -> String {
    let new = NewTask {
        title,
        due,
        start: "",
        tags: "",
        recur: WEEKLY_MON,
        remind: "",
    };
    create(storage, &new, Some(NOW)).await.unwrap()
}

/// Everything a deleted task comes back with.
async fn record(storage: &Storage, handle: &str) -> Task {
    snapshot(storage, handle).await.at_rest()
}

async fn n(storage: &Storage, what: &str) -> usize {
    let what = what.to_owned();
    look(storage, move |book| match &*what {
        "deleted_tasks" => book.deleted_tasks.len(),
        "events" => book.events.len(),
        "views" => book.views.len(),
        "view_tags" => book.views.iter().map(|(_, view)| view.tags.len()).sum(),
        "event_tags" => book.events.iter().map(|(_, event)| event.tags.len()).sum(),
        "event_pauses" => book
            .events
            .iter()
            .map(|(_, event)| event.paused.len())
            .sum(),
        "rules" => book
            .tasks
            .iter()
            .filter(|(_, task)| task.repeat.is_some())
            .count(),
        _ => panic!("{what}"),
    })
    .await
}

/// Number of undo snapshots.
async fn snapshots(storage: &Storage) -> usize {
    n(storage, "deleted_tasks").await
}

/// Makes the deletion with this token `age` seconds old.
async fn set_age(storage: &Storage, token: &str, age: i64) {
    let token = token.to_owned();
    change(storage, move |book| {
        let deleted = book.deleted_tasks.get_mut(&token).unwrap();
        deleted.deleted_at = clock::now() - age * SECOND;
    })
    .await;
}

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

/// An event with a clock that never trips the creation rate. Returns its handle.
async fn event(
    storage: &Storage,
    name: &str,
    start: &str,
    end: &str,
    tags: &str,
    pauses: &str,
) -> String {
    let existing = n(storage, "events").await + n(storage, "views").await;
    create_event(
        storage,
        &form(name, start, end, tags, pauses),
        Some(NOW - 100_000 + 61 * existing as i64),
    )
    .await
    .unwrap()
    .id
}

/// A custom view with a clock that never trips the creation rate.
async fn view(storage: &Storage, name: &str, tags: &str) -> String {
    let existing = n(storage, "events").await + n(storage, "views").await;
    let f = ViewForm {
        name,
        match_mode: "all",
        tags,
        start_from: "",
        start_to: "",
        due_from: "2026-01-01",
        due_to: "",
        window_basis: "",
        window_days: "",
    };
    create_view(storage, &f, Some(NOW - 100_000 + 61 * existing as i64))
        .await
        .unwrap()
        .id
}

// ---------------------------------------------------------------------------
// TK007: delete
// ---------------------------------------------------------------------------

/// TK007: deleting removes the task, its tag links, recurrence and pauses; a tag
/// nothing else uses is removed, a tag that another task, a view or an event uses
/// stays; other tasks are untouched.
#[tokio::test]
async fn delete_removes_the_task_links_recurrence_pauses_and_orphan_tags() {
    let storage = Storage::in_memory();
    let task = recurring(
        &storage,
        "weekly #orphan #shared #inview #inevent",
        "2026-11-09",
    )
    .await;
    let other = add(&storage, "other", None, None).await;
    let inview = super::tag_handle(&storage, "inview").await;
    let inevent = super::tag_handle(&storage, "inevent").await;
    let shared = super::tag_handle(&storage, "shared").await;
    link(&storage, &other, &shared).await;
    view(&storage, "V", &inview).await;
    event(&storage, "E", "2026-12-01", "2026-12-02", &inevent, &task).await;
    assert_eq!(n(&storage, "event_pauses").await, 1);
    assert_eq!(n(&storage, "rules").await, 1);

    let token = delete_task(&storage, &task).await.unwrap();
    assert_eq!(token.len(), 36);
    assert_eq!(count(&storage).await, 1);
    assert_eq!(n(&storage, "rules").await, 0);
    assert_eq!(n(&storage, "event_pauses").await, 0);

    assert_eq!(tag_names(&storage).await, ["inevent", "inview", "shared"]);
    assert_eq!(snapshots(&storage).await, 1);
    // The other task and the view and the event are untouched.
    assert_eq!(n(&storage, "views").await, 1);
    assert_eq!(n(&storage, "events").await, 1);
    // A second delete of the same handle is task_gone.
    assert_eq!(code(&delete_task(&storage, &task).await), "task_gone");
}

/// TK007: deleting frees room under the 500 active and the 2000 total limits.
#[tokio::test]
async fn delete_frees_the_active_and_total_limits() {
    let storage = Storage::in_memory();
    seed(&storage, 499, "a").await;
    let last = add(&storage, "last", None, None).await;
    assert_eq!(active_count(&storage).await, 500);
    let attempt = |title: &'static str| {
        let storage = storage.clone();
        async move {
            let new = NewTask {
                title,
                ..Default::default()
            };
            create(&storage, &new, None).await.map(|_| ())
        }
    };
    assert_eq!(code(&attempt("x").await), "task_limit");
    delete_task(&storage, &last).await.unwrap();
    attempt("x").await.unwrap();
    assert_eq!(active_count(&storage).await, 500);

    // The total of 2000: 1999 completed plus the 500 active would be too many, so
    // use a fresh set.
    remove_tasks(&storage).await;
    seed_completed(&storage, 1999, "c").await;
    let one = add(&storage, "one", None, None).await;
    assert_eq!(count(&storage).await, 2000);
    assert_eq!(code(&attempt("y").await), "task_total");
    delete_task(&storage, &one).await.unwrap();
    attempt("y").await.unwrap();
    assert_eq!(count(&storage).await, 2000);
}

/// TK007: malformed and unknown handles are `task_gone` and write nothing
/// (including no snapshot); undo tokens the same with `undo_gone`.
#[tokio::test]
async fn malformed_and_unknown_handles_and_tokens() {
    let storage = Storage::in_memory();
    let real = add(&storage, "keep", None, None).await;
    let token = delete_task(&storage, &real).await.unwrap();
    add(&storage, "keep2", None, None).await;
    let tasks_before = count(&storage).await;
    let mut junk: Vec<String> = vec![
        String::new(),
        " ".into(),
        "1".into(),
        "0".into(),
        "null".into(),
        "' OR 1=1 --".into(),
        "x'; DROP TABLE tasks; --".into(),
        "%".into(),
        "*".into(),
        UNKNOWN.into(),
        "A".repeat(1_000_000),
        "\0".into(),
        format!("{UNKNOWN} "),
        format!("{{{UNKNOWN}}}"),
        "00000000000040008000000000000000".into(),
    ];
    junk.push(real.clone()); // the deleted task's handle again
    for h in &junk {
        assert_eq!(
            code(&delete_task(&storage, h).await),
            "task_gone",
            "{:.20}",
            h
        );
        // A task handle is no token.
        assert_eq!(
            code(&undo_delete_task(&storage, h, None).await),
            "undo_gone",
            "{:.20}",
            h
        );
    }
    assert_eq!(count(&storage).await, tasks_before);
    assert_eq!(snapshots(&storage).await, 1, "only the real snapshot");
    // The real token still works afterwards.
    undo_delete_task(&storage, &token, None).await.unwrap();
}

// ---------------------------------------------------------------------------
// TK007: undo
// ---------------------------------------------------------------------------

/// TK007: undo restores every field with the same handle: title, description,
/// dates, recurrence (with its state), reminder, tags (cleaned-up tags with their
/// old ids) and the pauses of events that still exist.
#[tokio::test]
async fn undo_restores_every_field_tags_and_pauses() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "plan trip #alpha #Beta",
        due: "2026-11-23",
        start: "2026-11-20",
        tags: "",
        recur: WEEKLY_MON,
        remind: "09:30",
    };
    let id = create(&storage, &new, Some(NOW)).await.unwrap();
    let handle = id;
    edit_task(&storage, &handle, |task| {
        task.description = Some("line one\nline two".into());
    })
    .await;
    let alpha = super::tag_handle(&storage, "alpha").await;
    let beta = super::tag_handle(&storage, "Beta").await;
    let ev_alive = event(
        &storage,
        "Alive",
        "2026-12-01",
        "2026-12-02",
        &alpha,
        &handle,
    )
    .await;
    let ev_gone = event(&storage, "Gone", "2026-12-10", "2026-12-11", &beta, &handle).await;
    let before = record(&storage, &handle).await;
    assert_eq!(
        before.description.as_deref(),
        Some(
            "line one
line two"
        )
    );
    assert_eq!(before.remind_at.unwrap().to_string(), "09:30");

    let token = delete_task(&storage, &handle).await.unwrap();
    // Alpha and Beta are still used by the events; remove the second event so that
    // Beta is cleaned up, and delete the first event's tag usage so alpha stays.
    delete_event(&storage, &ev_gone).await.unwrap();
    assert!(!tag_names(&storage).await.contains(&"Beta".to_owned()));
    undo_delete_task(&storage, &token, None).await.unwrap();

    assert_eq!(record(&storage, &handle).await, before, "same record");
    let tags = snapshot(&storage, &handle).await.tags;
    let mut want = [alpha.clone(), beta.clone()];
    want.sort();
    let mut tags = tags;
    tags.sort();
    assert_eq!(tags, want, "old ids, Beta re-created");
    let paused = handle.clone();
    let pauses = look(&storage, move |book| {
        let events = book.events.iter();
        let events = events.filter(|(_, event)| event.paused.contains(&paused));
        events.map(|(id, _)| id.to_owned()).collect::<Vec<_>>()
    })
    .await;
    assert_eq!(
        pauses,
        [ev_alive],
        "only the event that still exists pauses it"
    );
    assert_eq!(n(&storage, "rules").await, 1);
    assert_eq!(snapshots(&storage).await, 0);
}

/// TK007: a completed task comes back completed; a checked recurring task keeps its
/// previous-date state.
#[tokio::test]
async fn undo_restores_completion() {
    let storage = Storage::in_memory();
    let handle = add(&storage, "done", Some("2026-11-01"), None).await;
    complete_at(&storage, &handle, "2026-11-02 10:00+00").await;
    let before = record(&storage, &handle).await;
    let token = delete_task(&storage, &handle).await.unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(record(&storage, &handle).await, before);
    assert_eq!(
        super::completed_of(&storage, &handle).await,
        Some(time("2026-11-02 10:00:00Z"))
    );

    let rec = recurring(&storage, "weekly", "2026-11-09").await;
    set_completed(&storage, &rec, true, "2026-11-09", "UTC", Some(NOW))
        .await
        .unwrap();
    let before = record(&storage, &rec).await;
    let token = delete_task(&storage, &rec).await.unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(record(&storage, &rec).await, before);
}

/// TK007: if the tag name exists again under another &handle, undo uses that tag
/// (no duplicate, no failure).
#[tokio::test]
async fn undo_reuses_an_existing_tag_of_the_same_name() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "t #Same",
        ..Default::default()
    };
    let id = create(&storage, &new, Some(NOW)).await.unwrap();
    let handle = id;
    let old_tag = super::tag_handle(&storage, "Same").await;
    let token = delete_task(&storage, &handle).await.unwrap();
    assert_eq!(tag_count(&storage).await, 0);
    let fresh = insert_tag(&storage, "same").await;
    assert_ne!(fresh, old_tag);
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(tag_count(&storage).await, 1);
    assert_eq!(snapshot(&storage, &handle).await.tags, [fresh]);
}

/// TK007: a token is single use, also under concurrency: two simultaneous undos
/// restore the task once.
#[tokio::test]
async fn a_token_is_single_use() {
    let storage = Storage::in_memory();
    let handle = add(&storage, "once", None, None).await;
    let token = delete_task(&storage, &handle).await.unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(
        code(&undo_delete_task(&storage, &token, None).await),
        "undo_gone"
    );
    assert_eq!(count(&storage).await, 1);

    let token = delete_task(&storage, &handle).await.unwrap();
    let (a, b) = bounded(async {
        tokio::join!(
            undo_delete_task(&storage, &token, None),
            undo_delete_task(&storage, &token, None)
        )
    })
    .await;
    let mut codes = [code(&a), code(&b)];
    codes.sort();
    assert_eq!(codes, ["ok", "undo_gone"]);
    assert_eq!(count(&storage).await, 1, "no duplicate");
}

/// TK007: undo works within 60 seconds and is `undo_gone` after; the boundary
/// is exact on the `now` parameter too.
#[tokio::test]
async fn undo_expires_after_sixty_seconds() {
    let storage = Storage::in_memory();
    assert_eq!(UNDO_SECS, 60);
    let a = add(&storage, "a", None, None).await;
    let b = add(&storage, "b", None, None).await;
    let c = add(&storage, "c", None, None).await;
    let ta = delete_task(&storage, &a).await.unwrap();
    let tb = delete_task(&storage, &b).await.unwrap();
    let tc = delete_task(&storage, &c).await.unwrap();
    for (token, age) in [(&ta, 59), (&tb, 61), (&tc, 3600)] {
        set_age(&storage, token, age).await;
    }
    assert_eq!(
        code(&undo_delete_task(&storage, &tb, None).await),
        "undo_gone"
    );
    assert_eq!(
        code(&undo_delete_task(&storage, &tc, None).await),
        "undo_gone"
    );
    assert_eq!(
        count(&storage).await,
        0,
        "expired snapshots restore nothing"
    );
    undo_delete_task(&storage, &ta, None).await.unwrap();
    assert_eq!(count(&storage).await, 1);

    // The `now` parameter: 5 s after the delete works, 120 s after does not.
    let d = add(&storage, "d", None, None).await;
    let td = delete_task(&storage, &d).await.unwrap();
    let at = clock::now() / SECOND;
    assert_eq!(
        code(&undo_delete_task(&storage, &td, Some(at + 120)).await),
        "undo_gone"
    );
    undo_delete_task(&storage, &td, Some(at + 5))
        .await
        .unwrap_or_else(|e| {
            // The row is gone only on success; a failure would leave it.
            panic!("{e:?}")
        });
}

/// TK007: at 500 active tasks, undo of an active task is `task_limit`, nothing is
/// written and the token stays valid; a completed task still comes back; after room
/// is made the same token works. At 2000 tasks undo is `task_total`.
#[tokio::test]
async fn undo_respects_the_limits_and_keeps_the_token() {
    let storage = Storage::in_memory();
    seed(&storage, 499, "a").await;
    let victim = add(&storage, "victim", None, None).await;
    let done = add(&storage, "done", None, None).await;
    complete_at(&storage, &done, "2026-11-02 10:00+00").await;
    let t_victim = delete_task(&storage, &victim).await.unwrap();
    let t_done = delete_task(&storage, &done).await.unwrap();
    add(&storage, "filler", None, None).await;
    assert_eq!(active_count(&storage).await, 500);
    let before = count(&storage).await;

    assert_eq!(
        code(&undo_delete_task(&storage, &t_victim, None).await),
        "task_limit"
    );
    assert_eq!(count(&storage).await, before);
    assert_eq!(snapshots(&storage).await, 2, "the token stays");
    // A completed task does not count as active.
    undo_delete_task(&storage, &t_done, None).await.unwrap();
    assert_eq!(active_count(&storage).await, 500);
    // Make room, the same token now works.
    let some = task_called(&storage, "filler").await.0;
    delete_task(&storage, &some).await.unwrap();
    undo_delete_task(&storage, &t_victim, None).await.unwrap();
    assert_eq!(active_count(&storage).await, 500);

    remove_tasks(&storage).await;
    seed_completed(&storage, 1999, "c").await;
    let x = add(&storage, "x", None, None).await;
    let tx = delete_task(&storage, &x).await.unwrap();
    add(&storage, "y", None, None).await;
    assert_eq!(count(&storage).await, 2000);
    assert_eq!(
        code(&undo_delete_task(&storage, &tx, None).await),
        "task_total"
    );
    assert_eq!(count(&storage).await, 2000);
}

/// TK007: undo needing a tag at the tag limit is `tag_limit`; nothing is created and
/// the token stays valid.
#[tokio::test]
async fn undo_at_the_tag_limit_creates_nothing() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "t #lonely",
        ..Default::default()
    };
    let id = create(&storage, &new, Some(NOW)).await.unwrap();
    let handle = id;
    let token = delete_task(&storage, &handle).await.unwrap();
    super::tags::seed_tags(&storage, MAX_TAGS, "x").await;
    assert_eq!(
        code(&undo_delete_task(&storage, &token, None).await),
        "tag_limit"
    );
    assert_eq!(count(&storage).await, 0);
    assert_eq!(tag_count(&storage).await, MAX_TAGS as usize);
    assert_eq!(snapshots(&storage).await, 1);
    remove_rows(&storage, |book| &mut book.tags, |tag| tag.name == "x1").await;
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(count(&storage).await, 1);
}

/// TK007: if a task has the old handle again, undo is `undo_gone`, nothing
/// is overwritten and the token stays until it expires.
#[tokio::test]
async fn undo_over_a_task_with_the_same_handle_is_undo_gone() {
    let storage = Storage::in_memory();
    let handle = add(&storage, "original", None, None).await;
    let token = delete_task(&storage, &handle).await.unwrap();
    let (id, usurper) = (
        handle.clone(),
        Task {
            title: "usurper".into(),
            ..Task::default()
        },
    );
    change(&storage, move |book| book.tasks.insert(&id, usurper)).await;
    assert_eq!(
        code(&undo_delete_task(&storage, &token, None).await),
        "undo_gone"
    );
    let titles = task_titles(&storage).await;
    assert_eq!(titles, ["usurper"]);
    assert_eq!(snapshots(&storage).await, 1);
}

/// TK007: the task rate limit does not apply to undo, and a reminder whose time has
/// passed is marked sent (no burst); a future reminder stays due.
#[tokio::test]
async fn undo_marks_a_passed_reminder_as_sent() {
    let storage = Storage::in_memory();
    let past_h = add(&storage, "past", Some("2026-01-05"), None).await;
    let future_h = add(&storage, "future", Some("2099-01-05"), None).await;
    for id in [&past_h, &future_h] {
        edit_task(&storage, id, |task| {
            task.remind_at = parse_remind_at("09:00").unwrap()
        })
        .await;
    }
    for h in [&past_h, &future_h] {
        let token = delete_task(&storage, h).await.unwrap();
        undo_delete_task(&storage, &token, None).await.unwrap();
    }
    let rows = tasks(&storage).await.into_iter();
    let mut rows: Vec<_> = rows
        .map(|(_, task)| (task.title, task.reminded_for))
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        [
            ("future".into(), None),
            ("past".into(), Some(day("2026-01-05")))
        ]
    );
}

// ---------------------------------------------------------------------------
// TK007: purge, restore
// ---------------------------------------------------------------------------

/// TK007-A4: the purge removes snapshots older than 60 seconds only, and no task.
#[tokio::test]
async fn purge_removes_only_snapshots_older_than_sixty_seconds() {
    let storage = Storage::in_memory();
    for (i, age) in [1, 30, 59, 61, 300, 86_400].into_iter().enumerate() {
        let h = add(&storage, &format!("t{i}"), None, None).await;
        let token = delete_task(&storage, &h).await.unwrap();
        set_age(&storage, &token, age).await;
    }
    add(&storage, "live", None, None).await;
    assert_eq!(purge_deleted(&storage, None).await.unwrap(), 3);
    assert_eq!(snapshots(&storage).await, 3);
    let ages = look(&storage, |book| {
        let deleted = book.deleted_tasks.iter();
        deleted
            .filter(|(_, row)| row.deleted_at < clock::now() - MINUTE)
            .count()
    })
    .await;
    assert_eq!(ages, 0);
    assert_eq!(count(&storage).await, 1, "tasks untouched");
    assert_eq!(purge_deleted(&storage, None).await.unwrap(), 0);
    // With an injected clock far in the future everything is purged.
    let far = clock::now() / SECOND + 3600;
    assert_eq!(purge_deleted(&storage, Some(far)).await.unwrap(), 3);
}

/// TK007: a restore of a backup clears the undo snapshots, so an old
/// token cannot bring a task back over the restored data.
#[tokio::test]
async fn a_restore_clears_the_undo_snapshots() {
    let storage = Storage::in_memory();
    let h = add(&storage, "t", None, None).await;
    let token = delete_task(&storage, &h).await.unwrap();
    assert_eq!(snapshots(&storage).await, 1);
    let backup = v1::Backup {
        format: format::FORMAT.to_owned(),
        version: format::VERSION,
        ..v1::Backup::default()
    };
    let checked = check::check(&backup, NOW).unwrap();
    let restored = storage.write(move |tx| restore(tx, &checked, Zone::or_utc(None).now()));
    restored.await.unwrap();
    assert_eq!(snapshots(&storage).await, 0);
    assert_eq!(
        code(&undo_delete_task(&storage, &token, None).await),
        "undo_gone"
    );
    assert_eq!(count(&storage).await, 0);
}

/// TK007-A3: many deletes, then every token undone twice in parallel, restore each
/// task exactly once.
#[tokio::test]
async fn parallel_deletes_and_undos_leave_no_duplicates() {
    let storage = Storage::in_memory();
    let mut handles = Vec::new();
    for i in 0..8 {
        handles.push(add(&storage, &format!("t{i}"), None, None).await);
    }
    let tokens = bounded(async {
        let mut set = tokio::task::JoinSet::new();
        for h in handles {
            let storage = storage.clone();
            set.spawn(async move { delete_task(&storage, &h).await.unwrap() });
        }
        set.join_all().await
    })
    .await;
    assert_eq!(count(&storage).await, 0);
    let oks = bounded(async {
        let mut set = tokio::task::JoinSet::new();
        for t in tokens {
            for _ in 0..2 {
                let (storage, t) = (storage.clone(), t.clone());
                set.spawn(async move { undo_delete_task(&storage, &t, None).await.is_ok() });
            }
        }
        set.join_all().await
    })
    .await;
    assert_eq!(oks.iter().filter(|ok| **ok).count(), 8);
    assert_eq!(count(&storage).await, 8);
}

// ---------------------------------------------------------------------------
// VL003: delete views and events
// ---------------------------------------------------------------------------

/// A dump of everything the delete functions may touch.
async fn dump(storage: &Storage) -> String {
    world(storage).await
}

/// VL003: deleting a custom view removes it and its tag links, cleans up a tag
/// nothing else uses (keeps a tag a task uses), and makes room under the 20-views
/// limit; tasks are unchanged.
#[tokio::test]
async fn delete_view_removes_it_its_links_and_frees_the_limit() {
    let storage = Storage::in_memory();
    let task = add(&storage, "task", Some("2026-11-09"), None).await;
    let used_h = insert_tag(&storage, "used").await;
    link(&storage, &task, &used_h).await;
    let lone_h = insert_tag(&storage, "lone").await;
    let target = view(&storage, "Target", &format!("{used_h} {lone_h}")).await;
    assert_eq!(n(&storage, "view_tags").await, 2);
    delete_view(&storage, &target).await.unwrap();
    assert_eq!(n(&storage, "views").await, 0);
    assert_eq!(n(&storage, "view_tags").await, 0);
    assert_eq!(tag_names(&storage).await, ["used"]);
    assert_eq!(due_of(&storage, &task).await.as_deref(), Some("2026-11-09"));
    assert_eq!(code(&delete_view(&storage, &target).await), "view_gone");

    for i in 0..MAX_VIEWS {
        view(&storage, &format!("v{i}"), "").await;
    }
    let f = ViewForm {
        name: "one too many",
        match_mode: "all",
        tags: "",
        start_from: "",
        start_to: "",
        due_from: "2026-01-01",
        due_to: "",
        window_basis: "",
        window_days: "",
    };
    let at = Some(NOW + 10_000);
    assert_eq!(code(&create_view(&storage, &f, at).await), "view_limit");
    let first = look(&storage, |book| {
        book.views.iter().next().unwrap().0.to_owned()
    })
    .await;
    delete_view(&storage, &first).await.unwrap();
    create_view(&storage, &f, at).await.unwrap();
}

/// VL003: deleting an event removes it, its tag links and pauses; the name is free
/// again; unused tags go.
#[tokio::test]
async fn delete_event_removes_it_its_links_and_pauses() {
    let storage = Storage::in_memory();
    let h = recurring(&storage, "w", "2026-11-09").await;
    let tag = insert_tag(&storage, "evtag").await;
    let ev = event(&storage, "Trip", "2026-12-01", "2026-12-05", &tag, &h).await;
    assert_eq!(
        (
            n(&storage, "event_tags").await,
            n(&storage, "event_pauses").await
        ),
        (1, 1)
    );
    delete_event(&storage, &ev).await.unwrap();
    assert_eq!(n(&storage, "events").await, 0);
    assert_eq!(
        (
            n(&storage, "event_tags").await,
            n(&storage, "event_pauses").await
        ),
        (0, 0)
    );
    assert!(tag_names(&storage).await.is_empty(), "orphan tag removed");
    assert_eq!(count(&storage).await, 1);
    let again = insert_tag(&storage, "again").await;
    event(&storage, "Trip", "2026-12-01", "2026-12-05", &again, "").await;
    assert_eq!(code(&delete_event(&storage, &ev).await), "view_gone");
}

/// VL003-A4: deleting an event moves only the task back that the event had moved
/// (EV003; more in `edit_event.rs`), and a later check no longer skips the event's
/// period (compare `checking_a_paused_task_skips_the_period`).
#[tokio::test]
async fn deleting_an_event_moves_its_tasks_back_and_stops_skipping() {
    let storage = Storage::in_memory();
    let kept = recurring(&storage, "kept", "2026-11-09").await;
    let control = recurring(&storage, "control", "2026-11-09").await;
    let inside = recurring(&storage, "inside", "2026-11-16").await;
    let tag = insert_tag(&storage, "trip").await;
    let ev = event(
        &storage,
        "Trip",
        "2026-11-16",
        "2026-11-22",
        &tag,
        &format!("{kept} {inside}"),
    )
    .await;
    // The creation moved `inside` after the period; `kept` is due before it.
    let moved = due_of(&storage, &inside).await;
    assert_eq!(moved.as_deref(), Some("2026-11-23"));
    delete_event_at(&storage, &ev, Some(NOW)).await.unwrap();
    assert_eq!(
        due_of(&storage, &inside).await.as_deref(),
        Some("2026-11-16")
    );
    for h in [&kept, &control] {
        assert_eq!(due_of(&storage, h).await.as_deref(), Some("2026-11-09"));
    }
    for h in [&kept, &control] {
        set_completed(&storage, h, true, "2026-11-09", "UTC", Some(NOW))
            .await
            .unwrap();
        assert_eq!(
            due_of(&storage, h).await.as_deref(),
            Some("2026-11-16"),
            "no skipping"
        );
    }
}

/// VL003-A2: every wrong kind of handle is `view_gone` for both functions and
/// deletes nothing.
#[tokio::test]
async fn wrong_handles_are_view_gone_and_delete_nothing() {
    let storage = Storage::in_memory();
    let task = add(&storage, "task", Some("2026-11-09"), None).await;
    let tag = insert_tag(&storage, "tagx").await;
    link(&storage, &task, &tag).await;
    let v = view(&storage, "View", &tag).await;
    let e = event(&storage, "Event", "2026-12-01", "2026-12-02", &tag, "").await;
    let before = dump(&storage).await;
    let mut wrong_for_view: Vec<String> = vec![
        "today".into(),
        "tomorrow".into(),
        "all".into(),
        format!("tag:{tag}"),
        format!("custom:{v}"),
        format!("event:{e}"),
        tag.clone(),
        task.clone(),
        e.clone(),
        UNKNOWN.into(),
        String::new(),
        "1".into(),
        "' OR 1=1 --".into(),
        "%".into(),
        "*".into(),
        "A".repeat(100_000),
        "\0".into(),
    ];
    let wrong_for_event: Vec<String> = {
        let mut w = wrong_for_view.clone();
        w.retain(|s| s != &e);
        w.push(v.clone());
        w
    };
    wrong_for_view.retain(|s| s != &v);
    wrong_for_view.push(e.clone());
    for h in &wrong_for_view {
        assert_eq!(
            code(&delete_view(&storage, h).await),
            "view_gone",
            "{:.30}",
            h
        );
    }
    for h in &wrong_for_event {
        assert_eq!(
            code(&delete_event(&storage, h).await),
            "view_gone",
            "{:.30}",
            h
        );
    }
    assert_eq!(dump(&storage).await, before);
    // A tag handle never deletes the tag, a task handle never the task.
    assert_eq!(count(&storage).await, 1);
    assert_eq!(tag_count(&storage).await, 1);
}

/// VL003: concurrent deletes of one view delete it once and the second is `view_gone`.
#[tokio::test]
async fn concurrent_view_deletes_are_safe() {
    let storage = Storage::in_memory();
    let v = view(&storage, "V", "").await;
    let (a, b) =
        bounded(async { tokio::join!(delete_view(&storage, &v), delete_view(&storage, &v)) }).await;
    let mut codes = [code(&a), code(&b)];
    codes.sort();
    assert_eq!(codes, ["ok", "view_gone"]);
}

/// TK007: undo of a deleted task keeps all weekdays of its rule.
#[tokio::test]
async fn undo_keeps_several_weekdays() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "gym",
        due: "2026-11-09",
        recur: RecurFields {
            weekday: "135",
            ..WEEKLY_MON
        },
        ..Default::default()
    };
    let id = create(&storage, &new, Some(NOW)).await.unwrap();
    let handle = id;
    let before = record(&storage, &handle).await;
    let gym = Weekdays::parse("135").unwrap();
    let rule = before.repeat.as_ref().unwrap().rule;
    assert_eq!(rule, Rule::Weekly { weekdays: gym });
    let token = delete_task(&storage, &handle).await.unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(record(&storage, &handle).await, before);
}

/// TK007: undo of a deleted task keeps the last day of its rule, also of a rule that
/// has ended, which unchecking then brings back.
#[tokio::test]
async fn undo_keeps_the_last_day() {
    let storage = Storage::in_memory();
    for ended in [false, true] {
        let new = NewTask {
            title: "course",
            due: "2026-11-09",
            recur: RecurFields {
                until: "2026-11-15",
                ..WEEKLY_MON
            },
            ..Default::default()
        };
        let id = create(&storage, &new, Some(NOW)).await.unwrap();
        let handle = id;
        if ended {
            set_completed(&storage, &handle, true, "2026-11-09", "UTC", Some(NOW))
                .await
                .unwrap();
        }
        let before = record(&storage, &handle).await;
        let repeat = before.repeat.as_ref().unwrap();
        assert_eq!(repeat.until, Some(day("2026-11-15")));
        assert_eq!(repeat.active, !ended);
        let token = delete_task(&storage, &handle).await.unwrap();
        undo_delete_task(&storage, &token, None).await.unwrap();
        assert_eq!(record(&storage, &handle).await, before);
        if ended {
            set_completed(&storage, &handle, false, "", "UTC", Some(NOW))
                .await
                .unwrap();
            let after = record(&storage, &handle).await.repeat.unwrap();
            assert_eq!((after.active, after.until), (true, Some(day("2026-11-15"))));
        }
    }
}
