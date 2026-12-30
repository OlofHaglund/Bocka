//! Bocka without a server (APP010, `design/local-first.md`): the data is in the browser, and
//! the calls of the pages are answered here, with the same rules as on the server.

mod background;
pub mod backup;
mod calendar;
mod storage;
pub mod tabs;

use leptos::{
    prelude::*,
    server_fn::{
        error::{FromServerFnError, ServerFnErrorErr},
        redirect::call_redirect_hook,
    },
};
use send_wrapper::SendWrapper;

use crate::{
    app::App,
    clock,
    pages::browser,
    tasks::{
        book::{Book, Moment},
        calls::{Ask, Change, Submit, target},
        error::TaskError,
        views::View,
    },
    theme::{self, Theme},
};

/// True when the page was made for use without a server: `<html data-local>`.
pub fn is_local() -> bool {
    document()
        .document_element()
        .is_some_and(|html| html.has_attribute("data-local"))
}

/// Makes the page and starts what a server would do for it: the theme, the files for opening
/// without a connection, and the background work.
pub fn start() {
    // The page can be an older, stored one; the cookie has the theme chosen last.
    let theme = Theme::from_cookies([browser::cookies().as_str()]);
    if theme != theme::current() {
        browser::set_theme(theme.as_str());
    }
    // Before the rest: it sets up what runs futures.
    leptos::mount::mount_to_body(App);
    browser::store_app();
    background::start();
}

/// This moment, where the browser is.
fn now() -> Moment<'static> {
    Moment {
        at: clock::now(),
        calendar: &calendar::Browser,
    }
}

/// The error a page gets for `error`: only its code, as from the server.
fn reject<E: FromServerFnError>(error: TaskError) -> E {
    if let TaskError::Internal(detail) = &error {
        leptos::logging::warn!("task internal error: {detail}");
    }
    E::from_server_fn_error(ServerFnErrorErr::ServerError(error.code().to_owned()))
}

/// Runs `work` on the data and saves what it changed, or nothing if it fails.
async fn run<O: 'static>(
    writes: bool,
    work: impl FnOnce(&mut Book) -> Result<O, TaskError> + 'static,
) -> Result<O, TaskError> {
    storage::run(writes, move |memory| {
        let mut book = Book::load(memory)?;
        let answer = work(&mut book)?;
        if writes {
            book.save(memory)?;
        }
        Ok(answer)
    })
    .await
}

/// Answers a call that only reads.
pub async fn ask<C, O, E>(call: C) -> Result<O, E>
where
    C: Ask<O> + 'static,
    O: 'static,
    E: FromServerFnError,
{
    let work = run(false, move |book| call.ask(book, now()));
    SendWrapper::new(work).await.map_err(reject)
}

/// Runs a call that changes something.
pub async fn change<C, O, E>(call: C) -> Result<O, E>
where
    C: Change<O> + 'static,
    O: 'static,
    E: FromServerFnError,
{
    let work = run(true, move |book| call.change(book, now()));
    SendWrapper::new(work).await.map_err(reject)
}

/// Runs the call of a form on the home page and goes to its view, also after an error.
/// Returns whether it worked.
pub async fn submit<C: Submit + 'static, E: FromServerFnError>(call: C) -> Result<bool, E> {
    let view = View::parse(call.view());
    let work = run(true, move |book| call.change(book, now()));
    let result = SendWrapper::new(work).await;
    if let Err(TaskError::Internal(detail)) = &result {
        leptos::logging::warn!("task internal error: {detail}");
    }
    call_redirect_hook(&target::<C>(&view, result.as_ref().err()));
    Ok(result.is_ok())
}
