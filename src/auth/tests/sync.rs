//! `POST /sync` and the pages of the router that the server uses ([`crate::router::build`]):
//! who may sync, what a device without a session is told, which requests are refused, and
//! that no page has a task in it (APP010-A1, A4, A7, `design/sync.md`). What the sync does
//! with the changes is tested in `src/sync/tests.rs`.

use std::process::Command;

use axum::{
    Router,
    http::{StatusCode, header},
};
use leptos::{config::LeptosOptions, server_fn::ServerFn};
use serde_json::{Value, json};

use super::{
    PASSWORD,
    harness::*,
    headers::{check_page, check_plain},
    login, set_up, state,
};
use crate::{
    auth::{
        api::{ChangePassword, Logout, LogoutOthers},
        cli, session,
    },
    clock::{self, DAY},
    storage::file::Storage,
    sync::{
        Answer, MAX_OPS, NoSession, REQUEST_LIMIT_BYTES,
        copy::Taken,
        tests::{Device, Server},
    },
};

/// Something that only the owner's texts have.
const MARK: &str = "Zebrafinch";

/// The router as the server uses it.
fn real(storage: &Storage) -> Router {
    let options = LeptosOptions::builder()
        .output_name("bocka")
        .site_root("target/site")
        .build();
    crate::router::build(state_of(storage), options)
}

/// A request to sync with this body.
fn sync(body: impl Into<String>) -> Call<'static> {
    Call::post("/sync", body)
}

/// Creating a task, with [`MARK`] in its title and tag.
fn create() -> Value {
    json!({"CreateTask": {"title": format!("{MARK} title #{MARK}"), "due_date": "",
        "start_date": "", "view": "all"}})
}

/// A new device's first request, as JSON.
fn first_request() -> Value {
    serde_json::to_value(Device::new().ask(clock::now())).unwrap()
}

/// Sends what waits on a device and takes the answer over.
async fn exchange(router: &Router, token: &str, device: &mut Device) -> Taken {
    let request = device.ask(clock::now());
    let body = serde_json::to_string(&request).unwrap();
    let reply = send(router, sync(body).session(token)).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let answer: Answer = serde_json::from_str(&reply.body).unwrap();
    device.take(&request, answer, clock::now())
}

/// What a device with this session is told: 401 and whether it must delete its data.
async fn is_ended(router: &Router, token: &str) -> bool {
    let reply = send(router, sync("{}").session(token)).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{}", reply.body);
    let NoSession { ended } = serde_json::from_str(&reply.body).unwrap();
    ended
}

