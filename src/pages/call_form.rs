//! A form that sends a server function, like Leptos' `ActionForm`, for functions with a
//! protocol of our own ([`crate::tasks::calls`]). Without JavaScript the browser posts the
//! form itself and the server redirects back.

use leptos::{ev::SubmitEvent, form::FromFormData, prelude::*, server_fn::ServerFn};
use serde::de::DeserializeOwned;

/// A form whose fields are the arguments of the server function of `action`.
#[component]
pub fn CallForm<C>(
    /// Sends the call.
    action: ServerAction<C>,
    /// The fields.
    children: Children,
) -> impl IntoView
where
    C: ServerFn<Error = ServerFnError> + DeserializeOwned + Clone + Send + Sync + 'static,
    C::Output: Send + Sync + 'static,
{
    let on_submit = move |ev: SubmitEvent| {
        if ev.default_prevented() {
            return;
        }
        ev.prevent_default();
        match C::from_event(&ev) {
            Ok(call) => {
                action.dispatch(call);
            }
            // The page and the function don't fit; the text could hold what was typed.
            Err(_) => leptos::logging::error!("the form can't be sent"),
        }
    };
    view! {
        <form method="post" action=C::url() on:submit=on_submit>
            {children()}
        </form>
    }
}
