//! APP002 restore: the order of checks, wrong passwords and the throttle, every
//! hostile file of APP002-A3, rollback, reminders and what restore leaves alone.

use leptos::server_fn::ServerFn;
use serde_json::{Value, json};
use sqlx::PgPool;

use super::*;
use crate::{
    auth::tests::harness::{BAD_ORIGINS, BODY_LIMIT, Call, new_session, send},
    backup::{check::check, format, import},
    reminders::{keys, scheduler::run_once, sender::RecordingPush, store},
    tasks::{custom_views::ViewError, error::TaskError, tags::TagError},
};

/// An instance holding the rich fixture; returns the router, the token and the
/// export of the loaded state.
async fn loaded(pool: &PgPool) -> (axum::Router, String, Value) {
    let (router, token) = owner(pool).await;
    let reply = restore(&router, Restore::new(&token, bytes(&rich()))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    let state = exported(&router, &token).await;
    (router, token, state)
}

/// Posts `file` and asserts the error `want`, and that nothing changed.
async fn refused(
    router: &axum::Router,
    token: &str,
    before: &Value,
    file: Vec<u8>,
    want: &str,
    what: &str,
) {
    let reply = restore(router, Restore::new(token, file)).await;
    assert_eq!(error_code(&reply), want, "{what}");
    assert_eq!(
        &exported(router, token).await,
        before,
        "{what}: data changed"
    );
}

/// APP002: a valid file replaces everything: ids, links, recurrence, pauses,
/// reminders and completion times match; the old records are gone.
#[sqlx::test]
async fn a_valid_file_replaces_all_data(pool: PgPool) {
    let (router, token, _) = loaded(&pool).await;
    let reply = restore(&router, Restore::new(&token, bytes(&small()))).await;
    assert_eq!(
        reply.location(),
        "/settings?notice=restored&tasks=1&tags=1&views=0&events=0"
    );
    let mut want = small();
    want.as_object_mut().unwrap().remove("exported_at");
    let mut got = exported(&router, &token).await;
    for key in ["app_version", "time_zone"] {
        want.as_object_mut().unwrap().remove(key);
        got.as_object_mut().unwrap().remove(key);
    }
    assert_eq!(got, want);
    for table in [
        "task_recurrence",
        "event_pauses",
        "event_tags",
        "view_tags",
        "events",
        "views",
    ] {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n, 0, "{table}");
    }
}

