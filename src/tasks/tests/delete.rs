//! Database tests for deleting tasks and undo (TK007) and deleting views and events
//! (VL003), written from `user-stories/TK007-Delete-Tasks.md`,
//! `user-stories/VL003-Delete-View.md`, `design/deleting.md` and `known-gaps.md`
//! AS-58 to AS-60. HTTP checks (Origin, session, status codes, markup) are in
//! `http/delete.rs`.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, active_count, add, bounded, complete_at, count, insert_tag, link, seed,
    seed_completed, tag_count, tag_names,
};
use crate::{
    backup::{check, export::read_task, format, import, v1},
    tasks::{
        custom_views::ViewForm,
        delete::{UNDO_SECS, delete_task, purge_expired, undo_delete_task},
        error::TaskError,
        event_store::{create_event, delete_event},
        events::EventForm,
        recurrence::RecurFields,
        service::{NewTask, create as create_task, set_completed},
        tag_store::MAX_TAGS,
        view_store::{MAX_VIEWS, create_view, delete_view},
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

/// A recurring weekly task due `due` with optional title tags; returns (id, handle).
async fn recurring(pool: &PgPool, title: &str, due: &str) -> (i64, String) {
    let new = NewTask {
        title,
        due,
        start: "",
        tags: "",
        recur: WEEKLY_MON,
        remind: "",
    };
    let id = create_task(pool, &new, Some(NOW)).await.unwrap();
    (id, handle_of(pool, id).await)
}

async fn handle_of(pool: &PgPool, id: i64) -> String {
    sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The backup record of the task with this handle, as JSON text.
async fn record(pool: &PgPool, handle: &str) -> String {
    let id: i64 = sqlx::query_scalar("SELECT id FROM tasks WHERE public_id = $1::uuid")
        .bind(handle)
        .fetch_one(pool)
        .await
        .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    let task = read_task(&mut conn, id).await.unwrap().unwrap();
    serde_json::to_string(&task).unwrap()
}

async fn n(pool: &PgPool, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Number of undo snapshots.
async fn snapshots(pool: &PgPool) -> i64 {
    n(pool, "deleted_tasks").await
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
    pool: &PgPool,
    name: &str,
    start: &str,
    end: &str,
    tags: &str,
    pauses: &str,
) -> String {
    let existing = n(pool, "events").await + n(pool, "views").await;
    create_event(
        pool,
        &form(name, start, end, tags, pauses),
        Some(NOW - 100_000 + 61 * existing),
    )
    .await
    .unwrap()
    .id
}

/// A custom view with a clock that never trips the creation rate.
async fn view(pool: &PgPool, name: &str, tags: &str) -> String {
    let existing = n(pool, "events").await + n(pool, "views").await;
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
    create_view(pool, &f, Some(NOW - 100_000 + 61 * existing))
        .await
        .unwrap()
        .id
}

async fn due_of(pool: &PgPool, handle: &str) -> Option<String> {
    sqlx::query_scalar("SELECT due_date::text FROM tasks WHERE public_id = $1::uuid")
        .bind(handle)
        .fetch_one(pool)
        .await
        .unwrap()
}

// ---------------------------------------------------------------------------
// TK007: delete
// ---------------------------------------------------------------------------

/// TK007: deleting removes the task, its tag links, recurrence and pauses; a tag
/// nothing else uses is removed, a tag that another task, a view or an event uses
/// stays; other tasks are untouched.
#[sqlx::test]
async fn delete_removes_the_task_links_recurrence_pauses_and_orphan_tags(pool: PgPool) {
    let (task_id, task) = recurring(
        &pool,
        "weekly #orphan #shared #inview #inevent",
        "2026-11-09",
    )
    .await;
    let (other, _) = add(&pool, "other", None, None).await;
    let inview = super::tag_handle(&pool, "inview").await;
    let inevent = super::tag_handle(&pool, "inevent").await;
    let shared_id: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE name = 'shared'")
        .fetch_one(&pool)
        .await
        .unwrap();
    link(&pool, other, shared_id).await;
    view(&pool, "V", &inview).await;
    event(&pool, "E", "2026-12-01", "2026-12-02", &inevent, &task).await;
    assert_eq!(n(&pool, "event_pauses").await, 1);
    assert_eq!(n(&pool, "task_recurrence").await, 1);

    let token = delete_task(&pool, &task).await.unwrap();
    assert_eq!(token.len(), 36);
    assert_eq!(count(&pool).await, 1);
    assert_eq!(n(&pool, "task_recurrence").await, 0);
    assert_eq!(n(&pool, "event_pauses").await, 0);
    let gone: i64 = sqlx::query_scalar("SELECT count(*) FROM task_tags WHERE task_id = $1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(gone, 0);
    assert_eq!(tag_names(&pool).await, ["inevent", "inview", "shared"]);
    assert_eq!(snapshots(&pool).await, 1);
    // The other task and the view and the event are untouched.
    assert_eq!(n(&pool, "views").await, 1);
    assert_eq!(n(&pool, "events").await, 1);
    // A second delete of the same handle is task_gone.
    assert_eq!(code(&delete_task(&pool, &task).await), "task_gone");
}

/// TK007: deleting frees room under the 500 active and the 2000 total limits.
#[sqlx::test]
async fn delete_frees_the_active_and_total_limits(pool: PgPool) {
    seed(&pool, 499, "a").await;
    let (_, last) = add(&pool, "last", None, None).await;
    assert_eq!(active_count(&pool).await, 500);
    let attempt = |title: &'static str| {
        let pool = pool.clone();
        async move {
            let new = NewTask {
                title,
                ..Default::default()
            };
            create_task(&pool, &new, None).await.map(|_| ())
        }
    };
    assert_eq!(code(&attempt("x").await), "task_limit");
    delete_task(&pool, &last).await.unwrap();
    attempt("x").await.unwrap();
    assert_eq!(active_count(&pool).await, 500);

    // The total of 2000: 1999 completed plus the 500 active would be too many, so
    // use a fresh set.
    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    seed_completed(&pool, 1999, "c").await;
    let (_, one) = add(&pool, "one", None, None).await;
    assert_eq!(count(&pool).await, 2000);
    assert_eq!(code(&attempt("y").await), "task_total");
    delete_task(&pool, &one).await.unwrap();
    attempt("y").await.unwrap();
    assert_eq!(count(&pool).await, 2000);
}

/// TK007: malformed and unknown handles are `task_gone` and write nothing
/// (including no snapshot); undo tokens the same with `undo_gone`.
#[sqlx::test]
async fn malformed_and_unknown_handles_and_tokens(pool: PgPool) {
    let (_, real) = add(&pool, "keep", None, None).await;
    let token = delete_task(&pool, &real).await.unwrap();
    add(&pool, "keep2", None, None).await;
    let tasks_before = count(&pool).await;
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
        assert_eq!(code(&delete_task(&pool, h).await), "task_gone", "{:.20}", h);
        // A task handle is no token.
        assert_eq!(
            code(&undo_delete_task(&pool, h, None).await),
            "undo_gone",
            "{:.20}",
            h
        );
    }
    assert_eq!(count(&pool).await, tasks_before);
    assert_eq!(snapshots(&pool).await, 1, "only the real snapshot");
    // The real token still works afterwards.
    undo_delete_task(&pool, &token, None).await.unwrap();
}

// ---------------------------------------------------------------------------
// TK007: undo
// ---------------------------------------------------------------------------

/// TK007: undo restores every field with the same handle: title, description,
/// dates, recurrence (with its state), reminder, tags (cleaned-up tags with their
/// old ids) and the pauses of events that still exist.
#[sqlx::test]
async fn undo_restores_every_field_tags_and_pauses(pool: PgPool) {
    let new = NewTask {
        title: "plan trip #alpha #Beta",
        due: "2026-11-23",
        start: "2026-11-20",
        tags: "",
        recur: WEEKLY_MON,
        remind: "09:30",
    };
    let id = create_task(&pool, &new, Some(NOW)).await.unwrap();
    let handle = handle_of(&pool, id).await;
    sqlx::query("UPDATE tasks SET description = 'line one\nline two' WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let alpha = super::tag_handle(&pool, "alpha").await;
    let beta = super::tag_handle(&pool, "Beta").await;
    let ev_alive = event(&pool, "Alive", "2026-12-01", "2026-12-02", &alpha, &handle).await;
    let ev_gone = event(&pool, "Gone", "2026-12-10", "2026-12-11", &beta, &handle).await;
    let before = record(&pool, &handle).await;
    assert!(
        before.contains("line two") && before.contains("09:30"),
        "{before}"
    );

    let token = delete_task(&pool, &handle).await.unwrap();
    // Alpha and Beta are still used by the events; remove the second event so that
    // Beta is cleaned up, and delete the first event's tag usage so alpha stays.
    delete_event(&pool, &ev_gone).await.unwrap();
    assert!(!tag_names(&pool).await.contains(&"Beta".to_owned()));
    undo_delete_task(&pool, &token, None).await.unwrap();

    assert_eq!(record(&pool, &handle).await, before, "same record");
    let tags: Vec<String> = sqlx::query_scalar(
        "SELECT g.public_id::text FROM task_tags tt JOIN tags g ON g.id = tt.tag_id
          ORDER BY g.name",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut want = [alpha.clone(), beta.clone()];
    want.sort();
    let mut tags = tags;
    tags.sort();
    assert_eq!(tags, want, "old ids, Beta re-created");
    let pauses: Vec<String> = sqlx::query_scalar(
        "SELECT e.public_id::text FROM event_pauses p JOIN events e ON e.id = p.event_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        pauses,
        [ev_alive],
        "only the event that still exists pauses it"
    );
    assert_eq!(n(&pool, "task_recurrence").await, 1);
    assert_eq!(snapshots(&pool).await, 0);
}

/// TK007: a completed task comes back completed; a checked recurring task keeps its
/// previous-date state.
#[sqlx::test]
async fn undo_restores_completion(pool: PgPool) {
    let (id, handle) = add(&pool, "done", Some("2026-11-01"), None).await;
    complete_at(&pool, id, "2026-11-02 10:00+00").await;
    let before = record(&pool, &handle).await;
    let token = delete_task(&pool, &handle).await.unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(record(&pool, &handle).await, before);
    assert_eq!(
        super::completed_of(&pool, &handle).await.as_deref(),
        Some("2026-11-02 10:00:00+00")
    );

    let (_, rec) = recurring(&pool, "weekly", "2026-11-09").await;
    set_completed(&pool, &rec, true, "2026-11-09", "UTC", Some(NOW))
        .await
        .unwrap();
    let before = record(&pool, &rec).await;
    let token = delete_task(&pool, &rec).await.unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(record(&pool, &rec).await, before);
}

/// TK007 (AS-60): if the tag name exists again under another id, undo uses that tag
/// (no duplicate, no failure).
#[sqlx::test]
async fn undo_reuses_an_existing_tag_of_the_same_name(pool: PgPool) {
    let new = NewTask {
        title: "t #Same",
        ..Default::default()
    };
    let id = create_task(&pool, &new, Some(NOW)).await.unwrap();
    let handle = handle_of(&pool, id).await;
    let old_tag = super::tag_handle(&pool, "Same").await;
    let token = delete_task(&pool, &handle).await.unwrap();
    assert_eq!(tag_count(&pool).await, 0);
    let (_, fresh) = insert_tag(&pool, "same").await;
    assert_ne!(fresh, old_tag);
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(tag_count(&pool).await, 1);
    let linked: String = sqlx::query_scalar(
        "SELECT g.public_id::text FROM task_tags tt JOIN tags g ON g.id = tt.tag_id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(linked, fresh);
}

/// TK007: a token is single use, also under concurrency: two simultaneous undos
/// restore the task once.
#[sqlx::test]
async fn a_token_is_single_use(pool: PgPool) {
    let (_, handle) = add(&pool, "once", None, None).await;
    let token = delete_task(&pool, &handle).await.unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(
        code(&undo_delete_task(&pool, &token, None).await),
        "undo_gone"
    );
    assert_eq!(count(&pool).await, 1);

    let token = delete_task(&pool, &handle).await.unwrap();
    let (a, b) = bounded(async {
        tokio::join!(
            undo_delete_task(&pool, &token, None),
            undo_delete_task(&pool, &token, None)
        )
    })
    .await;
    let mut codes = [code(&a), code(&b)];
    codes.sort();
    assert_eq!(codes, ["ok", "undo_gone"]);
    assert_eq!(count(&pool).await, 1, "no duplicate");
}

/// TK007: undo works within 60 seconds and is `undo_gone` after; the boundary
/// is exact on the `now` parameter too.
#[sqlx::test]
async fn undo_expires_after_sixty_seconds(pool: PgPool) {
    assert_eq!(UNDO_SECS, 60);
    let (_, a) = add(&pool, "a", None, None).await;
    let (_, b) = add(&pool, "b", None, None).await;
    let (_, c) = add(&pool, "c", None, None).await;
    let ta = delete_task(&pool, &a).await.unwrap();
    let tb = delete_task(&pool, &b).await.unwrap();
    let tc = delete_task(&pool, &c).await.unwrap();
    for (token, age) in [(&ta, "59 seconds"), (&tb, "61 seconds"), (&tc, "1 hour")] {
        sqlx::query("UPDATE deleted_tasks SET deleted_at = now() - $2::text::interval WHERE token = $1::uuid")
            .bind(token)
            .bind(age)
            .execute(&pool)
            .await
            .unwrap();
    }
    assert_eq!(code(&undo_delete_task(&pool, &tb, None).await), "undo_gone");
    assert_eq!(code(&undo_delete_task(&pool, &tc, None).await), "undo_gone");
    assert_eq!(count(&pool).await, 0, "expired snapshots restore nothing");
    undo_delete_task(&pool, &ta, None).await.unwrap();
    assert_eq!(count(&pool).await, 1);

    // The `now` parameter: 5 s after the delete works, 120 s after does not.
    let (_, d) = add(&pool, "d", None, None).await;
    let td = delete_task(&pool, &d).await.unwrap();
    let at: i64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM deleted_at)::bigint FROM deleted_tasks WHERE token = $1::uuid",
    )
    .bind(&td)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        code(&undo_delete_task(&pool, &td, Some(at + 120)).await),
        "undo_gone"
    );
    undo_delete_task(&pool, &td, Some(at + 5))
        .await
        .unwrap_or_else(|e| {
            // The row is gone only on success; a failure would leave it.
            panic!("{e:?}")
        });
}

/// TK007: at 500 active tasks, undo of an active task is `task_limit`, nothing is
/// written and the token stays valid; a completed task still comes back; after room
/// is made the same token works. At 2000 tasks undo is `task_total`.
#[sqlx::test]
async fn undo_respects_the_limits_and_keeps_the_token(pool: PgPool) {
    seed(&pool, 499, "a").await;
    let (_, victim) = add(&pool, "victim", None, None).await;
    let (cid, done) = add(&pool, "done", None, None).await;
    complete_at(&pool, cid, "2026-11-02 10:00+00").await;
    let t_victim = delete_task(&pool, &victim).await.unwrap();
    let t_done = delete_task(&pool, &done).await.unwrap();
    add(&pool, "filler", None, None).await;
    assert_eq!(active_count(&pool).await, 500);
    let before = count(&pool).await;

    assert_eq!(
        code(&undo_delete_task(&pool, &t_victim, None).await),
        "task_limit"
    );
    assert_eq!(count(&pool).await, before);
    assert_eq!(snapshots(&pool).await, 2, "the token stays");
    // A completed task does not count as active.
    undo_delete_task(&pool, &t_done, None).await.unwrap();
    assert_eq!(active_count(&pool).await, 500);
    // Make room, the same token now works.
    let some: String =
        sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE title = 'filler'")
            .fetch_one(&pool)
            .await
            .unwrap();
    delete_task(&pool, &some).await.unwrap();
    undo_delete_task(&pool, &t_victim, None).await.unwrap();
    assert_eq!(active_count(&pool).await, 500);

    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    seed_completed(&pool, 1999, "c").await;
    let (_, x) = add(&pool, "x", None, None).await;
    let tx = delete_task(&pool, &x).await.unwrap();
    add(&pool, "y", None, None).await;
    assert_eq!(count(&pool).await, 2000);
    assert_eq!(
        code(&undo_delete_task(&pool, &tx, None).await),
        "task_total"
    );
    assert_eq!(count(&pool).await, 2000);
}

/// TK007: undo needing a tag at the tag limit is `tag_limit`; nothing is created and
/// the token stays valid.
#[sqlx::test]
async fn undo_at_the_tag_limit_creates_nothing(pool: PgPool) {
    let new = NewTask {
        title: "t #lonely",
        ..Default::default()
    };
    let id = create_task(&pool, &new, Some(NOW)).await.unwrap();
    let handle = handle_of(&pool, id).await;
    let token = delete_task(&pool, &handle).await.unwrap();
    sqlx::query("INSERT INTO tags (name, name_key) SELECT 'x' || g, 'x' || g FROM generate_series(1, $1::bigint) g")
        .bind(MAX_TAGS)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        code(&undo_delete_task(&pool, &token, None).await),
        "tag_limit"
    );
    assert_eq!(count(&pool).await, 0);
    assert_eq!(tag_count(&pool).await, MAX_TAGS);
    assert_eq!(snapshots(&pool).await, 1);
    sqlx::query("DELETE FROM tags WHERE name = 'x1'")
        .execute(&pool)
        .await
        .unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(count(&pool).await, 1);
}

/// TK007 (AS-60): if a task has the old handle again, undo is `undo_gone`, nothing
/// is overwritten and the token stays until it expires.
#[sqlx::test]
async fn undo_over_a_task_with_the_same_handle_is_undo_gone(pool: PgPool) {
    let (_, handle) = add(&pool, "original", None, None).await;
    let token = delete_task(&pool, &handle).await.unwrap();
    sqlx::query("INSERT INTO tasks (public_id, title) VALUES ($1::uuid, 'usurper')")
        .bind(&handle)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        code(&undo_delete_task(&pool, &token, None).await),
        "undo_gone"
    );
    let titles: Vec<String> = sqlx::query_scalar("SELECT title FROM tasks")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(titles, ["usurper"]);
    assert_eq!(snapshots(&pool).await, 1);
}

/// TK007: a tampered snapshot that fails the backup checks is `undo_gone`, not a 500
/// or a partial restore.
#[sqlx::test]
async fn a_corrupt_snapshot_is_undo_gone_and_writes_nothing(pool: PgPool) {
    let (_, handle) = add(&pool, "t", None, None).await;
    let token = delete_task(&pool, &handle).await.unwrap();
    for data in [
        "{}",
        "[]",
        "\"x\"",
        "{\"task\":{\"id\":\"zzz\"},\"tags\":[],\"events\":[]}",
    ] {
        sqlx::query("UPDATE deleted_tasks SET data = $1::text::jsonb")
            .bind(data)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            code(&undo_delete_task(&pool, &token, None).await),
            "undo_gone",
            "{data}"
        );
        assert_eq!(count(&pool).await, 0);
    }
}