/// Two devices sync over HTTP, and no answer may be stored by a browser or proxy.
#[tokio::test]
async fn devices_sync_over_http() {
    let storage = Storage::in_memory();
    let (router, token) = (real(&storage), set_up_and_log_in(&storage).await);
    let other_token = new_session(&storage).await.token;
    let (mut one, mut two) = (Device::new(), Device::new());
    exchange(&router, &token, &mut one).await;
    one.done(create(), clock::now());
    exchange(&router, &token, &mut one).await;
    assert_eq!(one.waiting(), []);
    assert_eq!(
        exchange(&router, &other_token, &mut two).await,
        Taken::Copied(true)
    );
    let server = Server {
        storage: storage.clone(),
    };
    assert_eq!(two.texts(), server.texts().await);
    assert_eq!(two.book().tasks.len(), 1);

    let reply = send(&router, sync(first_request().to_string()).session(&token)).await;
    assert_eq!(reply.headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(reply.headers[header::CONTENT_TYPE], "application/json");
    check_plain("/sync", &reply);
}

/// Without a session nothing is read, made or told, whatever is sent. Without a cookie, or
/// with one that no session ever had, the device keeps its data.
#[tokio::test]
async fn nothing_happens_without_a_session() {
    let storage = Storage::in_memory();
    let router = real(&storage);
    // Before the first setup too.
    let reply = send(&router, sync(first_request().to_string())).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    let token = set_up_and_log_in(&storage).await;
    let mut device = Device::new();
    exchange(&router, &token, &mut device).await;
    device.done(create(), clock::now());
    let body = serde_json::to_string(&device.ask(clock::now())).unwrap();
    let unknown = session::new_token().unwrap();
    for cookie in [None, Some(""), Some("garbage"), Some(unknown.as_str())] {
        let mut call = sync(body.clone());
        if let Some(cookie) = cookie {
            call = call.session(cookie);
        }
        let reply = send(&router, call).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(reply.body, r#"{"ended":false}"#, "{cookie:?}");
        assert_eq!(reply.headers[header::CACHE_CONTROL], "private, no-store");
    }
    let server = Server { storage };
    assert_eq!(server.book().await.tasks.len(), 0);
}

/// Another site can't sync with the owner's cookie, nor learn whether there is a session.
#[tokio::test]
async fn a_foreign_origin_is_refused_first() {
    let storage = Storage::in_memory();
    let (router, token) = (real(&storage), set_up_and_log_in(&storage).await);
    let mut device = Device::new();
    exchange(&router, &token, &mut device).await;
    device.done(create(), clock::now());
    let body = serde_json::to_string(&device.ask(clock::now())).unwrap();
    for origin in BAD_ORIGINS {
        for call in [sync(body.clone()).session(&token), sync(body.clone())] {
            let reply = send(&router, call.origin(origin)).await;
            assert_eq!(reply.status, StatusCode::FORBIDDEN, "{origin:?}");
            assert_eq!(reply.body, "origin", "{origin:?}");
        }
    }
    let server = Server { storage };
    assert_eq!(server.book().await.tasks.len(), 0);
}

/// Only `POST` syncs: an address that is opened does nothing.
#[tokio::test]
async fn other_methods_are_refused() {
    let storage = Storage::in_memory();
    let (router, token) = (real(&storage), set_up_and_log_in(&storage).await);
    for method in ["GET", "PUT", "DELETE", "PATCH"] {
        let mut call = sync(first_request().to_string()).session(&token);
        call.method = method;
        let reply = send(&router, call).await;
        assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
}

/// The body is only read once the request may sync: one that is too large to be read gets the
/// answer of the check that came before.
#[tokio::test]
async fn the_body_is_not_read_before_the_checks() {
    let storage = Storage::in_memory();
    let (router, token) = (real(&storage), set_up_and_log_in(&storage).await);
    let large = || sync(" ".repeat(REQUEST_LIMIT_BYTES + 1));
    let foreign = Some("http://evil.test");
    for (call, expected) in [
        (
            large().session(&token).origin(foreign),
            StatusCode::FORBIDDEN,
        ),
        (large(), StatusCode::UNAUTHORIZED),
        (large().session(&token), StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        assert_eq!(send(&router, call).await.status, expected);
    }
}

/// An expired session only asks for a login: the data stays, also after it was removed.
#[tokio::test]
async fn an_expired_session_keeps_the_data() {
    let storage = Storage::in_memory();
    let (router, token) = (real(&storage), set_up_and_log_in(&storage).await);
    expire_session(&storage, &token).await;
    assert!(!is_ended(&router, &token).await);
    assert!(!is_ended(&router, &token).await, "asked again");
    // The device's own logout; it deletes the data by itself.
    let token = new_session(&storage).await.token;
    let reply = send(&router, Call::post(Logout::PATH, "").session(&token)).await;
    assert!(redirects_to(&reply, "/login"));
    assert!(!is_ended(&router, &token).await);
}

/// The three ways to end a session from elsewhere: the lost device is told to delete its
/// data, every time it asks. The device that did it goes on, and is not told so for the
/// session it had before.
#[tokio::test]
async fn a_session_ended_elsewhere_deletes_the_data() {
    for way in ["log out others", "new password", "reset-password"] {
        let storage = Storage::in_memory();
        let router = real(&storage);
        let own = set_up(&state(storage.clone())).await.token;
        let lost = new_session(&storage).await.token;
        exchange(&router, &lost, &mut Device::new()).await;
        match way {
            "log out others" => {
                let call = Call::post(LogoutOthers::PATH, "endpoint=").session(&own);
                send(&router, call).await;
                exchange(&router, &own, &mut Device::new()).await;
            }
            "new password" => {
                let (old, new) = (enc(PASSWORD), enc("another staple horse 42"));
                let form = format!("username=owner&current={old}&password={new}&repeat={new}");
                let call = Call::post(ChangePassword::PATH, form).session(&own);
                let reply = send(&router, call).await;
                let new_token = reply.session_token().expect("a new session");
                exchange(&router, &new_token, &mut Device::new()).await;
                assert!(!is_ended(&router, &own).await, "it changed it itself");
            }
            _ => {
                cli::reset_password(&storage).await.unwrap();
                assert!(is_ended(&router, &own).await);
            }
        }
        for _ in 0..2 {
            assert!(is_ended(&router, &lost).await, "{way}");
        }
        // Also when the device is found much later.
        let cleanup = |tx: &mut _| session::purge_expired(tx, clock::now() + 300 * DAY);
        storage.write(cleanup).await.unwrap();
        assert!(is_ended(&router, &lost).await, "{way}: after months");
    }
}

/// "Log out on all other devices" also reaches a device whose session has expired and is still
/// stored: it has a copy too. The device that asked goes on.
#[tokio::test]
async fn log_out_others_ends_an_expired_session_too() {
    let storage = Storage::in_memory();
    let router = real(&storage);
    let own = set_up(&state(storage.clone())).await.token;
    let lost = new_session(&storage).await.token;
    expire_session(&storage, &lost).await;
    let call = Call::post(LogoutOthers::PATH, "endpoint=").session(&own);
    let reply = send(&router, call).await;
    assert!(redirects_to(&reply, "/settings?notice=others_logged_out"));
    let ended = |token: String| {
        let find = move |tx: &_| session::was_ended(tx, &token);
        storage.read(find)
    };
    assert!(ended(lost.clone()).await.unwrap());
    assert!(!ended(own.clone()).await.unwrap());
    assert!(is_ended(&router, &lost).await);
    exchange(&router, &own, &mut Device::new()).await;
}

/// A new login on the lost device's browser is a new session: that one syncs.
#[tokio::test]
async fn a_new_login_syncs_again() {
    let storage = Storage::in_memory();
    let router = real(&storage);
    let state = state(storage.clone());
    let own = set_up(&state).await.token;
    let lost = new_session(&storage).await.token;
    let call = Call::post(LogoutOthers::PATH, "endpoint=").session(&own);
    send(&router, call).await;
    assert!(is_ended(&router, &lost).await);
    let again = login(&state, PASSWORD).await.unwrap().token;
    exchange(&router, &again, &mut Device::new()).await;
}

/// Requests that are too large, malformed, unsorted, too many at once or of another version
/// are refused as a whole and change nothing.
#[tokio::test]
async fn bad_requests_are_refused() {
    let storage = Storage::in_memory();
    let (router, token) = (real(&storage), set_up_and_log_in(&storage).await);
    let mut device = Device::new();
    exchange(&router, &token, &mut device).await;
    device.done(create(), clock::now());
    let good = serde_json::to_value(device.ask(clock::now())).unwrap();
    let with = |change: &dyn Fn(&mut Value)| {
        let mut request = good.clone();
        change(&mut request);
        request.to_string()
    };
    let numbered = |numbers: &[u64]| {
        let waiting = |seq: &u64| {
            let mut waiting = good["ops"][0].clone();
            waiting["seq"] = json!(seq);
            waiting
        };
        json!(numbers.iter().map(waiting).collect::<Vec<_>>())
    };
    let too_many: Vec<u64> = (1..=MAX_OPS as u64 + 1).collect();
    let (bad, conflict) = (StatusCode::BAD_REQUEST, StatusCode::CONFLICT);
    let too_large = StatusCode::PAYLOAD_TOO_LARGE;
    let cases = [
        ("too large", " ".repeat(REQUEST_LIMIT_BYTES + 1), too_large),
        (
            "much too large",
            " ".repeat(20 * REQUEST_LIMIT_BYTES),
            too_large,
        ),
        ("older", with(&|r| r["version"] = json!("0.4.0")), conflict),
        ("newer", with(&|r| r["version"] = json!("99.0.0")), conflict),
        // Another version may write everything else differently.
        (
            "other shape",
            json!({"version": "99.0.0"}).to_string(),
            conflict,
        ),
        ("no device", with(&|r| r["device"] = Value::Null), bad),
        ("bad device", with(&|r| r["device"] = json!("../../x")), bad),
        ("empty device", with(&|r| r["device"] = json!("")), bad),
        (
            "device in capitals",
            with(&|r| r["device"] = json!(r["device"].as_str().unwrap().to_uppercase())),
            bad,
        ),
        ("ops as text", with(&|r| r["ops"] = json!("x")), bad),
        ("time as text", with(&|r| r["now"] = json!("now")), bad),
        (
            "negative number",
            with(&|r| r["ops"][0]["seq"] = json!(-1)),
            bad,
        ),
        (
            "101 changes",
            with(&|r| r["ops"] = numbered(&too_many)),
            bad,
        ),
        ("unsorted", with(&|r| r["ops"] = numbered(&[2, 1])), bad),
        ("twice", with(&|r| r["ops"] = numbered(&[1, 1])), bad),
    ];
    let server = Server {
        storage: storage.clone(),
    };
    for (what, body, expected) in cases {
        let reply = send(&router, sync(body).session(&token)).await;
        assert_eq!(reply.status, expected, "{what}");
        assert_eq!(reply.body, "", "{what}");
        assert_eq!(server.book().await.tasks.len(), 0, "{what}");
    }
    // The request itself was good.
    let reply = send(&router, sync(good.to_string()).session(&token)).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(server.book().await.tasks.len(), 1);
}

/// What isn't JSON at all is refused too, and nothing of it is in the answer.
#[tokio::test]
async fn a_body_that_is_not_json_is_refused() {
    let storage = Storage::in_memory();
    let (router, token) = (real(&storage), set_up_and_log_in(&storage).await);
    for body in ["", "x", "{", "[]", "null", "{}", "title=x"] {
        let reply = send(&router, sync(body).session(&token)).await;
        assert!(reply.status.is_client_error(), "{body}: {}", reply.status);
        assert_eq!(reply.body, "", "{body}");
    }
}

/// The largest request that is allowed is read.
#[tokio::test]
async fn a_request_of_the_largest_size_is_read() {
    let storage = Storage::in_memory();
    let (router, token) = (real(&storage), set_up_and_log_in(&storage).await);
    let request = first_request().to_string();
    let body = format!(
        "{request}{}",
        " ".repeat(REQUEST_LIMIT_BYTES - request.len())
    );
    let reply = send(&router, sync(body).session(&token)).await;
    assert_eq!(reply.status, StatusCode::OK);
}

/// Changes with [`MARK`] in every text, refused ones among them, and requests that are
/// refused: for [`the_log_has_nothing_the_owner_wrote`].
#[tokio::test]
async fn marked_changes() {
    let storage = Storage::in_memory();
    let (router, token) = (real(&storage), set_up_and_log_in(&storage).await);
    let mut device = Device::ahead(7230);
    exchange(&router, &token, &mut device).await;
    device.done(create(), clock::now());
    let mut request = serde_json::to_value(device.ask(clock::now())).unwrap();
    let first = request["ops"][0].clone();
    for (seq, op) in [
        (2, format!("{{\"{MARK}\": 1}}")),
        (
            3,
            json!({"UpdateTaskTitle": {"task": MARK, "title": MARK}}).to_string(),
        ),
        (
            4,
            json!({"AddTaskTag": {"task": MARK, "name": MARK}}).to_string(),
        ),
        (5, create().to_string().replace(" title", "\\u0007")),
    ] {
        let mut waiting = first.clone();
        (waiting["seq"], waiting["op"]) = (json!(seq), json!(op));
        request["ops"].as_array_mut().unwrap().push(waiting);
    }
    let reply = send(&router, sync(request.to_string()).session(&token)).await;
    let answer: Answer = serde_json::from_str(&reply.body).unwrap();
    assert_eq!((answer.done, answer.refused.len()), (5, 4));
    // Codes only: nothing of the changes is quoted.
    assert!(
        !serde_json::to_string(&answer.refused)
            .unwrap()
            .contains(MARK)
    );
    for body in [
        format!("{{\"version\": \"{MARK}\"}}"),
        MARK.to_owned(),
        request
            .to_string()
            .replace("\"seq\":5", &format!("\"seq\":\"{MARK}\"")),
    ] {
        let reply = send(&router, sync(body).session(&token)).await;
        assert!(reply.status.is_client_error());
        assert!(!reply.body.contains(MARK));
    }
    send(&router, sync(MARK).session(&"A".repeat(43))).await;
    println!("token {token}");
}

/// Runs [`marked_changes`] in a process of its own to read what it logs: counts and codes, the
/// difference of the clocks, and nothing that the owner wrote, no session and no handle.
#[test]
fn the_log_has_nothing_the_owner_wrote() {
    // The path of this module without the name of the crate, which the test names don't have.
    let (_, module) = module_path!().split_once("::").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--nocapture"])
        .arg(format!("{module}::marked_changes"))
        .output()
        .unwrap();
    let log = [output.stdout, output.stderr].concat();
    let log = String::from_utf8_lossy(&log);
    assert!(output.status.success() && log.contains("1 passed"), "{log}");
    for line in [
        "sync: made=1 older=0 refused=4",
        "sync: change refused: code=sync_unreadable",
        "sync: change refused: code=task_gone",
        "sync: the clock of the device differs by -120 minutes",
        "sync refused: malformed request",
        "sync refused: the app on the device is another version",
        "sync without a valid session: ip=203.0.113.7 ended_elsewhere=false",
    ] {
        assert!(log.contains(line), "{line:?} is not in the log: {log}");
    }
    assert!(!log.contains(MARK), "{log}");
    let token = log
        .split("token ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next();
    assert_eq!(log.matches(token.unwrap()).count(), 1, "{log}");
}

/// The addresses of the pages that the browser makes.
const PAGES: [&str; 5] = [
    "/",
    "/?view=all",
    "/settings",
    "/settings?notice=restored&tasks=1&tags=2&views=3&events=4",
    "/templates",
];

/// The pages with tasks are one empty document with `data-sync`: no text of the owner is in
/// any page, so none can be left in a cache (APP010-A1).
#[tokio::test]
async fn no_page_has_a_task_in_it() {
    let storage = Storage::in_memory();
    let (router, token) = (real(&storage), set_up_and_log_in(&storage).await);
    let mut device = Device::new();
    exchange(&router, &token, &mut device).await;
    device.done(create(), clock::now());
    let tag = device.book().tags.iter().next().unwrap().0.to_owned();
    for op in [
        json!({"CreateView": {"name": format!("{MARK} view"), "match_mode": "any", "tags": tag,
            "start_from": "", "start_to": "", "due_from": "", "due_to": "",
            "window_basis": "", "window_days": ""}}),
        json!({"CreateEvent": {"name": format!("{MARK} event"), "start_date": "2026-11-10",
            "end_date": "2026-11-12", "tags": tag, "pauses": ""}}),
        json!({"SaveTaskTemplate": {"id": "", "text": format!("{MARK} template"),
            "description": MARK, "due_offset": "", "start_offset": ""}}),
    ] {
        device.done(op, clock::now());
    }
    exchange(&router, &token, &mut device).await;
    let mut paths = PAGES.map(str::to_owned).to_vec();
    paths.push(format!("/?view=tag:{tag}"));
    let mut first = None;
    for path in paths {
        let reply = send(&router, Call::get(&path).session(&token)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        let nonce = check_page(&path, &reply);
        assert!(!reply.body.contains(MARK) && !reply.body.contains(&tag));
        let html = reply.body.split_once("<html").unwrap().1;
        let html = html.split('>').next().unwrap();
        assert!(html.contains(" data-sync") && !html.contains("data-local"));
        let (_, body) = reply.body.split_once("<body>").unwrap();
        let (body, _) = body.split_once("</body>").unwrap();
        let empty = "<noscript>Bocka needs JavaScript.</noscript>";
        assert_eq!(body, empty, "{path}");
        assert_eq!(reply.headers[header::CACHE_CONTROL], "private, no-store");
        // The service worker stores one of them for all.
        let page = reply.body.replace(&nonce, "NONCE");
        assert_eq!(first.get_or_insert(page.clone()), &page, "{path}");
    }
}

/// The pages before the login are made by the server and work on nothing in the browser.
#[tokio::test]
async fn the_pages_before_the_login_are_not_marked() {
    let storage = Storage::in_memory();
    let router = real(&storage);
    let setup = send(&router, Call::get("/setup")).await;
    set_up_and_log_in(&storage).await;
    let login = send(&router, Call::get("/login")).await;
    for (path, reply) in [("/setup", setup), ("/login", login)] {
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        check_page(path, &reply);
        assert!(!reply.body.contains("data-sync"), "{path}");
        assert!(reply.body.contains("name=\"password\""), "{path}");
    }
}

/// The empty pages need a session too, so that an expired one leads to the login; before the
/// setup they lead there.
#[tokio::test]
async fn the_pages_need_a_session() {
    let storage = Storage::in_memory();
    let router = real(&storage);
    for path in PAGES {
        let reply = send(&router, Call::get(path)).await;
        assert!(redirects_to(&reply, "/setup"), "{path}");
    }
    let token = set_up_and_log_in(&storage).await;
    expire_session(&storage, &token).await;
    for path in PAGES {
        for call in [Call::get(path), Call::get(path).session(&token)] {
            let reply = send(&router, call).await;
            assert!(redirects_to(&reply, "/login"), "{path}");
        }
    }
}
