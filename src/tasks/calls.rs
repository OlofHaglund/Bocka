//! What the server functions do with the data, apart from how a call arrives (APP010,
//! `design/storage.md` "Calls"). The server runs a call after its checks (`http`); a device
//! that keeps its own data runs the same code on that ([`crate::device`]). The arguments are
//! the struct that `#[server]` makes for each function.
//!
//! [`Asks`], [`Changes`] and [`Submits`] are the protocols of these functions: they decide in
//! the browser where a call is answered. The pages don't see the difference.

use std::future::Future;

use http::Method;
use leptos::server_fn::{
    Http, Protocol,
    client::Client,
    codec::{Json, PostUrl},
    error::FromServerFnError,
    server::Server,
};

use super::{
    book::{Book, Moment},
    error::TaskError,
    views::View,
};
use crate::sync::op::Op;

/// A call that only reads, with the answer `O`.
pub trait Ask<O> {
    /// The answer, from the data as it is.
    fn ask(self, book: &Book, now: Moment<'_>) -> Result<O, TaskError>;
}

/// A call that changes something, with the answer `O`. After an error nothing is saved.
///
/// It can be stored as an [`Op`], to be made again on the server (`design/sync.md`).
pub trait Change<O>: Into<Op> + Clone {
    /// Makes the change and returns the answer.
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<O, TaskError>;
}

/// A [`Change`] sent by a form on the home page, which goes back to a view afterwards.
pub trait Submit: Change<()> {
    /// Added to the address when it worked.
    const NOTICE: &'static str = "";

    /// The view to go back to, as the page sent it.
    fn view(&self) -> &str;
}

/// Where the page goes after a [`Submit`]: `/?view=<canonical>`, with the code of an error.
/// No other value of the request is ever part of it.
pub fn target<C: Submit>(view: &View, error: Option<&TaskError>) -> String {
    let view = view.to_value();
    match error {
        None => format!("/?view={view}{}", C::NOTICE),
        Some(e) => format!("/?view={view}&error={}", e.code()),
    }
}

/// How the calls travel to a server: a form in, JSON back.
type ToServer = Http<PostUrl, Json>;

/// A protocol that sends a call to the server, unless the data is on this device: then
/// `$here` answers it.
macro_rules! protocol {
    ($(#[$docs:meta])* $name:ident: $call:ident $(<$answer:ident>)?, $here:ident) => {
        $(#[$docs])*
        pub struct $name;

        impl<I, O, C, S, E> Protocol<I, O, C, S, E> for $name
        where
            I: $call $(<$answer>)? + Send + 'static,
            O: From<protocol!(@answer $($answer)?)> + Send + 'static,
            C: Client<E>,
            S: Server<E>,
            E: FromServerFnError,
            ToServer: Protocol<I, O, C, S, E>,
        {
            const METHOD: Method = <ToServer as Protocol<I, O, C, S, E>>::METHOD;

            fn run_server<F, Fut>(
                request: S::Request,
                server_fn: F,
            ) -> impl Future<Output = Result<S::Response, E>> + Send
            where
                F: Fn(I) -> Fut + Send,
                Fut: Future<Output = Result<O, E>> + Send,
            {
                <ToServer as Protocol<I, O, C, S, E>>::run_server(request, server_fn)
            }

            async fn run_client(path: &str, input: I) -> Result<O, E> {
                #[cfg(feature = "hydrate")]
                if crate::device::is_here() {
                    return crate::device::$here(input).await.map(O::from);
                }
                <ToServer as Protocol<I, O, C, S, E>>::run_client(path, input).await
            }
        }
    };
    (@answer $answer:ident) => { $answer };
    (@answer) => { bool };
}

protocol! {
    /// For an [`Ask`].
    Asks: Ask<O>, ask
}
protocol! {
    /// For a [`Change`].
    Changes: Change<O>, change
}
protocol! {
    /// For a [`Submit`]; the answer is whether it worked.
    Submits: Submit, submit
}