/// TK007: the task rate limit does not apply to undo, and a reminder whose time has
/// passed is marked sent (no burst); a future reminder stays due.
#[sqlx::test]
async fn undo_marks_a_passed_reminder_as_sent(pool: PgPool) {
    let (past, past_h) = add(&pool, "past", Some("2026-01-05"), None).await;
    let (future, future_h) = add(&pool, "future", Some("2099-01-05"), None).await;
    for id in [past, future] {
        sqlx::query("UPDATE tasks SET remind_at = '09:00' WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }
    for h in [&past_h, &future_h] {
        let token = delete_task(&pool, h).await.unwrap();
        undo_delete_task(&pool, &token, None).await.unwrap();
    }
    let rows: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT title, reminded_for::text FROM tasks ORDER BY title")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [
            ("future".into(), None),
            ("past".into(), Some("2026-01-05".into()))
        ]
    );
}

// ---------------------------------------------------------------------------
// TK007: purge, restore
// ---------------------------------------------------------------------------

/// TK007-A4: the purge removes snapshots older than 60 seconds only, and no task.
#[sqlx::test]
async fn purge_removes_only_snapshots_older_than_sixty_seconds(pool: PgPool) {
    for (i, age) in [
        "1 second",
        "30 seconds",
        "59 seconds",
        "61 seconds",
        "5 minutes",
        "1 day",
    ]
    .iter()
    .enumerate()
    {
        let (_, h) = add(&pool, &format!("t{i}"), None, None).await;
        let token = delete_task(&pool, &h).await.unwrap();
        sqlx::query("UPDATE deleted_tasks SET deleted_at = now() - $2::text::interval WHERE token = $1::uuid")
            .bind(token)
            .bind(*age)
            .execute(&pool)
            .await
            .unwrap();
    }
    add(&pool, "live", None, None).await;
    assert_eq!(purge_expired(&pool, None).await.unwrap(), 3);
    assert_eq!(snapshots(&pool).await, 3);
    let ages: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM deleted_tasks WHERE deleted_at < now() - interval '60 seconds'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ages, 0);
    assert_eq!(count(&pool).await, 1, "tasks untouched");
    assert_eq!(purge_expired(&pool, None).await.unwrap(), 0);
    // With an injected clock far in the future everything is purged.
    let far: i64 =
        sqlx::query_scalar("SELECT extract(epoch FROM now() + interval '1 hour')::bigint")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(purge_expired(&pool, Some(far)).await.unwrap(), 3);
}

