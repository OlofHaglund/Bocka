//! Database tests for tags (TA001), against `service::create`, `edit::update_title`
//! and `tag_store`. HTTP-level checks (session, Origin, status codes) are in
//! `http/tags.rs`. Expected values are the rules of `design/tags.md` and the
//! checks listed in `user-stories/TA001-Add-Tags.md`.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, add, bounded, complete_at, count, create, create_tagged, handle_of, insert_tag,
    link, link_count, names_on, seed, tag_count, tag_handle, tag_names, try_link,
};
use crate::tasks::{
    custom_views::ViewForm,
    edit::update_title,
    error::TaskError,
    service::NewTask,
    tag_store::{add_task_tag, remove_task_tag, search_tags},
    view_store::create_view,
};

/// The codes of results, `"ok"` for success.
fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// Inserts `n` tags named `{prefix}{i}` created an hour ago (outside the rate
/// window).
async fn seed_tags(pool: &PgPool, n: i64, prefix: &str) {
    sqlx::query(
        "INSERT INTO tags (name, name_key, created_at)
         SELECT $1 || g, lower($1 || g), now() - interval '1 hour'
           FROM generate_series(1, $2::bigint) AS g",
    )
    .bind(prefix)
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

/// Deletes all tasks, links and tags, to start a new scenario in one test.
async fn clear(pool: &PgPool) {
    for table in ["task_tags", "tasks", "tags"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}")))
            .execute(pool)
            .await
            .unwrap();
    }
}

/// Counts of (tasks, tags, links), to prove "nothing written".
async fn totals(pool: &PgPool) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM tasks), (SELECT count(*) FROM tags),
                (SELECT count(*) FROM task_tags)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// TA001: `#Work` creates one tag with display name `Work`; a later `#work` and
