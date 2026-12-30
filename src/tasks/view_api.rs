//! Server functions for custom views: creating one from the dialog (VL002), and
//! reading and changing one in the same dialog (VL005). They do not redirect: an
//! error carries only an error code (see [`super::api`]). After a create the dialog
//! goes to `/?view=custom:<id>`.

// `create_view` and `update_view` take one text parameter per form field (see its docs).
#![allow(clippy::too_many_arguments)]

use super::{
    book::{Book, Moment},
    calls::{Ask, Change},
    error::TaskError,
};
use leptos::prelude::*;

use super::api::{ViewDetail, ViewLink};

/// Creates a custom view for the signed-in user. All parameters are text so that
/// parsing and every error code stay under the server's control: `match_mode` is
/// `all` or `any`; `tags` is up to 10 tag handles separated by spaces; the four
/// dates are the date field texts (empty: none) of the start range and the due
/// range, both ends inclusive; `window_basis` is `due`, `start` or empty and
/// `window_days` the text of an integer 1 to 365 or empty. Runs the `Origin`
/// guard first. Returns the new view's handle and name.
#[server(protocol = crate::tasks::calls::Changes)]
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
    crate::tasks::http::change(CreateView {
        name,
        match_mode,
        tags,
        start_from,
        start_to,
        due_from,
        due_to,
        window_basis,
        window_days,
    })
    .await
}

impl Change<ViewLink> for CreateView {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<ViewLink, TaskError> {
        use crate::tasks::custom_views::ViewForm;
        let Self {
            name,
            match_mode,
            tags,
            start_from,
            start_to,
            due_from,
            due_to,
            window_basis,
            window_days,
        } = self;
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
        book.create_view(&form, now.at)
    }
}

/// The custom view `view` (a handle) with its conditions, for the edit dialog.
/// Anything that is not a custom view is `view_gone`. Read-only; needs a session.
#[server(protocol = crate::tasks::calls::Asks)]
pub async fn get_view(view: String) -> Result<ViewDetail, ServerFnError> {
    crate::tasks::http::ask(GetView { view }).await
}

impl Ask<ViewDetail> for GetView {
    fn ask(self, book: &Book, _: Moment<'_>) -> Result<ViewDetail, TaskError> {
        let Self { view } = self;
        book.get_view(&view)
    }
}

/// Replaces the name and all conditions of the custom view `view` (a handle). The
/// other parameters, rules and error codes are those of [`create_view`], without its
/// limits on the number of views. The handle, the pin and the place in the pane
/// stay. Anything that is not a custom view is `view_gone`; on any error nothing is
/// written. Runs the `Origin` guard first. Returns the view's handle and new name.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn update_view(
    view: String,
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
    crate::tasks::http::change(UpdateView {
        view,
        name,
        match_mode,
        tags,
        start_from,
        start_to,
        due_from,
        due_to,
        window_basis,
        window_days,
    })
    .await
}

impl Change<ViewLink> for UpdateView {
    fn change(self, book: &mut Book, _: Moment<'_>) -> Result<ViewLink, TaskError> {
        use crate::tasks::custom_views::ViewForm;
        let Self {
            view,
            name,
            match_mode,
            tags,
            start_from,
            start_to,
            due_from,
            due_to,
            window_basis,
            window_days,
        } = self;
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
        book.update_view(&view, &form)
    }
}
