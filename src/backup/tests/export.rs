//! APP001 backup: session, headers, secrets, content, and the export, restore,
//! export round trip with ids and links.

use crate::storage::file::Storage;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use leptos::server_fn::ServerFn;
use serde_json::Value;

use super::*;
use crate::{
    auth::tests::harness::{BAD_ORIGINS, Call, expire_session, new_session, send},
    reminders::{keys, store},
    tasks::{book::records::Task, recurrence::Rule},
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
#[tokio::test]
async fn download_without_a_session_is_401_with_no_body() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    load_rich(&router, &token).await;
    let other = new_session(&storage).await.token;
    send(
        &router,
        Call::post(crate::auth::api::Logout::PATH, "").session(&other),
    )
    .await;
    let expired = new_session(&storage).await.token;
    expire_session(&storage, &expired).await;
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
#[tokio::test]
async fn download_headers() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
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
#[tokio::test]
async fn empty_instance_exports_a_valid_file() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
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
#[tokio::test]
async fn export_has_every_record_with_all_fields() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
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
    // Records of the same moment in a file are a microsecond apart afterwards, in its order.
    for list in ["tasks", "views", "events"] {
        for (i, record) in got[list].as_array_mut().unwrap().iter_mut().enumerate() {
            assert_eq!(record["id"], want[list][i]["id"], "{list}");
            let at = record["created_at"].as_str().unwrap();
            let shift = if i == 0 {
                String::new()
            } else {
                format!(".{i:06}").trim_end_matches('0').to_owned()
            };
            let second = at.strip_suffix(&format!("{shift}Z")).expect(at);
            record["created_at"] = format!("{second}Z").into();
        }
    }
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
#[tokio::test]
async fn export_contains_no_secrets() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    load_rich(&router, &token).await;
    let vapid = keys::load_or_create_stored(&storage).await.unwrap();
    store::save(
        &storage,
        "https://fcm.googleapis.com/fcm/send/secret-endpoint-xyz",
        &vapid.public,
        "AAAAAAAAAAAAAAAAAAAAAA",
    )
    .await
    .unwrap();
    new_session(&storage).await;
    let raw = download(&router, Some(&token)).await.body;
    let hash = password_hash(&storage).await;
    let pair = stored_texts(&storage, &KEYS).await.remove(0).1;
    let pair: Value = serde_json::from_str(&pair).unwrap();
    let private = pair["private"].as_str().unwrap().to_owned();
    let sessions = stored_texts(&storage, &SESSIONS).await;
    assert_eq!(sessions.len(), 2);
    assert_eq!(stored_texts(&storage, &SUBSCRIPTIONS).await.len(), 1);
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
    // The hash of each token as it is stored, and in two other spellings.
    for (key, _) in sessions {
        let digest = URL_SAFE_NO_PAD.decode(&key).unwrap();
        needles.push(digest.iter().map(|byte| format!("{byte:02x}")).collect());
        needles.push(STANDARD.encode(&digest));
        needles.push(key);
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
#[tokio::test]
async fn round_trip_is_identical() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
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
#[tokio::test]
async fn round_trip_of_data_made_by_the_app() {
    let storage = Storage::in_memory();
    use crate::tasks::{
        book::create::NewTask, custom_views::ViewForm, events::EventForm, recurrence::RecurFields,
    };
    let (router, token) = owner(&storage).await;
    let now = clock::now() / SECOND;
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
        data::create(
            &storage,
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
            now - 1000 + i as i64 * 61,
        )
        .await;
    }
    let (done, _) = data::tasks(&storage).await.remove(0);
    data::set_completed(&storage, &done, true, "2026-12-03", now - 500).await;
    let tag = data::tag_handle(&storage, "Chores").await;
    data::create_view(
        &storage,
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
        now - 400,
    )
    .await;
    let paused = done;
    data::create_event(
        &storage,
        &EventForm {
            name: "Away",
            start: "2026-12-10",
            end: "2026-12-12",
            tags: &tag,
            pauses: &paused,
        },
        now - 300,
    )
    .await;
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
#[tokio::test]
async fn ids_and_view_links_survive_a_restore() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let mut f = rich();
    // Make the tag view and the views distinguishable by their tasks.
    f["tasks"][10]["title"] = "Unique untagged".into();
    // The tagged task's fixture dates (2026-11) would become overdue and put
    // it in Today, the fallback of the unknown tag view below. Far-future dates keep
    // it out of Today for good, so that check is about the tag only.
    assert_eq!(f["tasks"][9]["title"], "Plain with everything");
    f["tasks"][9]["due_date"] = "2099-11-25".into();
    f["tasks"][9]["start_date"] = "2099-11-20".into();
    load_rich_file(&router, &token, &f).await;
    let tag_task = "Plain with everything";
    let tasks = data::tasks(&storage).await.into_iter();
    let ids: Vec<String> = tasks.map(|(id, _)| id).collect();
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
#[tokio::test]
async fn download_gives_no_cors_grant_and_only_get() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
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
#[tokio::test]
async fn several_weekdays_round_trip() {
    let storage = Storage::in_memory();
    use crate::tasks::{book::create::NewTask, recurrence::RecurFields};
    let (router, token) = owner(&storage).await;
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
        data::create(&storage, &new, clock::now() / SECOND).await;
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
    let tasks = data::tasks(&storage).await.into_iter();
    let mut stored: Vec<String> = tasks
        .filter_map(|(_, task)| match task.repeat?.rule {
            Rule::Weekly { weekdays } => Some(weekdays.to_string()),
            _ => None,
        })
        .collect();
    stored.sort();
    assert_eq!(stored, ["1234567", "3", "357"]);
}

/// `design/backup-format.md`: a last day is exported as `until` (also of an ended
/// rule), left out for a rule that repeats forever, and survives a restore.
#[tokio::test]
async fn the_last_day_round_trips() {
    let storage = Storage::in_memory();
    use crate::tasks::{book::create::NewTask, recurrence::RecurFields};
    let (router, token) = owner(&storage).await;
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
        data::create(&storage, &new, clock::now() / SECOND).await;
    }
    let (ended, _) = data::task_called(&storage, "ended").await;
    data::set_completed(&storage, &ended, true, "2026-12-03", clock::now() / SECOND).await;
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
    let mut tasks = data::tasks(&storage).await;
    tasks.sort_by_key(|(_, task)| task.title.clone());
    let until = |task: &Task| task.repeat.as_ref()?.until.map(|day| day.to_string());
    let stored: Vec<Option<String>> = tasks.iter().map(|(_, task)| until(task)).collect();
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
#[tokio::test]
async fn joined_emoji_round_trip() {
    let storage = Storage::in_memory();
    use crate::tasks::{
        book::create::NewTask, custom_views::ViewForm, events::EventForm, recurrence::RecurFields,
    };
    /// The stored title, description, view name and event name.
    async fn stored(storage: &Storage) -> (String, String, String, String) {
        data::look(storage, |book| {
            let (_, task) = book.tasks.iter().next().unwrap();
            (
                task.title.clone(),
                task.description.clone().unwrap(),
                book.views.iter().next().unwrap().1.name.clone(),
                book.events.iter().next().unwrap().1.name.clone(),
            )
        })
        .await
    }
    let (router, token) = owner(&storage).await;
    let coder = "\u{1F469}\u{1F3FD}\u{200D}\u{1F4BB}";
    let persian = "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0645}";
    let want = (
        format!("Call {coder}"),
        format!("{persian}\n{coder}"),
        format!("View {coder}"),
        format!("Event {coder}"),
    );
    let task = data::create(
        &storage,
        &NewTask {
            title: &format!("{} #Work", want.0),
            due: "",
            start: "",
            tags: "",
            recur: RecurFields::default(),
            remind: "",
        },
        clock::now() / SECOND,
    )
    .await;

    data::change_at(&storage, 0, |book, _| {
        book.update_description(&task, &want.1).unwrap();
    })
    .await;
    let tag = data::tag_handle(&storage, "Work").await;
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
    data::create_view(&storage, &view, clock::now() / SECOND).await;
    let event = EventForm {
        name: &want.3,
        start: "2026-12-10",
        end: "2026-12-12",
        tags: &tag,
        pauses: "",
    };
    data::create_event(&storage, &event, clock::now() / SECOND).await;
    assert_eq!(stored(&storage).await, want);

    let before = exported(&router, &token).await;
    let raw = download(&router, Some(&token)).await.body;
    let reply = restore(&router, Restore::new(&token, raw.into_bytes())).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(stored(&storage).await, want);
    assert_eq!(exported(&router, &token).await, before);
}