/// APP002-A2: the owner's empty file is allowed but needs the password; the page
/// states the counts.
#[sqlx::test]
async fn an_empty_backup_with_the_password_empties_the_data(pool: PgPool) {
    let (router, token, _) = loaded(&pool).await;
    let empty = bytes(&file(vec![], vec![], vec![], vec![]));
    let mut r = Restore::new(&token, empty.clone());
    r.password = Some(WRONG);
    let reply = restore(&router, r).await;
    assert_eq!(error_code(&reply), "current_wrong");
    assert_eq!(
        exported(&router, &token).await["tasks"]
            .as_array()
            .unwrap()
            .len(),
        11
    );
    let reply = restore(&router, Restore::new(&token, empty)).await;
    assert_eq!(
        reply.location(),
        "/settings?notice=restored&tasks=0&tags=0&views=0&events=0"
    );
    assert_eq!(
        exported(&router, &token).await["tasks"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

/// APP002-A1: without Origin, with a foreign or `null` Origin: nothing changes, no
/// password check (no failure recorded), even with a good session and password.
#[sqlx::test]
async fn bad_origins_change_nothing(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    for origin in BAD_ORIGINS {
        let mut r = Restore::new(&token, bytes(&small()));
        r.origin = origin;
        let reply = restore(&router, r).await;
        assert_eq!(error_code(&reply), "origin", "{origin:?}");
        assert_eq!(exported(&router, &token).await, before, "{origin:?}");
    }
    assert_eq!(failures(&pool).await, 0);
}

/// APP002-A1: without a session (none, garbage) nothing changes and the password
/// is not tried; the answer goes to the login page.
#[sqlx::test]
async fn without_a_session_nothing_changes(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    for cookie in [None, Some("garbage")] {
        let mut r = Restore::new(&token, bytes(&small()));
        r.token = cookie;
        let reply = restore(&router, r).await;
        assert!(reply.status.is_redirection(), "{cookie:?} {}", reply.status);
        assert_eq!(reply.location(), "/login", "{cookie:?}");
    }
    assert_eq!(exported(&router, &token).await, before);
    assert_eq!(failures(&pool).await, 0);
}

/// APP002-A5: a wrong, an empty and a missing password are refused, count as login
/// failures and change nothing.
#[sqlx::test]
async fn wrong_or_missing_password_is_a_counted_failure(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    let cases: [Option<&str>; 3] = [Some(WRONG), Some(""), None];
    for (i, password) in cases.into_iter().enumerate() {
        let mut r = Restore::new(&token, bytes(&small()));
        r.password = password;
        let reply = restore(&router, r).await;
        assert_eq!(error_code(&reply), "current_wrong", "{password:?}");
        assert_eq!(failures(&pool).await, i + 1, "{password:?}");
        assert_eq!(exported(&router, &token).await, before);
    }
    // The password after the file works as well.
    let mut r = Restore::new(&token, bytes(&small()));
    r.file_first = true;
    assert!(
        restore(&router, r)
            .await
            .location()
            .starts_with("/settings?notice=restored")
    );
}

/// APP002-A5: after the limit (10 failures from the IP) even the correct password
/// is refused as `throttled` and nothing changes; a wrong password in the form
/// of restore counts toward the same limit as login.
#[sqlx::test]
async fn restore_is_throttled_with_the_login_limit(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    for _ in 0..10 {
        let mut r = Restore::new(&token, bytes(&small()));
        r.password = Some(WRONG);
        assert_eq!(error_code(&restore(&router, r).await), "current_wrong");
    }
    assert_eq!(failures(&pool).await, 10);
    let reply = restore(&router, Restore::new(&token, bytes(&small()))).await;
    assert_eq!(error_code(&reply), "throttled");
    assert_eq!(exported(&router, &token).await, before);
    // Login from the same IP is blocked by the same counter.
    let login = send(
        &router,
        Call::post(
            crate::auth::api::Login::PATH,
            format!(
                "username=owner&password={}",
                crate::auth::tests::harness::enc(PASSWORD)
            ),
        ),
    )
    .await;
    assert!(
        !login.location().is_empty() && login.location() != "/",
        "{}",
        login.location()
    );
}

/// A file without the `file` field is `backup_json`; an empty file too.
#[sqlx::test]
async fn missing_and_empty_file(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    let mut r = Restore::new(&token, Vec::new());
    r.file = None;
    assert_eq!(error_code(&restore(&router, r).await), "backup_json");
    refused(
        &router,
        &token,
        &before,
        Vec::new(),
        "backup_json",
        "empty file",
    )
    .await;
    assert_eq!(exported(&router, &token).await, before);
}

/// APP002-A3: envelope and syntax errors.
#[sqlx::test]
async fn hostile_envelopes(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
    let deep_object = format!("{{\"tasks\":{}{}}}", "[".repeat(10_000), "]".repeat(10_000));
    let mut zip = b"PK\x03\x04".to_vec();
    zip.extend((0..4096u32).map(|i| (i * 31 % 251) as u8));
    let mut nul = bytes(&small());
    nul.splice(1..1, *b"\0\0");
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("invalid json", b"{not json".to_vec(), "backup_json"),
        ("truncated", bytes(&small())[..20].to_vec(), "backup_json"),
        (
            "invalid utf-8",
            b"{\"format\":\"bocka-backup\",\"version\":1,\"x\":\"\xff\xfe\"}".to_vec(),
            "backup_json",
        ),
        ("utf-8 bom only", b"\xef\xbb\xbf".to_vec(), "backup_json"),
        ("array top", b"[]".to_vec(), "backup_json"),
        ("string top", b"\"bocka-backup\"".to_vec(), "backup_json"),
        ("null top", b"null".to_vec(), "backup_json"),
        ("10000 nested arrays", deep.into_bytes(), "backup_json"),
        (
            "10000 nested in tasks",
            deep_object.into_bytes(),
            "backup_json",
        ),
        ("zip named json", zip, "backup_json"),
        ("nul bytes", nul, "backup_json"),
        (
            "trailing garbage",
            [bytes(&small()), b" x".to_vec()].concat(),
            "backup_json",
        ),
        (
            "wrong format",
            bytes(&json!({"format": "other", "version": 1})),
            "backup_format",
        ),
        (
            "missing format",
            bytes(&json!({"version": 1})),
            "backup_format",
        ),
        (
            "format wrong case",
            bytes(&json!({"format": "Bocka-Backup", "version": 1})),
            "backup_format",
        ),
        (
            "format number",
            bytes(&json!({"format": 1, "version": 1})),
            "backup_format",
        ),
        (
            "version 2",
            bytes(&json!({"format": "bocka-backup", "version": 2})),
            "backup_version",
        ),
        (
            "version 99999999999",
            bytes(&json!({"format": "bocka-backup", "version": 99999999999u64})),
            "backup_version",
        ),
        (
            "missing version",
            bytes(&json!({"format": "bocka-backup"})),
            "backup_version",
        ),
        (
            "version 0",
            bytes(&json!({"format": "bocka-backup", "version": 0})),
            "backup_version",
        ),
        (
            "version -1",
            bytes(&json!({"format": "bocka-backup", "version": -1})),
            "backup_version",
        ),
        (
            "version string",
            bytes(&json!({"format": "bocka-backup", "version": "1"})),
            "backup_version",
        ),
        (
            "version 1.5",
            bytes(&json!({"format": "bocka-backup", "version": 1.5})),
            "backup_version",
        ),
        (
            "version null",
            bytes(&json!({"format": "bocka-backup", "version": null})),
            "backup_version",
        ),
    ];
    for (what, file, want) in cases {
        refused(&router, &token, &before, file, want, what).await;
    }
}

/// Modifies the small file with `f` and returns the bytes.
fn mutated(f: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut v = small();
    f(&mut v);
    bytes(&v)
}

/// APP002-A3: values of the wrong type and unknown words.
#[sqlx::test]
async fn wrong_types_and_unknown_words(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    let mut recurring = small();
    recurring["tasks"][0]["due_date"] = "2026-11-16".into();
    recurring["tasks"][0]["recurrence"] =
        rule("weekly", None, None, Some(1), None, None, "2026-11-16");
    let with_rule = |f: &dyn Fn(&mut Value)| {
        let mut v = recurring.clone();
        f(&mut v["tasks"][0]["recurrence"]);
        bytes(&v)
    };
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "tasks is a string",
            mutated(|v| v["tasks"] = "x".into()),
            "backup_values",
        ),
        (
            "tasks is an object",
            mutated(|v| v["tasks"] = json!({})),
            "backup_values",
        ),
        (
            "tags is a number",
            mutated(|v| v["tags"] = 5.into()),
            "backup_values",
        ),
        (
            "task is a string",
            mutated(|v| v["tasks"] = json!(["x"])),
            "backup_values",
        ),
        (
            "title is a number",
            mutated(|v| v["tasks"][0]["title"] = 5.into()),
            "backup_values",
        ),
        (
            "title is an object",
            mutated(|v| v["tasks"][0]["title"] = json!({})),
            "backup_values",
        ),
        (
            "due is a number",
            mutated(|v| v["tasks"][0]["due_date"] = 20261116.into()),
            "backup_values",
        ),
        (
            "tag list holds numbers",
            mutated(|v| v["tasks"][0]["tags"] = json!([1])),
            "backup_values",
        ),
        (
            "id is a number",
            mutated(|v| v["tags"][0]["id"] = 1.into()),
            "backup_values",
        ),
        (
            "recurrence is a string",
            mutated(|v| v["tasks"][0]["recurrence"] = "weekly".into()),
            "backup_values",
        ),
        (
            "n is a string",
            with_rule(&|r| r["n"] = "2".into()),
            "backup_values",
        ),
        (
            "active is a string",
            with_rule(&|r| r["active"] = "no".into()),
            "backup_values",
        ),
        (
            "unknown kind",
            with_rule(&|r| r["kind"] = "hourly".into()),
            "backup_values",
        ),
        (
            "kind uppercase",
            with_rule(&|r| r["kind"] = "WEEKLY".into()),
            "backup_values",
        ),
        (
            "kind missing",
            with_rule(&|r| r["kind"] = Value::Null),
            "backup_values",
        ),
        (
            "unknown unit",
            with_rule(&|r| {
                r["kind"] = "interval".into();
                r["n"] = 2.into();
                r["unit"] = "year".into();
                r["weekday"] = Value::Null
            }),
            "recur_invalid",
        ),
        (
            "weekday 8",
            with_rule(&|r| r["weekday"] = 8.into()),
            "recur_invalid",
        ),
        (
            "anchor missing",
            with_rule(&|r| r["anchor"] = Value::Null),
            "backup_values",
        ),
        (
            "ended rule on an active task",
            with_rule(&|r| r["active"] = false.into()),
            "backup_values",
        ),
        (
            "big weekday number",
            with_rule(&|r| r["weekday"] = 1e20.into()),
            "backup_values",
        ),
        (
            "bad instant",
            mutated(|v| v["tasks"][0]["created_at"] = "yesterday".into()),
            "backup_values",
        ),
        (
            "instant without zone",
            mutated(|v| v["tasks"][0]["created_at"] = "2026-01-01T10:00:00".into()),
            "backup_values",
        ),
        (
            "completed in 3 days",
            mutated(|v| v["tasks"][0]["completed_at"] = "2099-01-01T00:00:00Z".into()),
            "backup_values",
        ),
        (
            "created in year 9999",
            mutated(|v| v["tasks"][0]["created_at"] = "9999-01-01T00:00:00Z".into()),
            "backup_values",
        ),
        (
            "duplicate tag name by case",
            mutated(|v| {
                let mut t = tag(2, "SMALL");
                t["id"] = id(2).into();
                v["tags"].as_array_mut().unwrap().push(t)
            }),
            "backup_values",
        ),
    ];
    for (what, file, want) in cases {
        refused(&router, &token, &before, file, want, what).await;
    }
}