/// TK007 (AS-60): a restore of a backup clears the undo snapshots, so an old
/// token cannot bring a task back over the restored data.
#[sqlx::test]
async fn a_restore_clears_the_undo_snapshots(pool: PgPool) {
    let (_, h) = add(&pool, "t", None, None).await;
    let token = delete_task(&pool, &h).await.unwrap();
    assert_eq!(snapshots(&pool).await, 1);
    let backup = v1::Backup {
        format: format::FORMAT.to_owned(),
        version: format::VERSION,
        ..v1::Backup::default()
    };
    let checked = check::check(&backup, NOW).unwrap();
    import::restore(&pool, &checked).await.unwrap();
    assert_eq!(snapshots(&pool).await, 0);
    assert_eq!(
        code(&undo_delete_task(&pool, &token, None).await),
        "undo_gone"
    );
    assert_eq!(count(&pool).await, 0);
}

/// TK007-A3: many deletes, then every token undone twice in parallel, restore each
/// task exactly once.
#[sqlx::test]
async fn parallel_deletes_and_undos_leave_no_duplicates(pool: PgPool) {
    let mut handles = Vec::new();
    for i in 0..8 {
        handles.push(add(&pool, &format!("t{i}"), None, None).await.1);
    }
    let tokens = bounded(async {
        let mut set = tokio::task::JoinSet::new();
        for h in handles {
            let pool = pool.clone();
            set.spawn(async move { delete_task(&pool, &h).await.unwrap() });
        }
        set.join_all().await
    })
    .await;
    assert_eq!(count(&pool).await, 0);
    let oks = bounded(async {
        let mut set = tokio::task::JoinSet::new();
        for t in tokens {
            for _ in 0..2 {
                let (pool, t) = (pool.clone(), t.clone());
                set.spawn(async move { undo_delete_task(&pool, &t, None).await.is_ok() });
            }
        }
        set.join_all().await
    })
    .await;
    assert_eq!(oks.iter().filter(|ok| **ok).count(), 8);
    assert_eq!(count(&pool).await, 8);
}

