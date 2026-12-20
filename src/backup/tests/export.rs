//! APP001 backup: session, headers, secrets, content, and the export, restore,
//! export round trip with ids and links.

use leptos::server_fn::ServerFn;
use serde_json::Value;
use sqlx::PgPool;

use super::*;
use crate::{
    auth::{
        session,
        tests::harness::{BAD_ORIGINS, Call, send},
    },
    reminders::{keys, store},
};

/// Sorts the lists of an export by id so two files compare independent of order.
fn sorted(mut value: Value) -> Value {
    for list in ["tags", "tasks", "views", "events"] {
        value[list]
            .as_array_mut()
            .unwrap()
            .sort_by_key(|r| r["id"].as_str().unwrap().to_owned());
    }
    value
}

/// Loads the rich fixture through the restore route.
async fn load_rich(router: &axum::Router, token: &str) -> Value {
    let fixture = rich();
    let reply = restore(router, Restore::new(token, bytes(&fixture))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    fixture
}

/// APP001-A1: no, garbage, expired and logged-out cookies get 401 with an empty body.
#[sqlx::test]
async fn download_without_a_session_is_401_with_no_body(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    load_rich(&router, &token).await;
    let other = session::create(&pool).await.unwrap().token;
    send(
        &router,
        Call::post(crate::auth::api::Logout::PATH, "").session(&other),
    )
    .await;
    let expired = session::create(&pool).await.unwrap().token;
    sqlx::query("UPDATE sessions SET expires_at = now() - interval '1 minute' WHERE token_hash <> (SELECT token_hash FROM sessions ORDER BY id LIMIT 1) AND id = (SELECT max(id) FROM sessions)")
        .execute(&pool)
        .await
        .unwrap();
    for cookie in [
        None,
        Some("garbage"),
        Some(expired.as_str()),
        Some(other.as_str()),
    ] {
        let reply = download(&router, cookie).await;
        assert_eq!(reply.status, 401, "{cookie:?}");
        assert!(reply.body.is_empty(), "{cookie:?}: {}", reply.body);
        assert!(!reply.body.contains("Weekly"));
    }
}

/// APP001-A3, A4: headers of the download.
#[sqlx::test]
async fn download_headers(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let reply = download(&router, Some(&token)).await;
    assert_eq!(reply.status, 200);
    let h = |name: &str| {
        reply
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    assert_eq!(h("content-type"), "application/json");
    assert_eq!(h("cache-control"), "private, no-store");
    assert_eq!(h("x-content-type-options"), "nosniff");
    let disposition = h("content-disposition");
    let name = disposition
        .strip_prefix("attachment; filename=\"bocka-backup-")
        .and_then(|r| r.strip_suffix(".json\""))
        .unwrap_or_else(|| panic!("{disposition}"));
    assert_eq!(name.len(), 10, "{disposition}");
    assert!(
        name.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 {
            b == b'-'
        } else {
            b.is_ascii_digit()
        }),
        "{disposition}"
    );
    for (key, _) in reply.headers.iter() {
        assert!(
            !key.as_str().starts_with("access-control-"),
            "CORS header {key}"
        );
    }
    // A hostile tz cookie does not reach the file name.
    let tz = send(
        &router,
        Call::get("/settings/backup.json")
            .session(&token)
            .tz("x\"y;evil"),
    )
    .await;
    assert_eq!(tz.status, 200);
    let d = tz
        .headers
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(!d.contains("evil"), "{d}");
}

/// APP001: an empty instance gives a valid version 1 file with empty lists.
#[sqlx::test]
async fn empty_instance_exports_a_valid_file(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let value = exported(&router, &token).await;
    assert_eq!(value["format"], "bocka-backup");
    assert_eq!(value["version"], 1);
    for list in ["tags", "tasks", "views", "events"] {
        assert_eq!(value[list].as_array().unwrap().len(), 0, "{list}");
    }
    assert!(value["app_version"].is_string());
    assert_eq!(value["time_zone"], "UTC");
}

/// APP001: the file has every record with all its fields; ids are the UUIDs of the
/// restored file, references are consistent, instants are RFC 3339 UTC.
#[sqlx::test]
async fn export_has_every_record_with_all_fields(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let fixture = load_rich(&router, &token).await;
    let raw = download(&router, Some(&token)).await.body;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert!(value["exported_at"].as_str().unwrap().ends_with('Z'));
    let got = exported(&router, &token).await;
    let mut want = fixture.clone();
    want.as_object_mut().unwrap().remove("exported_at");
    // Informational fields differ by design.
    for key in ["app_version", "time_zone"] {
        want.as_object_mut().unwrap().remove(key);
    }
    let mut got = got;
    got.as_object_mut().unwrap().remove("app_version");
    got.as_object_mut().unwrap().remove("time_zone");
    assert_eq!(sorted(got.clone()), sorted(want));
    assert_eq!(got["tasks"].as_array().unwrap().len(), 11);
    assert_eq!(got["views"].as_array().unwrap().len(), 6);
    assert_eq!(got["events"].as_array().unwrap().len(), 2);
    // Reference consistency.
    let ids = |list: &str| -> Vec<String> {
        got[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let (tags, tasks) = (ids("tags"), ids("tasks"));
    for list in ["tasks", "views", "events"] {
        for record in got[list].as_array().unwrap() {
            for t in record["tags"].as_array().unwrap() {
                assert!(tags.contains(&t.as_str().unwrap().to_owned()));
            }
            for p in record
                .get("pauses")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                assert!(tasks.contains(&p.as_str().unwrap().to_owned()));
            }
        }
    }
}

/// APP001-A2: the file holds no hash, session token, push endpoint or key, VAPID key
/// (checked in the bytes), and no secret-sounding field names.
#[sqlx::test]
async fn export_contains_no_secrets(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    load_rich(&router, &token).await;
    let vapid = keys::load_or_create(&pool).await.unwrap();
    store::save(
        &pool,
        "https://fcm.googleapis.com/fcm/send/secret-endpoint-xyz",
        &vapid.public,
        "AAAAAAAAAAAAAAAAAAAAAA",
    )
    .await
    .unwrap();
    session::create(&pool).await.unwrap();
    let raw = download(&router, Some(&token)).await.body;
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM instance WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let private: String = sqlx::query_scalar("SELECT vapid_private FROM instance WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let hashes: Vec<(String, String)> = sqlx::query_as(
        "SELECT encode(token_hash, 'hex'), encode(token_hash, 'base64') FROM sessions",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut needles = vec![
        hash.clone(),
        "argon2".to_owned(),
        private,
        vapid.public.clone(),
        "secret-endpoint-xyz".to_owned(),
        "AAAAAAAAAAAAAAAAAAAAAA".to_owned(),
        token.clone(),
        PASSWORD.to_owned(),
    ];
    for (hex, b64) in hashes {
        needles.push(hex);
        needles.push(b64);
    }
    for needle in needles {
        assert!(!raw.contains(&needle), "export contains {needle}");
    }
    let lower = raw.to_lowercase();
    for word in [
        "password",
        "token",
        "session",
        "endpoint",
        "vapid",
        "p256dh",
        "subscription",
    ] {
        assert!(!lower.contains(word), "export mentions {word}");
    }
}

/// APP001: export, restore of that export, export gives the same content apart
/// from `exported_at`, with rich data; the second restore is a no-op in content.
#[sqlx::test]
async fn round_trip_is_identical(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    load_rich(&router, &token).await;
    let first = download(&router, Some(&token)).await.body;
    let reply = restore(&router, Restore::new(&token, first.clone().into_bytes())).await;
    assert!(
        reply
            .location()
            .starts_with("/settings?notice=restored&tasks=11&tags=4&views=6&events=2"),
        "{}",
        reply.location()
    );
    let second = download(&router, Some(&token)).await.body;
    let strip = |raw: &str| {
        let mut v: Value = serde_json::from_str(raw).unwrap();
        v.as_object_mut().unwrap().remove("exported_at");
        v
    };
    assert_eq!(strip(&first), strip(&second));
    // And a third time through the second file, to be sure it is a fixed point.
    restore(&router, Restore::new(&token, second.into_bytes())).await;
    assert_eq!(strip(&first), exported(&router, &token).await);
}

/// APP001/APP002: data made through the app's own functions (not a file) survives
/// export and restore unchanged.
#[sqlx::test]
async fn round_trip_of_data_made_by_the_app(pool: PgPool) {
    use crate::tasks::{
        custom_views::ViewForm,
        event_store::create_event,
        events::EventForm,
        recurrence::RecurFields,
        service::{NewTask, create, set_completed},
        view_store::create_view,
    };
    let (router, token) = owner(&pool).await;
    let now: i64 = sqlx::query_scalar("SELECT extract(epoch FROM now())::bigint")
        .fetch_one(&pool)
        .await
        .unwrap();
    let rules = [
        ("weekly", "", "", "3", "", ""),
        ("monthly_day", "", "", "", "", "15"),
        ("monthly_first", "", "", "", "", ""),
        ("monthly_last", "", "", "", "", ""),
        ("yearly", "", "", "", "3", "9"),
        ("interval", "2", "week", "", "", ""),
        ("after_done", "4", "day", "", "", ""),
    ];
    for (i, (kind, n, unit, weekday, month, day)) in rules.into_iter().enumerate() {
        let title = format!("Repeating {i} #Chores");
        let made = create(
            &pool,
            &NewTask {
                title: &title,
                due: "2026-12-03",
                start: "",
                tags: "",
                recur: RecurFields {
                    until: "",
                    recur: kind,
                    n,
                    unit,
                    weekday,
                    month,
                    day,
                },
                remind: "09:00",
            },
            Some(now - 1000 + i as i64 * 61),
        )
        .await
        .unwrap();
        let _ = made;
    }
    let done: String = sqlx::query_scalar("SELECT public_id::text FROM tasks ORDER BY id LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    set_completed(&pool, &done, true, "2026-12-03", "UTC", Some(now - 500))
        .await
        .unwrap();
    let tag: String = sqlx::query_scalar("SELECT public_id::text FROM tags LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    create_view(
        &pool,
        &ViewForm {
            name: "Chores view",
            match_mode: "all",
            tags: &tag,
            start_from: "",
            start_to: "",
            due_from: "",
            due_to: "",
            window_basis: "",
            window_days: "",
        },
        Some(now - 400),
    )
    .await
    .unwrap();
    let paused: String =
        sqlx::query_scalar("SELECT public_id::text FROM tasks ORDER BY id LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    create_event(
        &pool,
        &EventForm {
            name: "Away",
            start: "2026-12-10",
            end: "2026-12-12",
            tags: &tag,
            pauses: &paused,
        },
        Some(now - 300),
    )
    .await
    .unwrap();
    let before = exported(&router, &token).await;
    assert_eq!(before["tasks"].as_array().unwrap().len(), 7);
    let raw = download(&router, Some(&token)).await.body;
    let reply = restore(&router, Restore::new(&token, raw.into_bytes())).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(exported(&router, &token).await, before);
}

/// APP002: ids are kept, so `/?view=tag:<uuid>`, `custom:` and `event:` links of the
/// file work after the restore and show the right tasks.
#[sqlx::test]
async fn ids_and_view_links_survive_a_restore(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let mut f = rich();
    // Make the tag view and the views distinguishable by their tasks.
    f["tasks"][10]["title"] = "Unique untagged".into();
    // GAP-94: the tagged task's fixture dates (2026-11) would become overdue and put
    // it in Today, the fallback of the unknown tag view below. Far-future dates keep
    // it out of Today for good, so that check is about the tag only.
    assert_eq!(f["tasks"][9]["title"], "Plain with everything");
    f["tasks"][9]["due_date"] = "2099-11-25".into();
    f["tasks"][9]["start_date"] = "2099-11-20".into();
    load_rich_file(&router, &token, &f).await;
    let tag_task = "Plain with everything";
    let ids: Vec<String> = sqlx::query_scalar("SELECT public_id::text FROM tasks ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    for n in 101..=111 {
        assert!(ids.contains(&id(n)), "task {n} id kept");
    }
    let page = send(
        &router,
        Call::get(&format!("/?view=tag:{}", id(3))).session(&token),
    )
    .await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains(tag_task), "{}", page.body);
    assert!(page.body.contains("Water plants"));
    assert!(!page.body.contains("Unique untagged"));
    for link in [
        format!("custom:{}", id(301)),
        format!("custom:{}", id(305)),
        format!("event:{}", id(401)),
        format!("event:{}", id(402)),
    ] {
        let page = send(
            &router,
            Call::get(&format!("/?view={link}")).session(&token),
        )
        .await;
        assert_eq!(page.status, 200, "{link}");
        assert!(
            page.body.contains(&format!("view={link}")),
            "{link} in pane"
        );
        assert!(page.body.contains("aria-current=\"page\""), "{link}");
    }
    let page = send(
        &router,
        Call::get(&format!("/?view=event:{}", id(401))).session(&token),
    )
    .await;
    assert!(page.body.contains("2 tasks paused"), "{}", page.body);
    // A tag that is not in the file is gone.
    let gone = send(
        &router,
        Call::get(&format!("/?view=tag:{}", id(99))).session(&token),
    )
    .await;
    assert!(!gone.body.contains(tag_task));
}

/// Loads `file` through the restore route and asserts success.
async fn load_rich_file(router: &axum::Router, token: &str, file: &Value) {
    let reply = restore(router, Restore::new(token, bytes(file))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
}

/// The download needs no Origin (a plain GET) but stays a GET only: other methods
/// are refused and cross-site Origins give no CORS grant.
#[sqlx::test]
async fn download_gives_no_cors_grant_and_only_get(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    for origin in BAD_ORIGINS.into_iter().flatten() {
        let reply = send(
            &router,
            Call::get("/settings/backup.json")
                .session(&token)
                .header("origin", origin),
        )
        .await;
        assert!(
            reply.headers.get("access-control-allow-origin").is_none(),
            "{origin}"
        );
        assert!(
            reply
                .headers
                .get("access-control-allow-credentials")
                .is_none()
        );
    }
    let post = send(
        &router,
        Call::post("/settings/backup.json", "").session(&token),
    )
    .await;
    assert!(post.status == 405 || post.status == 404, "{}", post.status);
    assert!(!post.body.contains("\"tasks\""));
}

/// APP001/APP002: a rule on several weekdays is exported with the list `weekdays` and
/// its first day as `weekday`, a rule on one day without the list; both survive a
/// restore.
#[sqlx::test]
async fn several_weekdays_round_trip(pool: PgPool) {
    use crate::tasks::{
        recurrence::RecurFields,
        service::{NewTask, create},
    };
    let (router, token) = owner(&pool).await;
    for (title, weekday) in [("one", "3"), ("several", "357"), ("daily", "1234567")] {
        let new = NewTask {
            title,
            due: "2026-12-03",
            recur: RecurFields {
                recur: "weekly",
                weekday,
                ..Default::default()
            },
            ..Default::default()
        };
        create(&pool, &new, None).await.unwrap();
    }
    let first = exported(&router, &token).await;
    let rule_of = |title: &str| {
        let tasks = first["tasks"].as_array().unwrap();
        let task = tasks.iter().find(|t| t["title"] == title).unwrap();
        task["recurrence"].as_object().unwrap().clone()
    };
    assert_eq!(rule_of("one")["weekday"], 3);
    assert!(!rule_of("one").contains_key("weekdays"));
    assert_eq!(rule_of("several")["weekday"], 3);
    assert_eq!(rule_of("several")["weekdays"], json!([3, 5, 7]));
    assert_eq!(rule_of("daily")["weekday"], 1);
    assert_eq!(rule_of("daily")["weekdays"], json!([1, 2, 3, 4, 5, 6, 7]));

    let reply = restore(&router, Restore::new(&token, bytes(&first))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(exported(&router, &token).await, first);
    let stored: Vec<String> =
        sqlx::query_scalar("SELECT weekday FROM task_recurrence ORDER BY weekday")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(stored, ["1234567", "3", "357"]);
}

/// `design/backup-format.md`: a last day is exported as `until` (also of an ended
/// rule), left out for a rule that repeats forever, and survives a restore.
#[sqlx::test]
async fn the_last_day_round_trips(pool: PgPool) {
    use crate::tasks::{
        recurrence::RecurFields,
        service::{NewTask, create, set_completed},
    };
    let (router, token) = owner(&pool).await;
    for (title, until) in [
        ("forever", ""),
        ("until", "2027-06-30"),
        ("before due", "2026-12-01"),
        ("ended", "2026-12-04"),
    ] {
        let new = NewTask {
            title,
            due: "2026-12-03",
            recur: RecurFields {
                recur: "weekly",
                weekday: "4",
                until,
                ..Default::default()
            },
            ..Default::default()
        };
        create(&pool, &new, None).await.unwrap();
    }
    let ended: String =
        sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE title = 'ended'")
            .fetch_one(&pool)
            .await
            .unwrap();
    set_completed(&pool, &ended, true, "2026-12-03", "UTC", None)
        .await
        .unwrap();
    let first = exported(&router, &token).await;
    let rule_of = |title: &str| {
        let tasks = first["tasks"].as_array().unwrap();
        let task = tasks.iter().find(|t| t["title"] == title).unwrap();
        task["recurrence"].as_object().unwrap().clone()
    };
    assert!(!rule_of("forever").contains_key("until"));
    assert_eq!(rule_of("until")["until"], "2027-06-30");
    assert_eq!(rule_of("before due")["until"], "2026-12-01");
    assert_eq!(rule_of("ended")["until"], "2026-12-04");
    assert_eq!(rule_of("ended")["active"], false);

    let reply = restore(&router, Restore::new(&token, bytes(&first))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(exported(&router, &token).await, first);
    let stored: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT r.until::text FROM task_recurrence r JOIN tasks t ON t.id = r.task_id
          ORDER BY t.title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let day = |text: &str| Some(text.to_owned());
    assert_eq!(
        stored,
        [
            day("2026-12-01"),
            day("2026-12-04"),
            None,
            day("2027-06-30")
        ]
    );
}

/// task-model.md "Joining characters": a joined emoji in a task, a view and an event
/// is stored byte for byte and survives export and restore.
#[sqlx::test]
async fn joined_emoji_round_trip(pool: PgPool) {
    use crate::tasks::{
        custom_views::ViewForm,
        edit::update_description,
        event_store::create_event,
        events::EventForm,
        recurrence::RecurFields,
        service::{NewTask, create},
        view_store::create_view,
    };
    /// The stored title, description, view name and event name.
    async fn stored(pool: &PgPool) -> (String, String, String, String) {
        sqlx::query_as(
            "SELECT (SELECT title FROM tasks), (SELECT description FROM tasks),
                    (SELECT name FROM views), (SELECT name FROM events)",
        )
        .fetch_one(pool)
        .await
        .unwrap()
    }
    let (router, token) = owner(&pool).await;
    let coder = "\u{1F469}\u{1F3FD}\u{200D}\u{1F4BB}";
    let persian = "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0645}";
    let want = (
        format!("Call {coder}"),
        format!("{persian}\n{coder}"),
        format!("View {coder}"),
        format!("Event {coder}"),
    );
    create(
        &pool,
        &NewTask {
            title: &format!("{} #Work", want.0),
            due: "",
            start: "",
            tags: "",
            recur: RecurFields::default(),
            remind: "",
        },
        None,
    )
    .await
    .unwrap();
    let task: String = sqlx::query_scalar("SELECT public_id::text FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    update_description(&pool, &task, &want.1).await.unwrap();
    let tag: String = sqlx::query_scalar("SELECT public_id::text FROM tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    let view = ViewForm {
        name: &want.2,
        match_mode: "all",
        tags: &tag,
        start_from: "",
        start_to: "",
        due_from: "",
        due_to: "",
        window_basis: "",
        window_days: "",
    };
    create_view(&pool, &view, None).await.unwrap();
    let event = EventForm {
        name: &want.3,
        start: "2026-12-10",
        end: "2026-12-12",
        tags: &tag,
        pauses: "",
    };
    create_event(&pool, &event, None).await.unwrap();
    assert_eq!(stored(&pool).await, want);

    let before = exported(&router, &token).await;
    let raw = download(&router, Some(&token)).await.body;
    let reply = restore(&router, Restore::new(&token, raw.into_bytes())).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(stored(&pool).await, want);
    assert_eq!(exported(&router, &token).await, before);
}