/// APP002-A3: view enums are `backup_values`.
#[sqlx::test]
async fn bad_view_words(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    for (what, f) in [
        (
            "match mode",
            Box::new(|v: &mut Value| v["match_mode"] = "xor".into()) as Box<dyn Fn(&mut Value)>,
        ),
        (
            "window basis",
            Box::new(|v: &mut Value| {
                v["window_basis"] = "end".into();
                v["window_days"] = 3.into()
            }),
        ),
    ] {
        let mut file = small();
        let mut v = view(1, "A view");
        set(&mut v, "tags", json!([id(1)]));
        f(&mut v);
        file["views"] = json!([v]);
        refused(
            &router,
            &token,
            &before,
            bytes(&file),
            "backup_values",
            what,
        )
        .await;
    }
}

/// APP002-A3: values that break an app rule give that rule's code and change
/// nothing: hostile titles, years out of range, ranges and limits.
#[sqlx::test]
async fn rule_violations_give_the_apps_codes(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    let long = "x".repeat(201);
    let cases: Vec<(&str, Vec<u8>, String)> = vec![
        (
            "empty title",
            mutated(|v| v["tasks"][0]["title"] = "".into()),
            "title_empty".into(),
        ),
        (
            "blank title",
            mutated(|v| v["tasks"][0]["title"] = "   ".into()),
            "title_empty".into(),
        ),
        (
            "null title",
            mutated(|v| v["tasks"][0]["title"] = Value::Null),
            "title_empty".into(),
        ),
        (
            "long title",
            mutated(|v| v["tasks"][0]["title"] = long.clone().into()),
            "title_long".into(),
        ),
        (
            "newline in title",
            mutated(|v| v["tasks"][0]["title"] = "a\nb".into()),
            "title_chars".into(),
        ),
        (
            "control char title",
            mutated(|v| v["tasks"][0]["title"] = "a\u{7}b".into()),
            "title_chars".into(),
        ),
        (
            "bidi title",
            mutated(|v| v["tasks"][0]["title"] = "a\u{202e}b".into()),
            "title_chars".into(),
        ),
        (
            "zero width title",
            mutated(|v| v["tasks"][0]["title"] = "a\u{200b}b".into()),
            "title_chars".into(),
        ),
        (
            "year 99999",
            mutated(|v| v["tasks"][0]["due_date"] = "99999-01-01".into()),
            "date_invalid".into(),
        ),
        (
            "year 1999",
            mutated(|v| v["tasks"][0]["due_date"] = "1999-12-31".into()),
            "date_range".into(),
        ),
        (
            "year 2101",
            mutated(|v| v["tasks"][0]["start_date"] = "2101-01-01".into()),
            "date_range".into(),
        ),
        (
            "not a date",
            mutated(|v| v["tasks"][0]["due_date"] = "tomorrow".into()),
            "date_invalid".into(),
        ),
        (
            "2026-02-30",
            mutated(|v| v["tasks"][0]["due_date"] = "2026-02-30".into()),
            "date_invalid".into(),
        ),
        (
            "start after due",
            mutated(|v| {
                v["tasks"][0]["due_date"] = "2026-01-01".into();
                v["tasks"][0]["start_date"] = "2026-02-01".into()
            }),
            "date_order".into(),
        ),
        (
            "reminder without due",
            mutated(|v| v["tasks"][0]["remind_at"] = "09:00".into()),
            "remind_needs_due".into(),
        ),
        (
            "reminder 09:03",
            mutated(|v| {
                v["tasks"][0]["due_date"] = "2026-12-01".into();
                v["tasks"][0]["remind_at"] = "09:03".into()
            }),
            "remind_invalid".into(),
        ),
        (
            "long description",
            mutated(|v| v["tasks"][0]["description"] = "x".repeat(5001).into()),
            "description_long".into(),
        ),
        (
            "empty tag name",
            mutated(|v| v["tags"][0]["name"] = "".into()),
            TaskError::from(TagError::Name).code().into(),
        ),
    ];
    for (what, file, want) in cases {
        let reply = restore(&router, Restore::new(&token, file)).await;
        let got = error_code(&reply);
        assert!(
            !got.starts_with("backup_") || want.starts_with("backup_"),
            "{what}: {got}"
        );
        if want != got {
            // Tolerate a differently named but equivalent app code only when it is an app code.
            panic!("{what}: wanted {want}, got {got}");
        }
        assert_eq!(
            exported(&router, &token).await,
            before,
            "{what}: data changed"
        );
    }
}

