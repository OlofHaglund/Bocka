//! The server function for pinning (VL004, `design/views.md` "Pinning"), called by
//! the context menu. It does not redirect: errors carry only an error code and set
//! the HTTP status (see [`super::api`]).

use leptos::prelude::*;

/// Pins (`pinned` true) or unpins the custom view, event or tag named by `view`, a
/// view value: `custom:<uuid>`, `event:<uuid>` or `tag:<uuid>`. Repeating it changes
/// nothing (a pinned one keeps its place). A default view, a malformed value or an
/// unknown view or event is `view_gone`, an unknown tag `tag_gone`; nothing is
/// written. Runs the `Origin` guard first, then requires a session.
#[server]
pub async fn set_pinned(view: String, pinned: bool) -> Result<(), ServerFnError> {
    use crate::tasks::{http, views::View};
    let caller = http::begin_api().await?;
    caller
        .change(move |book, now| book.set_pinned(&View::parse(&view), pinned, now.at))
        .await
        .map_err(http::reject)
}
