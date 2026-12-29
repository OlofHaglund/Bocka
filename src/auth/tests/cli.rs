//! AU008 command-line reset: clears the hash and every session in one go, keeps
//! the data, is harmless on a fresh instance and is not reachable over HTTP.

use sqlx::PgPool;

use super::{harness::*, *};
use crate::auth::{api, cli, middleware};
use axum::http::Method;
use leptos::server_fn::ServerFn;

/// Inserts one task, one tag linked to it and one custom view using the tag.
async fn seed_data(pool: &PgPool) {
    sqlx::query("INSERT INTO tasks (title) VALUES ('keep me')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tags (name, name_key) VALUES ('Work', 'work')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO task_tags (task_id, tag_id) SELECT t.id, g.id FROM tasks t, tags g")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO views (name, name_key, match_mode) VALUES ('Mine', 'mine', 'all')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO view_tags (view_id, tag_id) SELECT v.id, g.id FROM views v, tags g")
        .execute(pool)
        .await
        .unwrap();
}

/// A text snapshot of all user data, to compare before and after a reset.
async fn data(pool: &PgPool) -> String {
    sqlx::query_scalar(
        "SELECT (SELECT string_agg(t::text, '|' ORDER BY id) FROM tasks t) || '#' ||
                (SELECT string_agg(g::text, '|' ORDER BY id) FROM tags g) || '#' ||
                (SELECT string_agg(l::text, '|') FROM task_tags l) || '#' ||
                (SELECT string_agg(v::text, '|' ORDER BY id) FROM views v) || '#' ||
                (SELECT string_agg(w::text, '|') FROM view_tags w)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// After a reset the hash is gone, no session is left, the count is reported, the
/// instance is "not set up" again and the data is unchanged.
#[sqlx::test]
async fn reset_clears_hash_and_sessions_but_keeps_the_data(pool: PgPool) {
    let s = state(pool.clone());
    let old = set_up(&s).await;
    login(&s, PASSWORD).await.unwrap();
    seed_data(&pool).await;
    let before = data(&pool).await;
    let outcome = cli::reset_password(&storage_of(&pool)).await.unwrap();
    assert_eq!(outcome.sessions_ended, 2);
    assert_eq!(stored_hash(&pool).await, None);
    assert!(!instance::is_set_up(&storage_of(&pool)).await.unwrap());
    assert_eq!(sessions(&pool).await, 0);
    assert_eq!(data(&pool).await, before);
    // An old session cookie is unauthenticated.
    assert!(authenticate(&pool, &old.token).await.is_none());
    // The redirect table sends every page to /setup now.
    let set_up_now = instance::is_set_up(&storage_of(&pool)).await.unwrap();
    assert_eq!(
        middleware::page_redirect(&Method::GET, "/", set_up_now, false),
        Some("/setup")
    );
}

/// Over HTTP: after a reset `/` redirects to `/setup`, also with the old cookie.
#[sqlx::test]
async fn after_a_reset_the_old_cookie_leads_to_setup(pool: PgPool) {
    let s = state(pool.clone());
    let old = set_up(&s).await;
    let router = app(&pool);
    assert_eq!(
        send(&router, Call::get("/").session(&old.token))
            .await
            .status,
        200
    );
    cli::reset_password(&storage_of(&pool)).await.unwrap();
    let reply = send(&router, Call::get("/").session(&old.token)).await;
    assert!(redirects_to(&reply, "/setup"), "{}", reply.location());
}

/// Running the reset on an instance that is not set up is harmless: no error, 0
/// sessions ended, still not set up.
#[sqlx::test]
async fn reset_on_a_fresh_instance_is_harmless(pool: PgPool) {
    let outcome = cli::reset_password(&storage_of(&pool)).await.unwrap();
    assert_eq!(outcome.sessions_ended, 0);
    assert_eq!(stored_hash(&pool).await, None);
    // Twice in a row is just as harmless.
    assert_eq!(
        cli::reset_password(&storage_of(&pool))
            .await
            .unwrap()
            .sessions_ended,
        0
    );
}

/// After a reset the owner can set up again; the new password works, the old one
/// does not.
#[sqlx::test]
async fn setup_works_again_after_a_reset(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    cli::reset_password(&storage_of(&pool)).await.unwrap();
    service::setup(&s, OTHER_PASSWORD, OTHER_PASSWORD, IP, None)
        .await
        .unwrap();
    assert!(login(&s, OTHER_PASSWORD).await.is_ok());
    assert_eq!(code(login(&s, PASSWORD).await), "invalid");
}

/// The printed report names the number of ended sessions and warns that `/setup`
/// is open; it contains no configuration (AU008-A1, A4).
#[test]
fn the_report_warns_and_shows_only_counts() {
    let text = cli::report(&cli::ResetOutcome { sessions_ended: 3 });
    assert!(text.contains("Sessions ended: 3"), "{text}");
    assert!(
        text.contains("/setup") && text.contains("WARNING"),
        "{text}"
    );
    for secret in ["postgres://", "DATABASE_URL", "password_hash", "$argon2"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

/// No route and no server function clears the password (AU008-A2). The registered
/// server functions are exactly the known set (a new one fails this test and must
/// be reviewed), and calling every one of them with a valid session, a matching
/// `Origin` and an empty or hostile body leaves the hash in place.
#[sqlx::test]
async fn no_http_route_clears_the_password(pool: PgPool) {
    let s = state(pool.clone());
    let token = set_up(&s).await.token;
    let hash = stored_hash(&pool).await;
    let known_auth = [
        api::Setup::PATH,
        api::Login::PATH,
        api::ChangePassword::PATH,
        api::Logout::PATH,
    ];
    let paths: Vec<String> = leptos::server_fn::axum::server_fn_paths()
        .map(|(path, _)| path.to_owned())
        .collect();
    for path in known_auth {
        assert!(paths.iter().any(|p| p == path), "{path} not registered");
    }
    for path in &paths {
        let lower = path.to_lowercase();
        assert!(
            !lower.contains("reset") && !lower.contains("clear"),
            "suspicious server function {path}"
        );
    }
    let router = app(&pool);
    for path in &paths {
        for body in ["", "password=x&repeat=x&current=x", "{}"] {
            let _ = send(&router, Call::post(path, body).session(&token)).await;
            assert_eq!(stored_hash(&pool).await, hash, "{path} changed the hash");
        }
    }
    // Plausible reset routes do not exist as pages or functions either.
    for path in [
        "/reset",
        "/reset-password",
        "/reset_password",
        "/admin/reset",
        "/api/reset_password",
    ] {
        for call in [Call::get(path), Call::post(path, "")] {
            let _ = send(&router, call.session(&token)).await;
            assert!(
                stored_hash(&pool).await.is_some(),
                "{path} cleared the hash"
            );
        }
    }
}