/// A view with a rolling window (a valid condition).
fn wview(n: u32, name: &str) -> Value {
    let mut v = view(n, name);
    v["window_basis"] = "due".into();
    v["window_days"] = 3.into();
    v
}

/// A task record with just an id and a title.
fn bare(n: u32) -> Value {
    let mut t = task(n % 100_000, &format!("task {n}"));
    t["id"] = format!("00000000-0000-4000-8000-{:012}", 1000 + n).into();
    t
}

/// A file with one tag and the given numbers of views and events.
fn views_and_events(views: u32, events: u32) -> Value {
    let views = (1..=views).map(|i| wview(i, &format!("v{i}"))).collect();
    let events = (1..=events)
        .map(|i| {
            json!({
                "id": id(400 + i), "name": format!("e{i}"), "start_date": "2026-12-01",
                "end_date": "2026-12-02", "tags": [id(1)], "pauses": [],
                "created_at": "2026-02-01T09:00:00Z"
            })
        })
        .collect();
    file(vec![tag(1, "T")], vec![], views, events)
}

/// APP002, EV001-A5: 20 views and 100 events fit in one file, and the export of them
/// restores to the same again.
#[sqlx::test]
async fn full_views_and_events_round_trip(pool: PgPool) {
    let (router, token, _) = loaded(&pool).await;
    let sent = views_and_events(20, 100);
    let reply = restore(&router, Restore::new(&token, bytes(&sent))).await;
    let counts = "/settings?notice=restored&tasks=0&tags=1&views=20&events=100";
    assert_eq!(reply.location(), counts);
    let first = exported(&router, &token).await;
    for list in ["views", "events"] {
        let names = |v: &Value| -> Vec<String> {
            let items = v[list].as_array().unwrap().iter();
            items
                .map(|i| format!("{} {}", i["id"], i["name"]))
                .collect()
        };
        assert_eq!(names(&first), names(&sent), "{list}");
    }
    let reply = restore(&router, Restore::new(&token, bytes(&first))).await;
    assert_eq!(reply.location(), counts);
    assert_eq!(exported(&router, &token).await, first);
}

/// APP002-A3: counts above the limits stop the file.
#[sqlx::test]
async fn limits_are_enforced(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    let many = |n: u32, done: bool| -> Vec<Value> {
        (0..n)
            .map(|i| {
                let mut t = bare(i);
                if done {
                    t["completed_at"] = "2026-01-02T00:00:00Z".into();
                }
                t
            })
            .collect()
    };
    refused(
        &router,
        &token,
        &before,
        bytes(&file(vec![], many(2001, true), vec![], vec![])),
        TaskError::TotalReached.code(),
        "2001 tasks",
    )
    .await;
    refused(
        &router,
        &token,
        &before,
        bytes(&file(vec![], many(501, false), vec![], vec![])),
        TaskError::LimitReached.code(),
        "501 active",
    )
    .await;
    let tags: Vec<Value> = (0..101).map(|i| tag(1000 + i, &format!("t{i}"))).collect();
    refused(
        &router,
        &token,
        &before,
        bytes(&file(tags, vec![], vec![], vec![])),
        TaskError::from(TagError::Limit).code(),
        "101 tags",
    )
    .await;
    for (views, events, want) in [
        (21, 0, ViewError::Limit),
        (21, 100, ViewError::Limit),
        (0, 101, ViewError::EventLimit),
        (20, 101, ViewError::EventLimit),
    ] {
        refused(
            &router,
            &token,
            &before,
            bytes(&views_and_events(views, events)),
            TaskError::from(want).code(),
            &format!("{views} views, {events} events"),
        )
        .await;
    }
    // 500 active plus completed ones up to 2000 is fine.
    let mut tasks = many(500, false);
    tasks.extend((500..2000).map(|i| {
        let mut t = bare(i);
        t["completed_at"] = "2026-01-02T00:00:00Z".into();
        t
    }));
    let ok = restore(
        &router,
        Restore::new(&token, bytes(&file(vec![], tasks, vec![], vec![]))),
    )
    .await;
    assert!(
        ok.location()
            .ends_with("tasks=2000&tags=0&views=0&events=0"),
        "{}",
        ok.location()
    );
}

