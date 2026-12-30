//! Bocka in the browser (APP010, `design/local-first.md`): the data is here, and the calls of
//! the pages are answered here, with the same rules as on the server. With a server the data
//! is a copy that [`sync`] keeps up to date (`design/sync.md`).

mod background;
pub mod backup;
mod calendar;
mod storage;
pub mod sync;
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
    sync::copy,
    tasks::{
        book::{Book, Moment},
        calls::{Ask, Change, Submit, target},
        error::TaskError,
        views::View,
    },
    theme::{self, Theme},
};

/// True when `<html>` has the attribute `name`.
fn has_mark(name: &str) -> bool {
    document()
        .document_element()
        .is_some_and(|html| html.has_attribute(name))
}

/// True when the page was made for use without a server: `<html data-local>`.
pub fn is_local() -> bool {
    has_mark("data-local")
}

/// True when the page works on data in the browser: without a server, or on a copy
/// (`<html data-sync>`). Only the pages for the login don't.
pub fn is_here() -> bool {
    is_local() || has_mark("data-sync")
}

/// Makes the page and starts what a server would do for it: the theme, the files for opening
/// without a connection, and the background work.
pub fn start() {
    // The page can be an older, stored one; the cookie has the theme chosen last.
    let theme = Theme::from_cookies([browser::cookies().as_str()]);
    if theme != theme::current() {
        browser::set_theme(theme.as_str());
    }
    // Without a connection the stored page also answers for `/login`.
    let path = window().location().pathname().unwrap_or_default();
    if matches!(path.as_str(), "/login" | "/setup" | "/password") {
        browser::replace_path("/");
    }
    // Before the rest: it sets up what runs futures.
    leptos::mount::mount_to_body(App);
    let is_local = is_local();
    browser::store_app(if is_local { "/sw-local.js" } else { "/sw.js" });
    if !is_local {
        sync::start();
    }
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

/// With a server: waits for the first copy of its data.
async fn wait_for_copy() -> Result<(), TaskError> {
    if is_local() || sync::ready().await {
        return Ok(());
    }
    Err(TaskError::Internal("there is no copy yet".into()))
}

/// Makes a change; with a server it is also put in the queue, and sent.
async fn make<C, O>(call: C) -> Result<O, TaskError>
where
    C: Change<O> + 'static,
    O: 'static,
{
    if is_local() {
        return run(true, move |book| call.change(book, now())).await;
    }
    wait_for_copy().await?;
    let zone = calendar::zone();
    let answer = storage::run(true, move |memory| {
        let op = call.clone().into();
        copy::change(memory, op, &zone, now(), |book, now| call.change(book, now))
    });
    let answer = answer.await?;
    sync::changed().await;
    Ok(answer)
}

/// Answers a call that only reads.
pub async fn ask<C, O, E>(call: C) -> Result<O, E>
where
    C: Ask<O> + 'static,
    O: 'static,
    E: FromServerFnError,
{
    let work = async {
        wait_for_copy().await?;
        run(false, move |book| call.ask(book, now())).await
    };
    SendWrapper::new(work).await.map_err(reject)
}

/// Runs a call that changes something.
pub async fn change<C, O, E>(call: C) -> Result<O, E>
where
    C: Change<O> + 'static,
    O: 'static,
    E: FromServerFnError,
{
    SendWrapper::new(make(call)).await.map_err(reject)
}

/// Runs the call of a form on the home page and goes to its view, also after an error.
/// Returns whether it worked.
pub async fn submit<C: Submit + 'static, E: FromServerFnError>(call: C) -> Result<bool, E> {
    let view = View::parse(call.view());
    let result = SendWrapper::new(make(call)).await;
    if let Err(TaskError::Internal(detail)) = &result {
        leptos::logging::warn!("task internal error: {detail}");
    }
    call_redirect_hook(&target::<C>(&view, result.as_ref().err()));
    Ok(result.is_ok())
}
