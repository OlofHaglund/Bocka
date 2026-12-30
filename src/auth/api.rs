//! Server functions called by the setup, login, change-password and home pages.
//!
//! Forms post here as plain `application/x-www-form-urlencoded` requests, so
//! everything works without JavaScript. Results are communicated by redirect
//! (`/` on success, the form with `?error=<code>` on failure); see
//! [`super::messages`]. Every state-changing function runs the `Origin` guard first.
//! The forms also post a fixed hidden `username` field for password managers;
//! the server ignores it.

use leptos::prelude::*;

/// First-run setup (AU006): stores the chosen password, signs this device in and
/// redirects to `/`. When a password already exists it changes nothing and
/// redirects to `/login`.
#[server]
pub async fn setup(password: String, repeat: String) -> Result<(), ServerFnError> {
    use crate::auth::{http, service};
    match http::guard().await {
        Ok(g) => {
            let result =
                service::setup(&g.state, &password, &repeat, &g.ip, g.token.as_deref()).await;
            http::finish_session(result, "/setup");
        }
        Err(e) => http::fail(&e, "/setup"),
    }
    Ok(())
}

/// Signs in with the login form's password (AU002).
#[server]
pub async fn login(password: String) -> Result<(), ServerFnError> {
    use crate::auth::{http, service};
    match http::guard().await {
        Ok(g) => {
            let result = service::login(&g.state, &password, &g.ip, g.token.as_deref()).await;
            http::finish_session(result, "/login");
        }
        Err(e) => http::fail(&e, "/login"),
    }
    Ok(())
}

/// Changes the password (AU007): needs a session, the current password and the
/// new one twice. Ends every other session and redirects to `/settings` with the
/// notice `password_changed` (errors: `/settings?error=<code>`). Without a session it changes nothing and redirects to `/login`.
#[server]
pub async fn change_password(
    current: String,
    password: String,
    repeat: String,
) -> Result<(), ServerFnError> {
    use crate::auth::{http, service};
    match http::guard().await {
        Ok(g) => {
            let result = service::change_password(
                &g.state,
                g.token.as_deref(),
                &current,
                &password,
                &repeat,
                &g.ip,
            )
            .await;
            http::finish_session_to(result, "/settings?notice=password_changed", "/settings");
        }
        Err(e) => http::fail(&e, "/settings"),
    }
    Ok(())
}

/// Ends the current session, clears the cookie and returns to the login page. The
/// push subscription with the address `endpoint` (this browser's, filled in by the
/// page) goes with it.
#[server]
pub async fn logout(endpoint: Option<String>) -> Result<(), ServerFnError> {
    use crate::auth::{http, service, session};
    match http::guard().await {
        Ok(g) => match service::logout(
            &g.state.storage,
            g.token.as_deref(),
            &endpoint.unwrap_or_default(),
        )
        .await
        {
            Ok(()) => {
                http::set_cookie(&session::clear_cookie());
                leptos_axum::redirect("/login");
            }
            Err(e) => http::fail(&e, "/"),
        },
        Err(e) => http::fail(&e, "/"),
    }
    Ok(())
}

/// Logs out every other device and removes their push subscriptions; this session
/// stays. `endpoint` is this browser's push address, filled in by the page (missing
/// or unknown: no subscription is kept). Goes back to the settings page with a
/// notice; without a session it goes to `/login` and changes nothing.
#[server]
pub async fn logout_others(endpoint: Option<String>) -> Result<(), ServerFnError> {
    use crate::auth::{error::AuthError, http, service};
    match http::guard().await {
        Ok(g) => {
            let keep = endpoint.unwrap_or_default();
            match service::logout_others(&g.state, g.token.as_deref(), &keep, &g.ip).await {
                Ok(()) => leptos_axum::redirect("/settings?notice=others_logged_out"),
                Err(AuthError::Unauthenticated) => leptos_axum::redirect("/login"),
                Err(e) => http::fail(&e, "/settings"),
            }
        }
        Err(e) => http::fail(&e, "/settings"),
    }
    Ok(())
}