/// APP002-A3: ids and references.
#[sqlx::test]
async fn ids_and_references_are_checked(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    let mut recurring = task(1, "rec");
    recurring["due_date"] = "2026-11-16".into();
    recurring["recurrence"] = rule("weekly", None, None, Some(1), None, None, "2026-11-16");
    let mut plain = task(2, "plain");
    plain["due_date"] = "2026-11-16".into();
    let mut ended = task(3, "ended");
    ended["due_date"] = "2100-12-31".into();
    ended["completed_at"] = "2026-01-02T00:00:00Z".into();
    let mut r = rule(
        "interval",
        Some(1),
        Some("day"),
        None,
        None,
        None,
        "2100-12-30",
    );
    r["active"] = false.into();
    ended["recurrence"] = r;
    let event = |pauses: Value| json!({"id": id(401), "name": "ev", "start_date": "2026-12-01", "end_date": "2026-12-02", "tags": [id(1)], "pauses": pauses});
    let t = || vec![tag(1, "T")];
    let ev = |pauses: Value| {
        file(
            t(),
            vec![recurring.clone(), plain.clone(), ended.clone()],
            vec![],
            vec![event(pauses)],
        )
    };
    let mut dup_task = small();
    dup_task["tasks"] = json!([task(1, "a"), task(1, "b")]);
    let mut dup_tag = small();
    dup_tag["tags"] = json!([tag(1, "A"), tag(1, "B")]);
    let mut dup_view = small();
    dup_view["views"] = json!([wview(1, "V1"), wview(1, "V2")]);
    let mut bad_view_tag = small();
    let mut vt = view(1, "V");
    vt["tags"] = json!([id(77)]);
    bad_view_tag["views"] = json!([vt]);
    let mut bad_task_tag = small();
    bad_task_tag["tasks"][0]["tags"] = json!([id(77)]);
    let mut bad_event_tag = small();
    bad_event_tag["events"] = json!([event(json!([]))]);
    bad_event_tag["events"][0]["tags"] = json!([id(77)]);
    let cases: Vec<(&str, Value, &str)> = vec![
        ("duplicate task id", dup_task, "backup_ids"),
        ("duplicate tag id", dup_tag, "backup_ids"),
        ("duplicate view id", dup_view, "backup_ids"),
        (
            "task without id",
            {
                let mut f = small();
                f["tasks"][0]["id"] = Value::Null;
                f
            },
            "backup_ids",
        ),
        (
            "tag with malformed id",
            {
                let mut f = small();
                f["tags"][0]["id"] = "not-a-uuid".into();
                f
            },
            "backup_ids",
        ),
        (
            "id as sql",
            {
                let mut f = small();
                f["tags"][0]["id"] = "1'; DROP TABLE tasks;--".into();
                f
            },
            "backup_ids",
        ),
        (
            "empty id",
            {
                let mut f = small();
                f["tasks"][0]["id"] = "".into();
                f
            },
            "backup_ids",
        ),
        ("task tag missing", bad_task_tag, "backup_refs"),
        ("view tag missing", bad_view_tag, "backup_refs"),
        ("event tag missing", bad_event_tag, "backup_refs"),
        (
            "tag ref malformed",
            {
                let mut f = small();
                f["tasks"][0]["tags"] = json!(["zzz"]);
                f
            },
            "backup_refs",
        ),
        (
            "pause on a missing task",
            ev(json!([id(999)])),
            "backup_refs",
        ),
        (
            "pause on a missing task next to a dropped one",
            ev(json!([id(102), id(999)])),
            "backup_refs",
        ),
    ];
    for (what, f, want) in cases {
        refused(&router, &token, &before, bytes(&f), want, what).await;
    }
    // A pause on the recurring task restores; one on a task without an active rule is
    // dropped (version 0.2.0 exported those).
    for (pauses, kept) in [
        (json!([id(101)]), json!([id(101)])),
        (json!([id(102)]), json!([])),
        (json!([id(103)]), json!([])),
    ] {
        let ok = restore(&router, Restore::new(&token, bytes(&ev(pauses.clone())))).await;
        assert!(
            ok.location().starts_with("/settings?notice=restored"),
            "{pauses}: {}",
            ok.location()
        );
        let after = exported(&router, &token).await;
        assert_eq!(after["events"][0]["pauses"], kept, "{pauses}");
    }
}

/// APP002-A3: names shared between views and events, an event without tags.
#[sqlx::test]
async fn view_and_event_rules(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    let mut v = view(1, "Same");
    v["window_basis"] = "due".into();
    v["window_days"] = 3.into();
    let ev = |name: &str, tags: Value, start: &str, end: &str| json!({"id": id(401), "name": name, "start_date": start, "end_date": end, "tags": tags, "pauses": []});
    let with_event = |e: Value| file(vec![tag(1, "T")], vec![], vec![v.clone()], vec![e]);
    let cases: Vec<(&str, Value, String)> = vec![
        (
            "event named like a view",
            with_event(ev("same", json!([id(1)]), "2026-12-01", "2026-12-02")),
            ViewError::NameTaken.code().into(),
        ),
        (
            "event without tags",
            with_event(ev("e", json!([]), "2026-12-01", "2026-12-02")),
            ViewError::EventTags.code().into(),
        ),
        (
            "event ends before it starts",
            with_event(ev("e", json!([id(1)]), "2026-12-05", "2026-12-02")),
            "date_order".into(),
        ),
        (
            "view without conditions",
            file(vec![], vec![], vec![view(1, "Empty")], vec![]),
            ViewError::Empty.code().into(),
        ),
        (
            "view window 366 days",
            {
                let mut x = view(1, "W");
                x["window_basis"] = "due".into();
                x["window_days"] = 366.into();
                file(vec![], vec![], vec![x], vec![])
            },
            ViewError::Window.code().into(),
        ),
        (
            "view name with newline",
            {
                let mut x = v.clone();
                x["name"] = "a\nb".into();
                file(vec![], vec![], vec![x], vec![])
            },
            ViewError::NameChars.code().into(),
        ),
    ];
    for (what, f, want) in cases {
        refused(&router, &token, &before, bytes(&f), &want, what).await;
    }
}