// ---------------------------------------------------------------------------
// VL003: delete views and events
// ---------------------------------------------------------------------------

/// A dump of everything the delete functions may touch.
async fn dump(pool: &PgPool) -> String {
    let tasks: Vec<(i64, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT id, due_date::text, start_date::text FROM tasks ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap();
    let counts: (i64, i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM views), (SELECT count(*) FROM view_tags),
                (SELECT count(*) FROM events), (SELECT count(*) FROM event_tags),
                (SELECT count(*) FROM event_pauses), (SELECT count(*) FROM tags),
                (SELECT count(*) FROM task_tags)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    format!("{tasks:?} {counts:?}")
}

/// VL003: deleting a custom view removes it and its tag links, cleans up a tag
/// nothing else uses (keeps a tag a task uses), and makes room under the 20-views
/// limit; tasks are unchanged.
#[sqlx::test]
async fn delete_view_removes_it_its_links_and_frees_the_limit(pool: PgPool) {
    let (task, _) = add(&pool, "task", Some("2026-11-09"), None).await;
    let (used, used_h) = insert_tag(&pool, "used").await;
    link(&pool, task, used).await;
    let (_, lone_h) = insert_tag(&pool, "lone").await;
    let target = view(&pool, "Target", &format!("{used_h} {lone_h}")).await;
    assert_eq!(n(&pool, "view_tags").await, 2);
    delete_view(&pool, &target).await.unwrap();
    assert_eq!(n(&pool, "views").await, 0);
    assert_eq!(n(&pool, "view_tags").await, 0);
    assert_eq!(tag_names(&pool).await, ["used"]);
    assert_eq!(
        due_of_task(&pool, task).await.as_deref(),
        Some("2026-11-09")
    );
    assert_eq!(code(&delete_view(&pool, &target).await), "view_gone");

    for i in 0..MAX_VIEWS {
        view(&pool, &format!("v{i}"), "").await;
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
    assert_eq!(code(&create_view(&pool, &f, at).await), "view_limit");
    let first: String = sqlx::query_scalar("SELECT public_id::text FROM views LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    delete_view(&pool, &first).await.unwrap();
    create_view(&pool, &f, at).await.unwrap();
}

async fn due_of_task(pool: &PgPool, id: i64) -> Option<String> {
    sqlx::query_scalar("SELECT due_date::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// VL003: deleting an event removes it, its tag links and pauses; the name is free
/// again; unused tags go.
#[sqlx::test]
async fn delete_event_removes_it_its_links_and_pauses(pool: PgPool) {
    let (_, h) = recurring(&pool, "w", "2026-11-09").await;
    let (_, tag) = insert_tag(&pool, "evtag").await;
    let ev = event(&pool, "Trip", "2026-12-01", "2026-12-05", &tag, &h).await;
    assert_eq!(
        (n(&pool, "event_tags").await, n(&pool, "event_pauses").await),
        (1, 1)
    );
    delete_event(&pool, &ev).await.unwrap();
    assert_eq!(n(&pool, "events").await, 0);
    assert_eq!(
        (n(&pool, "event_tags").await, n(&pool, "event_pauses").await),
        (0, 0)
    );
    assert!(tag_names(&pool).await.is_empty(), "orphan tag removed");
    assert_eq!(count(&pool).await, 1);
    let (_, again) = insert_tag(&pool, "again").await;
    event(&pool, "Trip", "2026-12-01", "2026-12-05", &again, "").await;
    assert_eq!(code(&delete_event(&pool, &ev).await), "view_gone");
}

/// VL003-A4: deleting an event changes no task date, and a later check no longer
/// skips the event's period (compare `checking_a_paused_task_skips_the_period`).
#[sqlx::test]
async fn deleting_an_event_keeps_dates_and_stops_skipping(pool: PgPool) {
    let (_, kept) = recurring(&pool, "kept", "2026-11-09").await;
    let (_, control) = recurring(&pool, "control", "2026-11-09").await;
    let (_, inside) = recurring(&pool, "inside", "2026-11-16").await;
    let (_, tag) = insert_tag(&pool, "trip").await;
    let ev = event(
        &pool,
        "Trip",
        "2026-11-16",
        "2026-11-22",
        &tag,
        &format!("{kept} {inside}"),
    )
    .await;
    // The creation moved `inside` after the period; `kept` is due before it.
    let moved = due_of(&pool, &inside).await;
    assert_eq!(moved.as_deref(), Some("2026-11-23"));
    let before = dump(&pool).await;
    let tasks_before: Vec<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT due_date::text, start_date::text FROM tasks ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    delete_event(&pool, &ev).await.unwrap();
    let tasks_after: Vec<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT due_date::text, start_date::text FROM tasks ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(tasks_after, tasks_before, "task dates unchanged");
    assert_ne!(dump(&pool).await, before);
    assert_eq!(due_of(&pool, &inside).await, moved);
    for h in [&kept, &control] {
        set_completed(&pool, h, true, "2026-11-09", "UTC", Some(NOW))
            .await
            .unwrap();
        assert_eq!(
            due_of(&pool, h).await.as_deref(),
            Some("2026-11-16"),
            "no skipping"
        );
    }
}

/// VL003-A2: every wrong kind of handle is `view_gone` for both functions and
/// deletes nothing.
#[sqlx::test]
async fn wrong_handles_are_view_gone_and_delete_nothing(pool: PgPool) {
    let (task_id, task) = add(&pool, "task", Some("2026-11-09"), None).await;
    let (tag_id, tag) = insert_tag(&pool, "tagx").await;
    link(&pool, task_id, tag_id).await;
    let v = view(&pool, "View", &tag).await;
    let e = event(&pool, "Event", "2026-12-01", "2026-12-02", &tag, "").await;
    let before = dump(&pool).await;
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
        assert_eq!(code(&delete_view(&pool, h).await), "view_gone", "{:.30}", h);
    }
    for h in &wrong_for_event {
        assert_eq!(
            code(&delete_event(&pool, h).await),
            "view_gone",
            "{:.30}",
            h
        );
    }
    assert_eq!(dump(&pool).await, before);
    // A tag handle never deletes the tag, a task handle never the task.
    assert_eq!(count(&pool).await, 1);
    assert_eq!(tag_count(&pool).await, 1);
}

/// VL003: concurrent deletes of one view delete it once and the second is `view_gone`.
#[sqlx::test]
async fn concurrent_view_deletes_are_safe(pool: PgPool) {
    let v = view(&pool, "V", "").await;
    let (a, b) =
        bounded(async { tokio::join!(delete_view(&pool, &v), delete_view(&pool, &v)) }).await;
    let mut codes = [code(&a), code(&b)];
    codes.sort();
    assert_eq!(codes, ["ok", "view_gone"]);
}

/// TK007: undo of a deleted task keeps all weekdays of its rule.
#[sqlx::test]
async fn undo_keeps_several_weekdays(pool: PgPool) {
    let new = NewTask {
        title: "gym",
        due: "2026-11-09",
        recur: RecurFields {
            weekday: "135",
            ..WEEKLY_MON
        },
        ..Default::default()
    };
    let id = create_task(&pool, &new, Some(NOW)).await.unwrap();
    let handle = handle_of(&pool, id).await;
    let before = record(&pool, &handle).await;
    assert!(before.contains("\"weekdays\":[1,3,5]"), "{before}");
    let token = delete_task(&pool, &handle).await.unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(record(&pool, &handle).await, before);
    let stored: String = sqlx::query_scalar("SELECT weekday FROM task_recurrence")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored, "135");
}

/// TK007: undo of a deleted task keeps the last day of its rule, also of a rule that
/// has ended, which unchecking then brings back.
#[sqlx::test]
async fn undo_keeps_the_last_day(pool: PgPool) {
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
        let id = create_task(&pool, &new, Some(NOW)).await.unwrap();
        let handle = handle_of(&pool, id).await;
        if ended {
            set_completed(&pool, &handle, true, "2026-11-09", "UTC", Some(NOW))
                .await
                .unwrap();
        }
        let before = record(&pool, &handle).await;
        assert!(before.contains("\"until\":\"2026-11-15\""), "{before}");
        assert!(before.contains(&format!("\"active\":{}", !ended)));
        let token = delete_task(&pool, &handle).await.unwrap();
        undo_delete_task(&pool, &token, None).await.unwrap();
        assert_eq!(record(&pool, &handle).await, before);
        if ended {
            set_completed(&pool, &handle, false, "", "UTC", Some(NOW))
                .await
                .unwrap();
            let after = record(&pool, &handle).await;
            assert!(after.contains("\"active\":true"), "{after}");
            assert!(after.contains("\"until\":\"2026-11-15\""), "{after}");
        }
    }
}