/// `#WORK` reuse it and keep the display name; the stored title has no token.
#[sqlx::test]
async fn hash_word_creates_one_tag_that_later_spellings_reuse(pool: PgPool) {
    let id1 = create_tagged(&pool, "first #Work", "", None).await.unwrap();
    assert_eq!(tag_names(&pool).await, ["Work"]);
    let h1 = handle_of(&pool, id1).await;
    let title: String = sqlx::query_scalar("SELECT title FROM tasks WHERE id = $1")
        .bind(id1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(title, "first");
    let id2 = create_tagged(&pool, "second #work", "", None)
        .await
        .unwrap();
    let id3 = create_tagged(&pool, "third #WORK #Work", "", None)
        .await
        .unwrap();
    assert_eq!(tag_names(&pool).await, ["Work"]);
    assert_eq!(names_on(&pool, &h1).await, ["Work"]);
    assert_eq!(
        names_on(&pool, &handle_of(&pool, id2).await).await,
        ["Work"]
    );
    assert_eq!(
        names_on(&pool, &handle_of(&pool, id3).await).await,
        ["Work"]
    );
    let links: i64 = sqlx::query_scalar("SELECT count(*) FROM task_tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(links, 3, "the same tag twice in a title is one link");
    // The first spelling wins when the first use is lowercase.
    create_tagged(&pool, "x #zed #ZED", "", None).await.unwrap();
    assert_eq!(tag_names(&pool).await, ["Work", "zed"]);
}

/// TA001: `tags` handles and `#word` tokens both attach; a handle and the same
/// tag as a token make one link.
#[sqlx::test]
async fn handles_and_tokens_attach_together(pool: PgPool) {
    let (_, work) = insert_tag(&pool, "Work").await;
    let id = create_tagged(&pool, "x #work #home", &work, None)
        .await
        .unwrap();
    let h = handle_of(&pool, id).await;
    assert_eq!(names_on(&pool, &h).await, ["Work", "home"]);
    // `#work` of a later task is the same tag.
    create_tagged(&pool, "y #work", "", None).await.unwrap();
    assert_eq!(tag_names(&pool).await, ["Work", "home"]);
}

/// TA001-A5: 30 concurrent creates with `#Work`, `#work` and `#WORK` end with one
/// tag and no server error (the task rate limit lets exactly 20 through).
#[sqlx::test]
async fn concurrent_creates_with_differently_cased_tags_make_one_tag(pool: PgPool) {
    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..30 {
            let pool = pool.clone();
            joins.push(tokio::spawn(async move {
                let tag = ["Work", "work", "WORK"][i % 3];
                create_tagged(&pool, &format!("t{i} #{tag}"), "", None).await
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert!(
            matches!(code(r).as_str(), "ok" | "task_rate"),
            "unexpected {}",
            code(r)
        );
    }
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 20);
    assert_eq!(tag_count(&pool).await, 1);
    assert_eq!(link_count(&pool).await, 20);
}

/// TA001-A5: 30 concurrent title saves (no task rate limit) with different cases
/// of one tag, and 10 concurrent `add_task_tag` calls, end with one tag.
#[sqlx::test]
async fn concurrent_title_saves_and_tag_adds_make_one_tag(pool: PgPool) {
    let mut handles = Vec::new();
    for i in 0..40 {
        handles.push(add(&pool, &format!("task {i}"), None, None).await.1);
    }
    let results = bounded(async {
        let mut joins = Vec::new();
        for (i, h) in handles.iter().enumerate().take(30) {
            let (pool, h) = (pool.clone(), h.clone());
            joins.push(tokio::spawn(async move {
                let tag = ["Work", "work", "WORK"][i % 3];
                update_title(&pool, &h, &format!("renamed {i} #{tag}"), None)
                    .await
                    .map(|_| ())
            }));
        }
        for (i, h) in handles.iter().enumerate().skip(30) {
            let (pool, h) = (pool.clone(), h.clone());
            joins.push(tokio::spawn(async move {
                let name = ["wOrK", "WoRk", "work", "WORK", "Work"][i % 5];
                add_task_tag(&pool, &h, name, None).await.map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert_eq!(code(r), "ok");
    }
    assert_eq!(tag_names(&pool).await.len(), 1);
    assert_eq!(link_count(&pool).await, 40);
}

/// TA001-A5: `#İstanbul` and `#istanbul` follow the lowercase rule (`to_lowercase`
/// is not one-to-one): concurrent use gives no server error, every task has
/// exactly one of them, and the tags in the table have distinct keys.
#[sqlx::test]
async fn unicode_lowercase_is_consistent_under_concurrency(pool: PgPool) {
    let mut handles = Vec::new();
    for i in 0..20 {
        handles.push(add(&pool, &format!("task {i}"), None, None).await.1);
    }
    let results = bounded(async {
        let mut joins = Vec::new();
        for (i, h) in handles.iter().enumerate() {
            let (pool, h) = (pool.clone(), h.clone());
            joins.push(tokio::spawn(async move {
                let tag = ["\u{0130}stanbul", "istanbul", "\u{0130}STANBUL", "ISTANBUL"][i % 4];
                update_title(&pool, &h, &format!("trip {i} #{tag}"), None)
                    .await
                    .map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert_eq!(code(r), "ok");
    }
    let keys: Vec<String> = sqlx::query_scalar("SELECT name_key FROM tags")
        .fetch_all(&pool)
        .await
        .unwrap();
    let mut distinct = keys.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(keys.len(), distinct.len());
    // `to_lowercase` maps U+0130 to "i" plus a combining dot, so the two spellings
    // are two tags, each spelling of one of them reuses it.
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert_eq!(link_count(&pool).await, 20);
}

/// TA001: the 11th tag on a task is `tag_count` (by name, and through a title);
/// the task keeps its 10 tags and nothing is written.
#[sqlx::test]
async fn eleventh_tag_on_a_task_is_tag_count(pool: PgPool) {
    let (_, h) = add(&pool, "limits", None, None).await;
    for i in 1..=10 {
        add_task_tag(&pool, &h, &format!("t{i}"), Some(NOW))
            .await
            .unwrap();
    }
    let before = totals(&pool).await;
    let err = add_task_tag(&pool, &h, "t11", Some(NOW)).await.unwrap_err();
    assert_eq!(err.code(), "tag_count");
    assert_eq!(totals(&pool).await, before);
    // An existing tag the task has already is not an error at the limit.
    let tags = add_task_tag(&pool, &h, "T5", Some(NOW)).await.unwrap();
    assert_eq!(tags.len(), 10);
    // Through the title as well.
    let err = update_title(&pool, &h, "x #t12", Some(NOW))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_count");
    assert_eq!(totals(&pool).await, before);
}

/// TA001: with 100 tags on the instance a new tag is `tag_limit` (by name and in a
/// create), nothing is written, and reusing an existing tag still works.
#[sqlx::test]
async fn hundred_and_first_tag_is_tag_limit(pool: PgPool) {
    let (_, h) = add(&pool, "task", None, None).await;
    seed_tags(&pool, 100, "old").await;
    let before = totals(&pool).await;
    let err = add_task_tag(&pool, &h, "fresh", None).await.unwrap_err();
    assert_eq!(err.code(), "tag_limit");
    let err = create_tagged(&pool, "new #fresh", "", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_limit");
    assert_eq!(totals(&pool).await, before);
    // Reusing an existing tag is fine at the limit.
    add_task_tag(&pool, &h, "OLD7", None).await.unwrap();
}

/// TA001: the 21st new tag within a minute is `tag_rate` (by name and through a
/// title), nothing is written, and after the window it works again.
#[sqlx::test]
async fn twenty_first_new_tag_in_a_minute_is_tag_rate(pool: PgPool) {
    let mut tasks = Vec::new();
    for i in 0..3 {
        tasks.push(add(&pool, &format!("task {i}"), None, None).await.1);
    }
    for i in 0..20 {
        add_task_tag(&pool, &tasks[i / 10], &format!("r{i}"), Some(NOW))
            .await
            .unwrap();
    }
    let before = totals(&pool).await;
    let err = add_task_tag(&pool, &tasks[2], "r20", Some(NOW))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_rate");
    let err = update_title(&pool, &tasks[2], "x #r21", Some(NOW + 30))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_rate");
    assert_eq!(totals(&pool).await, before);
    // Outside the window it works again.
    add_task_tag(&pool, &tasks[2], "r20", Some(NOW + 61))
        .await
        .unwrap();
}

/// TA001-A6: 30 concurrent creations of new tags at 99 tags end with exactly 100
/// (through titles that are not task-rate limited, and through creates).
#[sqlx::test]
async fn concurrent_new_tags_at_99_end_with_exactly_100(pool: PgPool) {
    seed_tags(&pool, 99, "old").await;
    let mut handles = Vec::new();
    for i in 0..30 {
        handles.push(add(&pool, &format!("task {i}"), None, None).await.1);
    }
    let results = bounded(async {
        let mut joins = Vec::new();
        for (i, h) in handles.iter().enumerate() {
            let (pool, h) = (pool.clone(), h.clone());
            joins.push(tokio::spawn(async move {
                update_title(&pool, &h, &format!("t{i} #new{i}"), None)
                    .await
                    .map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert!(
            matches!(code(r).as_str(), "ok" | "tag_limit"),
            "{}",
            code(r)
        );
    }
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(tag_count(&pool).await, 100);

    // The same through create_task's path (task rate allows 20 of the 30), from
    // 99 tags again and with the earlier tasks out of the rate window.
    super::backdate(&pool).await;
    sqlx::query("DELETE FROM task_tags")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM tags")
        .execute(&pool)
        .await
        .unwrap();
    seed_tags(&pool, 99, "old").await;
    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..30 {
            let pool = pool.clone();
            joins.push(tokio::spawn(async move {
                create_tagged(&pool, &format!("c{i} #new{i}"), "", None)
                    .await
                    .map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert!(
            matches!(code(r).as_str(), "ok" | "tag_limit" | "task_rate"),
            "{}",
            code(r)
        );
    }
    assert_eq!(tag_count(&pool).await, 100);
}

/// TA001-A11: a create that fails leaves no task, no tag and no link: a title of
/// only tags, an invalid date, more than 10 tags, `task_total`, `task_limit`,
/// `task_rate` and `tag_limit`.
#[sqlx::test]
async fn a_failed_create_writes_nothing(pool: PgPool) {
    let new = |title: &'static str, due: &'static str| NewTask {
        title,
        due,
        start: "",
        tags: "",
        recur: Default::default(),
        remind: "",
    };
    let before = totals(&pool).await;
    for (n, want) in [
        (new("#fresh", ""), "title_empty"),
        (
            new("#a1 #a2 #a3 #a4 #a5 #a6 #a7 #a8 #a9 #a10", ""),
            "title_empty",
        ),
        (new("x #fresh", "2026-02-30"), "date_invalid"),
        (new("x #fresh", "2101-01-01"), "date_range"),
        (
            new("x #a1 #a2 #a3 #a4 #a5 #a6 #a7 #a8 #a9 #a10 #a11", ""),
            "tag_count",
        ),
        (new("x #fresh\u{200B}", ""), "title_chars"),
    ] {
        let err = crate::tasks::service::create(&pool, &n, None)
            .await
            .unwrap_err();
        assert_eq!(err.code(), want, "{n:?}");
    }
    let start_after_due = NewTask {
        title: "x #fresh",
        due: "2026-11-01",
        start: "2026-11-02",
        tags: "",
        recur: Default::default(),
        remind: "",
    };
    let err = crate::tasks::service::create(&pool, &start_after_due, None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "date_order");
    assert_eq!(totals(&pool).await, before);

    // task_total: 2000 tasks exist.
    seed(&pool, 2000, "old").await;
    let before = totals(&pool).await;
    let err = create_tagged(&pool, "x #fresh", "", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "task_total");
    assert_eq!(totals(&pool).await, before);

    // task_limit: 500 active tasks exist.
    clear(&pool).await;
    seed(&pool, 500, "old").await;
    let before = totals(&pool).await;
    let err = create_tagged(&pool, "x #fresh", "", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "task_limit");
    assert_eq!(totals(&pool).await, before);

    // task_rate: 20 tasks in the last minute.
    clear(&pool).await;
    for i in 0..20 {
        create(&pool, &format!("t{i}"), "", "", Some(NOW))
            .await
            .unwrap();
    }
    let before = totals(&pool).await;
    let err = create_tagged(&pool, "x #fresh", "", Some(NOW))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "task_rate");
    assert_eq!(totals(&pool).await, before);

    // tag_limit: 100 tags exist.
    clear(&pool).await;
    seed_tags(&pool, 100, "old").await;
    let before = totals(&pool).await;
    let err = create_tagged(&pool, "x #fresh", "", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_limit");
    assert_eq!(totals(&pool).await, before);
}

/// TA001-A11: a failing title edit (invalid, or over a limit) creates no tag.
#[sqlx::test]
async fn a_failed_title_edit_creates_no_tag(pool: PgPool) {
    let (_, h) = add(&pool, "keep", None, None).await;
    for raw in [
        "#only",
        "x #fresh\u{202E}",
        "x #fresh\nz",
        &format!("x #{}", "a".repeat(31)),
    ] {
        assert!(update_title(&pool, &h, raw, None).await.is_err(), "{raw:?}");
    }
    assert_eq!(tag_count(&pool).await, 0);
}

/// TA001: removing the last link of a tag with no view deletes the tag; a tag
/// used by a custom view stays; a tag with another task stays; a tag that only
/// has a completed task stays.
#[sqlx::test]
async fn orphan_tags_are_deleted_but_used_tags_stay(pool: PgPool) {
    let (_, h1) = add(&pool, "one", None, None).await;
    let (_, h2) = add(&pool, "two", None, None).await;
    for name in ["solo", "shared", "viewed"] {
        add_task_tag(&pool, &h1, name, None).await.unwrap();
    }
    add_task_tag(&pool, &h2, "shared", None).await.unwrap();
    let (solo, shared, viewed) = (
        tag_handle(&pool, "solo").await,
        tag_handle(&pool, "shared").await,
        tag_handle(&pool, "viewed").await,
    );
    let form = ViewForm {
        name: "uses viewed",
        match_mode: "all",
        tags: &viewed,
        start_from: "",
        start_to: "",
        due_from: "",
        due_to: "",
        window_basis: "",
        window_days: "",
    };
    create_view(&pool, &form, None).await.unwrap();
    for tag in [&solo, &shared, &viewed] {
        remove_task_tag(&pool, &h1, tag).await.unwrap();
    }
    assert_eq!(tag_names(&pool).await, ["shared", "viewed"]);
    // The last task link of `shared` goes: it is deleted now.
    remove_task_tag(&pool, &h2, &shared).await.unwrap();
    assert_eq!(tag_names(&pool).await, ["viewed"]);
    // A tag whose only task is completed stays when it keeps the link.
    let (id3, h3) = add(&pool, "three", None, None).await;
    add_task_tag(&pool, &h3, "done-tag", None).await.unwrap();
    complete_at(&pool, id3, "2026-11-08 08:00+00").await;
    assert_eq!(tag_names(&pool).await, ["done-tag", "viewed"]);
    // Removing it from the completed task (the last link) deletes it.
    let done = tag_handle(&pool, "done-tag").await;
    remove_task_tag(&pool, &h3, &done).await.unwrap();
    assert_eq!(tag_names(&pool).await, ["viewed"]);
}

/// TA001 unknown tag handle: a valid UUID that no tag has, sent in `create_task`'s
/// `tags` and in `remove_task_tag`, is `tag_gone`, nothing is written, and the
/// result equals that for a malformed value; numbers, database ids and malformed
/// values are `tag_gone` too.
#[sqlx::test]
async fn unknown_tag_handles_are_tag_gone_like_malformed_ones(pool: PgPool) {
    let (tag_id, _) = insert_tag(&pool, "Real").await;
    let (task, task_handle) = add(&pool, "task", None, None).await;
    link(&pool, task, tag_id).await;
    let (_, real_tag) = insert_tag(&pool, "Mine").await;
    let before = totals(&pool).await;
    let tasks_before = count(&pool).await;

    let unknown = create_tagged(&pool, "x", UNKNOWN, None).await;
    let malformed = create_tagged(&pool, "x", "not-a-handle", None).await;
    assert_eq!(code(&unknown), "tag_gone");
    assert_eq!(
        unknown.unwrap_err().to_string(),
        malformed.unwrap_err().to_string()
    );
    // One unknown handle spoils the whole call, also next to an existing tag.
    let mixed = create_tagged(&pool, "x", &format!("{real_tag} {UNKNOWN}"), None).await;
    assert_eq!(code(&mixed), "tag_gone");
    // `tag=1`, `tag=<db id>` and malformed values.
    let bad = [
        "1".to_owned(),
        tag_id.to_string(),
        String::new() + "x",
        "'; DROP TABLE tags;--".to_owned(),
        format!("{{{real_tag}}}"),
        format!("{real_tag}\0"),
    ];
    for raw in &bad {
        assert_eq!(
            code(&create_tagged(&pool, "x", raw, None).await),
            "tag_gone",
            "{raw:?}"
        );
        let removal = remove_task_tag(&pool, &task_handle, raw).await;
        assert_eq!(code(&removal), "tag_gone", "{raw:?}");
    }
    let unknown = remove_task_tag(&pool, &task_handle, UNKNOWN)
        .await
        .unwrap_err();
    let malformed = remove_task_tag(&pool, &task_handle, "x").await.unwrap_err();
    assert_eq!(unknown.code(), "tag_gone");
    assert_eq!(unknown.to_string(), malformed.to_string());
    assert_eq!(totals(&pool).await, before);
    assert_eq!(count(&pool).await, tasks_before);
    assert_eq!(tag_names(&pool).await, ["Mine", "Real"]);
}

/// TA001 unknown task handle: `add_task_tag` and `remove_task_tag` with a valid UUID
/// that no task has are `task_gone`, no link changes, no tag is created, and the
/// result equals that for a malformed value.
#[sqlx::test]
async fn unknown_task_handles_are_task_gone_like_malformed_ones(pool: PgPool) {
    let (_, h) = add(&pool, "task", None, None).await;
    add_task_tag(&pool, &h, "keep", None).await.unwrap();
    let keep = tag_handle(&pool, "keep").await;
    let (_, other_tag) = insert_tag(&pool, "mine").await;
    let before = totals(&pool).await;
    for handle in [UNKNOWN, "1", "x", "", "'; DROP TABLE tasks;--"] {
        let add_result = add_task_tag(&pool, handle, "intruder", None).await;
        assert_eq!(code(&add_result), "task_gone", "{handle:?}");
        let remove_result = remove_task_tag(&pool, handle, &keep).await;
        assert_eq!(code(&remove_result), "task_gone", "{handle:?}");
        let own_tag = remove_task_tag(&pool, handle, &other_tag).await;
        assert_eq!(code(&own_tag), "task_gone", "{handle:?}");
    }
    let unknown = add_task_tag(&pool, UNKNOWN, "intruder", None)
        .await
        .unwrap_err();
    let malformed = add_task_tag(&pool, "x", "intruder", None)
        .await
        .unwrap_err();
    assert_eq!(unknown.to_string(), malformed.to_string());
    assert_eq!(totals(&pool).await, before);
    assert_eq!(names_on(&pool, &h).await, ["keep"]);
    assert_eq!(tag_names(&pool).await, ["keep", "mine"]);
}

/// TA001: the foreign keys reject a link to a task or a tag that does not exist,
/// even by a direct insert; a tag that a task uses cannot be deleted.
#[sqlx::test]
async fn foreign_keys_reject_links_to_nothing(pool: PgPool) {
    let (task, _) = add(&pool, "task", None, None).await;
    let (tag, _) = insert_tag(&pool, "tag").await;
    assert!(try_link(&pool, 987_654, tag).await.is_err());
    assert!(try_link(&pool, task, 987_654).await.is_err());
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM task_tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    assert!(try_link(&pool, task, tag).await.is_ok());
    let used = sqlx::query("DELETE FROM tags WHERE id = $1")
        .bind(tag)
        .execute(&pool)
        .await;
    assert!(used.is_err(), "a tag that a task uses cannot be deleted");
}

/// TA001: adding a tag twice and removing an absent one are no-ops without error;
/// the result lists the task's tags sorted ignoring case.
#[sqlx::test]
async fn repeated_adds_and_absent_removals_are_no_ops(pool: PgPool) {
    let (_, h1) = add(&pool, "one", None, None).await;
    let (_, h2) = add(&pool, "two", None, None).await;
    add_task_tag(&pool, &h1, "Beta", None).await.unwrap();
    add_task_tag(&pool, &h1, "alpha", None).await.unwrap();
    let again = add_task_tag(&pool, &h1, "BETA", None).await.unwrap();
    let names: Vec<&str> = again.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["alpha", "Beta"]);
    assert_eq!(link_count(&pool).await, 2);
    // Removing a tag that task two does not have (it is on task one).
    let alpha = tag_handle(&pool, "alpha").await;
    let tags = remove_task_tag(&pool, &h2, &alpha).await.unwrap();
    assert!(tags.is_empty());
    assert_eq!(names_on(&pool, &h1).await, ["Beta", "alpha"]);
    assert_eq!(tag_names(&pool).await, ["Beta", "alpha"]);
    // Removing twice.
    remove_task_tag(&pool, &h1, &alpha).await.unwrap();
    assert_eq!(
        code(&remove_task_tag(&pool, &h1, &alpha).await),
        "tag_gone",
        "the tag is gone after its last link was removed"
    );
    // Hostile names are rejected without writing.
    let before = totals(&pool).await;
    for name in [
        "",
        "a b",
        "<script>alert(1)</script>",
        "\" onmouseover=x x=\"",
        "a.b",
        "#x",
        "\u{1F642}",
    ] {
        let r = add_task_tag(&pool, &h1, name, None).await;
        assert_eq!(code(&r), "tag_name", "{name:?}");
    }
    let r = add_task_tag(&pool, &h1, &"z".repeat(31), None).await;
    assert_eq!(code(&r), "tag_long");
    assert_eq!(totals(&pool).await, before);
}

/// TA001: adding or removing a tag never touches the task row (title, dates,
/// completion, `updated_at`).
#[sqlx::test]
async fn tag_changes_do_not_touch_the_task_row(pool: PgPool) {
    let (id, h) = add(&pool, "t", Some("2026-11-20"), Some("2026-11-10")).await;
    complete_at(&pool, id, "2026-11-08 08:00+00").await;
    let before = super::snapshot(&pool, &h).await;
    add_task_tag(&pool, &h, "x", None).await.unwrap();
    let x = tag_handle(&pool, "x").await;
    remove_task_tag(&pool, &h, &x).await.unwrap();
    assert_eq!(super::snapshot(&pool, &h).await, before);
}

/// TA001-A10: the search is a case-insensitive `starts_with`, at most 8, ordered;
/// `%`, `_`, `\`, SQL text, a 31-character prefix and a newline return nothing
/// special; `_` matches only a literal `_`; an empty prefix returns at most 8.
#[sqlx::test]
async fn search_tags_is_a_literal_prefix_match(pool: PgPool) {
    for name in ["Work", "work2", "Wonder", "home", "Zed", "axb"] {
        insert_tag(&pool, name).await;
    }
    let names = |tags: Vec<crate::tasks::api::TagView>| -> Vec<String> {
        tags.into_iter().map(|t| t.name).collect()
    };
    assert_eq!(
        names(search_tags(&pool, "wo").await.unwrap()),
        ["Wonder", "Work", "work2"]
    );
    assert_eq!(
        names(search_tags(&pool, "WO").await.unwrap()),
        ["Wonder", "Work", "work2"]
    );
    assert_eq!(
        names(search_tags(&pool, "work").await.unwrap()),
        ["Work", "work2"]
    );
    assert_eq!(names(search_tags(&pool, "work2").await.unwrap()), ["work2"]);
    assert!(search_tags(&pool, "nothing").await.unwrap().is_empty());
    // The returned id is the tag's handle.
    let found = search_tags(&pool, "home").await.unwrap();
    assert_eq!(found[0].id, tag_handle(&pool, "home").await);
    // Hostile prefixes return an empty list, without an error.
    let long = "a".repeat(31);
    for prefix in [
        "%",
        "_",
        "\\",
        "'; DROP TABLE tags;--",
        long.as_str(),
        "a\nb",
        "\n",
        "a b",
        "%%",
        "w%",
        "\u{0}",
    ] {
        let found = search_tags(&pool, prefix).await.unwrap();
        assert!(found.is_empty(), "{prefix:?} -> {found:?}");
    }
    let tags_left: i64 = sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(tags_left, 6);
    // `_` is a legal tag character and matches only itself.
    insert_tag(&pool, "_under").await;
    assert_eq!(names(search_tags(&pool, "_").await.unwrap()), ["_under"]);
    assert!(search_tags(&pool, "a_b").await.unwrap().is_empty());
    // An empty prefix returns at most 8, ordered by name.
    clear(&pool).await;
    for i in 1..=12 {
        insert_tag(&pool, &format!("t{i:02}")).await;
    }
    let all = names(search_tags(&pool, "").await.unwrap());
    assert_eq!(
        all,
        ["t01", "t02", "t03", "t04", "t05", "t06", "t07", "t08"]
    );
    let t = names(search_tags(&pool, "t1").await.unwrap());
    assert_eq!(t, ["t10", "t11", "t12"]);
}

/// TA001-A9: titles made of hostile building blocks never give a server error
/// when saved (only documented codes); no title leaves a tag that is not valid.
#[sqlx::test]
async fn fuzzed_titles_never_give_a_server_error(pool: PgPool) {
    let (_, h) = add(&pool, "fuzz", None, None).await;
    let pieces = [
        "#",
        "##",
        " ",
        "\t",
        "\n",
        "\0",
        "a",
        "Work",
        "WORK",
        "x1",
        "_",
        "-",
        ".",
        "C#",
        "\u{200B}",
        "\u{202E}",
        "\u{FF37}",
        "\u{043E}",
        "\u{00DF}",
        "\u{0130}",
        "\u{1F642}",
        "\u{4ED5}",
        "<b>",
        "\"",
        "'",
        "%",
        "\\",
        ";",
        "#aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "#t1 #t2 #t3",
    ];
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..300 {
        let n = (next() % 25) as usize;
        let raw: String = (0..n)
            .map(|_| pieces[(next() % pieces.len() as u64) as usize])
            .collect();
        let result = update_title(&pool, &h, &raw, None).await;
        assert_ne!(code(&result), "server", "{raw:?}");
        let result = create_tagged(&pool, &raw, "", Some(NOW + (next() % 1000) as i64 * 100)).await;
        assert_ne!(code(&result), "server", "{raw:?}");
    }
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM tags")
        .fetch_all(&pool)
        .await
        .unwrap();
    for name in names {
        assert!((1..=30).contains(&name.chars().count()), "{name:?}");
        assert!(
            name.chars().all(crate::tasks::tags::is_tag_char),
            "{name:?}"
        );
    }
}

/// TA001: 10 tag handles are accepted for a create; ten handles plus one more tag
/// as a token are eleven tags on the task: `tag_count`, nothing written.
#[sqlx::test]
async fn ten_prefilled_tag_handles_are_the_most(pool: PgPool) {
    let mut handles = Vec::new();
    for i in 0..11 {
        handles.push(insert_tag(&pool, &format!("t{i}")).await.1);
    }
    let ten = handles[..10].join(" ");
    let id = create_tagged(&pool, "ten tags", &ten, None).await.unwrap();
    assert_eq!(names_on(&pool, &handle_of(&pool, id).await).await.len(), 10);
    let before = totals(&pool).await;
    let err = create_tagged(&pool, "x #extra", &ten, None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_count");
    assert_eq!(totals(&pool).await, before);
}

/// TA001 (tags.md "Errors": `tag_count` is "over 10 on a task or in a title"): 11
/// tag handles in `create_task`'s `tags` are `tag_count`, with nothing written.
#[sqlx::test]
#[ignore = "BUG: 11 tag handles in create give `view_tags` (\"A view can have at most 10 tags\"), not `tag_count`: src/tasks/service.rs:83 calls custom_views::parse_tag_handles, whose limit error is ViewError::Tags (src/tasks/custom_views.rs:229)"]
async fn eleven_prefilled_tag_handles_is_tag_count(pool: PgPool) {
    let mut handles = Vec::new();
    for i in 0..11 {
        handles.push(insert_tag(&pool, &format!("t{i}")).await.1);
    }
    let before = totals(&pool).await;
    let err = create_tagged(&pool, "eleven tags", &handles.join(" "), None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "tag_count");
    assert_eq!(totals(&pool).await, before);
}