/// APP002: unknown extra fields (a newer app's additions) at every level are
/// ignored, missing optional fields and `null` lists are defaults.
#[sqlx::test]
async fn unknown_fields_are_accepted(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let mut f = rich();
    f["future_top"] = json!({"a": [1, 2, 3]});
    for list in ["tags", "tasks", "views", "events"] {
        for r in f[list].as_array_mut().unwrap() {
            r["future_field"] = json!("x");
        }
    }
    f["tasks"][0]["recurrence"]["future_rule_field"] = json!(true);
    // Optional fields and lists may be missing or null.
    f["tags"][0].as_object_mut().unwrap().remove("created_at");
    f["tasks"][1]["tags"] = Value::Null;
    f["tasks"][2].as_object_mut().unwrap().remove("tags");
    f["events"][1]["pauses"] = Value::Null;
    f.as_object_mut().unwrap().remove("exported_at");
    f.as_object_mut().unwrap().remove("app_version");
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert_eq!(
        reply.location(),
        "/settings?notice=restored&tasks=11&tags=4&views=6&events=2"
    );
    let got = exported(&router, &token).await;
    assert!(
        got.to_string().find("future").is_none(),
        "unknown fields must not be stored"
    );
}

/// APP002-A3: a hostile title is stored as text and shown escaped.
#[sqlx::test]
async fn script_in_a_title_is_text_only(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let mut f = small();
    let evil = "<script>alert(1)</script><img src=x onerror=alert(2)>";
    f["tasks"][0]["title"] = evil.into();
    f["tags"][0]["name"] = "tag".into();
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert!(!reply.location().contains("script") && !reply.body.contains("script"));
    let home = send(&router, Call::get("/?view=all").session(&token)).await;
    assert_eq!(home.status, 200);
    assert!(
        !home.body.contains("<script>alert(1)"),
        "raw script in page"
    );
    assert!(!home.body.contains("<img src=x"), "raw img in page");
    assert!(
        home.body.contains("&lt;script&gt;alert(1)"),
        "title shown as text"
    );
}

/// APP002-A3: the restore body limit is 8 MiB on this route only; a file over it is
/// `backup_large` and stored nowhere; other routes still refuse bodies over
/// [`BODY_LIMIT`].
#[sqlx::test]
async fn upload_limit_is_8_mib_on_this_route_only(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    // A valid JSON file just over the limit (padded with spaces).
    let mut big = bytes(&small());
    big.extend(std::iter::repeat_n(b' ', 8 * 1024 * 1024 + 1024));
    let reply = restore(&router, Restore::new(&token, big)).await;
    assert_eq!(error_code(&reply), "backup_large");
    assert_eq!(exported(&router, &token).await, before);
    // The same file with the file field first: still too large, still no change.
    let mut big = bytes(&small());
    big.extend(std::iter::repeat_n(b' ', 9 * 1024 * 1024));
    let mut r = Restore::new(&token, big);
    r.file_first = true;
    assert_eq!(error_code(&restore(&router, r).await), "backup_large");
    assert_eq!(exported(&router, &token).await, before);
    // A file of several MiB (below the limit) is read.
    let mut fits = bytes(&small());
    fits.extend(std::iter::repeat_n(b' ', 5 * 1024 * 1024));
    assert!(
        restore(&router, Restore::new(&token, fits))
            .await
            .location()
            .starts_with("/settings?notice=restored")
    );
    // Other routes keep the general limit.
    // The right password with padding behind it: if the body were read, this would log in.
    let body = format!(
        "username=owner&password={}&pad={}",
        crate::auth::tests::harness::enc(PASSWORD),
        "a".repeat(BODY_LIMIT + 1)
    );
    let login = send(&router, Call::post(crate::auth::api::Login::PATH, body)).await;
    assert!(
        login.session_token().is_none(),
        "an oversized body was accepted"
    );
    let sessions = stored_texts(&pool, &SESSIONS).await;
    assert_eq!(sessions.len(), 1, "an oversized body created a session");
    let page = send(
        &router,
        Call::post("/settings", "x".repeat(BODY_LIMIT + 1)).session(&token),
    )
    .await;
    assert!(
        page.status == 413 || page.status == 405 || page.status == 404,
        "{}",
        page.status
    );
}

/// APP002-A4: a failing last record rolls everything back: the old data is
/// identical before and after (export compared), both through the route (the last
/// event is invalid) and inside the transaction (a duplicate that only the
/// database catches).
#[sqlx::test]
async fn a_failure_on_the_last_record_changes_nothing(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    let raw_before = download(&router, Some(&token)).await.body;
    // Through the route: everything valid except the last event.
    let mut f = rich();
    f["events"].as_array_mut().unwrap().push(json!({"id": id(409), "name": "Broken", "start_date": "2026-12-01", "end_date": "2026-12-02", "tags": [id(77)], "pauses": []}));
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert_eq!(error_code(&reply), "backup_refs");
    assert_eq!(exported(&router, &token).await, before);
    // Inside the transaction: a checked file whose last tag repeats the first one.
    let mut other = small();
    other["tags"] = json!([tag(1, "A"), tag(2, "B")]);
    let parsed = format::parse(&bytes(&other)).unwrap();
    let mut checked = check(&parsed, 1_900_000_000).unwrap();
    let mut dup = checked.tags[0].clone();
    dup.id = id(50);
    checked.tags.push(dup);
    let err = import::restore(&pool, &checked).await;
    assert!(err.is_err(), "duplicate tag key must fail in the database");
    let raw_after = download(&router, Some(&token)).await.body;
    let strip = |raw: &str| {
        let mut v: Value = serde_json::from_str(raw).unwrap();
        v.as_object_mut().unwrap().remove("exported_at");
        v
    };
    assert_eq!(strip(&raw_before), strip(&raw_after));
    // And a duplicate view id/name caught by the database on the last view.
    let mut other = small();
    let mut v1 = view(1, "One");
    v1["window_basis"] = "due".into();
    v1["window_days"] = 3.into();
    let mut v2 = view(2, "Two");
    v2["window_basis"] = "due".into();
    v2["window_days"] = 3.into();
    other["views"] = json!([v1, v2]);
    let mut checked = check(&format::parse(&bytes(&other)).unwrap(), 1_900_000_000).unwrap();
    checked.views[1].id = checked.views[0].id.clone();
    assert!(import::restore(&pool, &checked).await.is_err());
    assert_eq!(
        strip(&raw_before),
        strip(&download(&router, Some(&token)).await.body)
    );
}

