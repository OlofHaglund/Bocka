//! Server function for custom views (VL002): creating one from the dialog. It does
//! not redirect: it returns the new view's handle and name, or an error that
//! carries only an error code (see [`super::api`]); the dialog then goes to
//! `/?view=custom:<id>`.

// `create_view` takes one text parameter per form field (see its docs).
#![allow(clippy::too_many_arguments)]

use leptos::prelude::*;

use super::api::ViewLink;

/// Creates a custom view for the signed-in user. All parameters are text so that
/// parsing and every error code stay under the server's control: `match_mode` is
/// `all` or `any`; `tags` is up to 10 tag handles separated by spaces; the four
/// dates are the date field texts (empty: none) of the start range and the due
/// range, both ends inclusive; `window_basis` is `due`, `start` or empty and
/// `window_days` the text of an integer 1 to 365 or empty. Runs the `Origin`
/// guard first. Returns the new view's handle and name.
#[server]
pub async fn create_view(
    name: String,
    match_mode: String,
    tags: String,
    start_from: String,
    start_to: String,
    due_from: String,
    due_to: String,
    window_basis: String,
    window_days: String,
) -> Result<ViewLink, ServerFnError> {
    use crate::tasks::{custom_views::ViewForm, http, view_store};
    let caller = http::begin_api().await?;
    let form = ViewForm {
        name: &name,
        match_mode: &match_mode,
        tags: &tags,
        start_from: &start_from,
        start_to: &start_to,
        due_from: &due_from,
        due_to: &due_to,
        window_basis: &window_basis,
        window_days: &window_days,
    };
    view_store::create_view(&caller.state.pool, &form, None)
        .await
        .map_err(http::reject)
}