/// APP002: sessions, password, subscriptions, VAPID keys and time zone are not
/// touched by a restore, and the file's own `time_zone` is not applied.
#[sqlx::test]
async fn restore_keeps_sessions_password_subscriptions_keys_and_zone(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let other = new_session(&pool).await.token;
    let vapid = keys::load_or_create(&pool).await.unwrap();
    store::save(
        &storage_of(&pool),
        "https://fcm.googleapis.com/fcm/send/keepme",
        &vapid.public,
        "AAAAAAAAAAAAAAAAAAAAAA",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE instance SET time_zone = 'Asia/Tokyo' WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let before = kept(&pool).await;
    assert!(before.contains("keepme"), "the subscription is stored");
    for file in [rich(), small(), file(vec![], vec![], vec![], vec![])] {
        let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
        assert!(reply.location().starts_with("/settings?notice=restored"));
        assert_eq!(kept(&pool).await, before);
    }
    // Both sessions still work, the old password still works, the new file's zone did not apply.
    for t in [&token, &other] {
        assert_eq!(
            send(&router, Call::get("/settings").session(t))
                .await
                .status,
            200
        );
    }
    let zone: String = sqlx::query_scalar("SELECT time_zone FROM instance WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(zone, "Asia/Tokyo");
    // Failed restores leave them alone too.
    let mut bad = Restore::new(&token, b"{".to_vec());
    bad.password = Some(PASSWORD);
    restore(&router, bad).await;
    assert_eq!(kept(&pool).await, before);
}

/// An owner with a push subscription, ready for scheduler runs.
async fn with_subscription(pool: &PgPool) {
    let vapid = keys::load_or_create(pool).await.unwrap();
    store::save(
        &storage_of(pool),
        "https://fcm.googleapis.com/fcm/send/sub1",
        &vapid.public,
        "AAAAAAAAAAAAAAAAAAAAAA",
    )
    .await
    .unwrap();
}

/// Unix seconds of a SQL timestamp.
async fn epoch(pool: &PgPool, ts: &str) -> i64 {
    sqlx::query_scalar("SELECT extract(epoch FROM $1::timestamptz)::bigint")
        .bind(ts)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// APP002-A6: reminders whose time has passed are marked sent on restore (a
/// scheduler run sends nothing, whatever the age), reminders in the future still
/// fire once.
#[sqlx::test]
async fn passed_reminders_are_marked_and_future_ones_still_fire(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    with_subscription(&pool).await;
    let mut tasks = Vec::new();
    for (n, due) in [(1, "2020-01-01"), (2, "2026-01-01"), (3, "2026-11-13")] {
        let mut t = task(n, &format!("past {n}"));
        t["due_date"] = due.into();
        t["remind_at"] = "09:00".into();
        tasks.push(t);
    }
    let mut future = task(4, "future one");
    future["due_date"] = "2099-06-01".into();
    future["remind_at"] = "10:00".into();
    tasks.push(future);
    let mut done = task(5, "done past");
    done["due_date"] = "2020-02-02".into();
    done["remind_at"] = "09:00".into();
    done["completed_at"] = "2020-02-01T00:00:00Z".into();
    tasks.push(done);
    let reply = restore(
        &router,
        Restore::new(&token, bytes(&file(vec![], tasks, vec![], vec![]))),
    )
    .await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    let marked: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT title, reminded_for::text FROM tasks ORDER BY title")
            .fetch_all(&pool)
            .await
            .unwrap();
    for (title, reminded) in &marked {
        match title.as_str() {
            "future one" => assert_eq!(reminded, &None),
            t if t.starts_with("past") => assert!(reminded.is_some(), "{t} not marked"),
            _ => {}
        }
    }
    let fake = RecordingPush::new();
    // Real time: nothing is due, no matter how old the passed ones are.
    let report = run_once(&pool, &storage_of(&pool), &fake, None)
        .await
        .unwrap();
    assert_eq!(
        (report.notified, report.stale, report.delivered),
        (0, 0, 0),
        "{report:?}"
    );
    // Just before the 2020 ones' stale limit and later: still nothing for them.
    let soon = epoch(&pool, "2020-01-01 09:00:30+00").await;
    run_once(&pool, &storage_of(&pool), &fake, Some(soon))
        .await
        .unwrap();
    assert!(fake.sent().is_empty(), "{:?}", fake.sent().len());
    // The future one fires once on its day.
    let day = epoch(&pool, "2099-06-01 10:00:30+00").await;
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(day))
        .await
        .unwrap();
    assert_eq!((report.notified, report.delivered), (1, 1), "{report:?}");
    assert_eq!(fake.sent().len(), 1);
    let again = run_once(&pool, &storage_of(&pool), &fake, Some(day))
        .await
        .unwrap();
    assert_eq!(again.notified, 0);
}

/// APP002-A6: a reminder that fires in the owner's zone is judged by the stored
/// zone (a reminder at 09:00 Tokyo on a day is passed while it is 23:00 UTC before).
#[sqlx::test]
async fn passed_reminders_use_the_stored_zone(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    sqlx::query("UPDATE instance SET time_zone = 'Pacific/Kiritimati' WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let today: String =
        sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Pacific/Kiritimati')::date::text")
            .fetch_one(&pool)
            .await
            .unwrap();
    let mut t = task(1, "zone task");
    t["due_date"] = today.clone().into();
    t["remind_at"] = "00:00".into();
    let reply = restore(
        &router,
        Restore::new(&token, bytes(&file(vec![], vec![t], vec![], vec![]))),
    )
    .await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let marked: Option<String> = sqlx::query_scalar("SELECT reminded_for::text FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        marked.as_deref(),
        Some(today.as_str()),
        "00:00 in the zone has passed"
    );
}

/// The small file with a weekly rule whose `weekday` and `weekdays` are these values;
/// `None` leaves `weekdays` out, like a file of an older app.
fn weekly_file(weekday: Value, weekdays: Option<Value>) -> Vec<u8> {
    mutated(|v| {
        let task = &mut v["tasks"][0];
        task["due_date"] = "2026-11-16".into();
        let mut r = rule("weekly", None, None, None, None, None, "2026-11-16");
        r["weekday"] = weekday;
        if let Some(list) = weekdays {
            set(&mut r, "weekdays", list);
        }
        task["recurrence"] = r;
    })
}

/// APP002: a file without `weekdays` (or with an empty list) restores its `weekday`.
#[sqlx::test]
async fn a_missing_weekdays_list_means_the_one_weekday(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    for (list, want) in [
        (None, "4"),
        (Some(Value::Null), "4"),
        (Some(json!([])), "4"),
        (Some(json!([4])), "4"),
        (Some(json!([4, 6])), "46"),
    ] {
        let what = format!("{list:?}");
        let file = weekly_file(4.into(), list);
        let reply = restore(&router, Restore::new(&token, file)).await;
        assert!(
            reply.location().starts_with("/settings?notice=restored"),
            "{what}: {}",
            reply.location()
        );
        let stored: String = sqlx::query_scalar("SELECT weekday FROM task_recurrence")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, want, "{what}");
    }
}

/// APP002-A3: a bad `weekdays` list is refused and nothing changes. Numbers must not
/// run together into a valid text (13 and 5, or 135, are not Monday, Wednesday and
/// Friday).
#[sqlx::test]
async fn bad_weekdays_lists_are_refused(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    for (weekday, list, want) in [
        (json!(135), None, "recur_invalid"),
        (json!(0), None, "recur_invalid"),
        (json!(-1), None, "recur_invalid"),
        (json!(4294967297i64), None, "recur_invalid"),
        (json!(13), Some(json!([13, 5])), "recur_invalid"),
        (json!(1), Some(json!([1, 35])), "recur_invalid"),
        (json!(5), Some(json!([5, 3, 1])), "recur_invalid"),
        (json!(1), Some(json!([1, 1])), "recur_invalid"),
        (json!(1), Some(json!([1, 8])), "recur_invalid"),
        (json!(1), Some(json!([1, -3])), "recur_invalid"),
        (json!(1), Some(json!(vec![1; 10_000])), "recur_invalid"),
        // The first day is not `weekday`.
        (json!(3), Some(json!([1, 3])), "backup_values"),
        (Value::Null, Some(json!([1, 3])), "backup_values"),
        // Wrong types.
        (json!(1), Some(json!("135")), "backup_values"),
        (json!(1), Some(json!([1, "3"])), "backup_values"),
    ] {
        let what = format!("{weekday} {list:?}");
        let what = what.get(..60).unwrap_or(&what);
        let file = weekly_file(weekday, list);
        refused(&router, &token, &before, file, want, what).await;
    }
    // Weekdays on a rule of another kind.
    let file = mutated(|v| {
        let task = &mut v["tasks"][0];
        task["due_date"] = "2026-11-16".into();
        let mut r = rule(
            "monthly_first",
            None,
            None,
            Some(1),
            None,
            None,
            "2026-11-16",
        );
        set(&mut r, "weekdays", json!([1, 3]));
        task["recurrence"] = r;
    });
    refused(
        &router,
        &token,
        &before,
        file,
        "recur_invalid",
        "other kind",
    )
    .await;
}

/// The small file with a weekly rule that has this `until`; `None` leaves the field
/// out, like a file of an older app.
fn until_file(until: Option<Value>) -> Vec<u8> {
    mutated(|v| {
        let task = &mut v["tasks"][0];
        task["due_date"] = "2026-11-16".into();
        let mut r = rule("weekly", None, None, Some(1), None, None, "2026-11-16");
        if let Some(until) = until {
            set(&mut r, "until", until);
        }
        task["recurrence"] = r;
    })
}

/// APP002: a file of an older app, without `until`, restores a rule that repeats
/// forever; `null` does too. A last day is restored, at the edges of the range and
/// before the due date as well.
#[sqlx::test]
async fn a_missing_until_means_forever(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    for (until, want) in [
        (Some(json!("2027-06-30")), Some("2027-06-30")),
        (None, None),
        (Some(json!("2000-01-01")), Some("2000-01-01")),
        (Some(Value::Null), None),
        (Some(json!("2100-12-31")), Some("2100-12-31")),
    ] {
        let what = format!("{until:?}");
        let reply = restore(&router, Restore::new(&token, until_file(until))).await;
        assert!(
            reply.location().starts_with("/settings?notice=restored"),
            "{what}: {}",
            reply.location()
        );
        let stored: Option<String> = sqlx::query_scalar("SELECT until::text FROM task_recurrence")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored.as_deref(), want, "{what}");
    }
}

/// APP002-A3: a bad `until` is refused and nothing changes.
#[sqlx::test]
async fn a_bad_until_is_refused(pool: PgPool) {
    let (router, token, before) = loaded(&pool).await;
    for (until, want) in [
        (json!("x"), "date_invalid"),
        (json!("2027-06-31"), "date_invalid"),
        (json!("2027-6-30"), "date_invalid"),
        (json!("2027-06-30T00:00:00Z"), "date_invalid"),
        (json!("infinity"), "date_invalid"),
        (json!("\u{0}"), "date_invalid"),
        (json!("1999-12-31"), "date_range"),
        (json!("2101-01-01"), "date_range"),
        (json!(20270630), "backup_values"),
        (json!(true), "backup_values"),
        (json!(["2027-06-30"]), "backup_values"),
    ] {
        let what = until.to_string();
        let file = until_file(Some(until));
        refused(&router, &token, &before, file, want, &what).await;
    }
}
