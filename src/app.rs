//! Root UI component, routes and the HTML document shell.

use leptos::prelude::*;
use leptos_meta::{MetaTags, Title, provide_meta_context};
use leptos_router::{
    StaticSegment,
    components::{Route, Router, Routes},
};

use crate::pages::{HomePage, LoginPage, SettingsPage, SetupPage, TemplatesPage};

/// The document of a server with data. Only the pages before the login are made here; the
/// others work on a copy of the data in the browser, which makes them (`design/sync.md`).
pub fn sync_shell(options: LeptosOptions) -> impl IntoView {
    #[cfg(feature = "ssr")]
    let is_before_login = use_context::<http::request::Parts>()
        .is_some_and(|request| matches!(request.uri.path(), "/login" | "/setup"));
    #[cfg(not(feature = "ssr"))]
    let is_before_login = true;
    if is_before_login {
        shell(options).into_any()
    } else {
        document_around(options, Some("data-sync"), needs_script()).into_any()
    }
}

/// Shown where the browser makes the page.
fn needs_script() -> impl IntoView {
    view! { <noscript>"Bocka needs JavaScript."</noscript> }
}

/// Full HTML document rendered by the server around [`App`].
///
/// `<html>` carries `data-theme` (`system`, `light` or `dark`) from the `theme`
/// cookie on every page, including login and setup (APP007).
pub fn shell(options: LeptosOptions) -> impl IntoView {
    document_around(options, None, App())
}

/// The document of a Bocka that keeps the data on the device (APP010): the server knows no
/// tasks, so the browser makes the page.
pub fn local_shell(options: LeptosOptions) -> impl IntoView {
    document_around(options, Some("data-local"), needs_script())
}

/// The document with `body` in it. The attribute `place` of `<html>` tells the browser that the
/// data is there: `data-local` without a server, `data-sync` with one.
fn document_around(
    options: LeptosOptions,
    place: Option<&'static str>,
    body: impl IntoView,
) -> impl IntoView {
    let theme = crate::theme::current();
    let (bar_light, bar_dark) = theme.bar_colours();
    let theme = theme.as_str();
    // Built by hand: `view!` has no `media` attribute for `<meta>`.
    let bar = |media: &'static str, colour: &'static str| {
        leptos::html::meta()
            .name("theme-color")
            .content(colour)
            .attr("media", media)
    };
    let mark = |name: &str| (place == Some(name)).then_some("");
    // The page's Content-Security-Policy carries this render's script nonce.
    #[cfg(feature = "ssr")]
    crate::security_headers::set_page_csp();
    view! {
        <!DOCTYPE html>
        <html lang="en" data-theme=theme data-local=mark("data-local") data-sync=mark("data-sync")>
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                // Installing as an app (APP008, design/pwa.md).
                <link rel="manifest" href="/manifest.webmanifest"/>
                <link rel="icon" type="image/svg+xml" href="/icons/icon.svg"/>
                <link rel="apple-touch-icon" href="/icons/apple-touch-icon.png"/>
                {bar("(prefers-color-scheme: light)", bar_light)}
                {bar("(prefers-color-scheme: dark)", bar_dark)}
                // Here and not in `App`: a page made in the browser is styled from the start.
                <link id="leptos" rel="stylesheet" href="/pkg/bocka.css"/>
                <AutoReload options=options.clone()/>
                <HydrationScripts options/>
                <MetaTags/>
            </head>
            <body>
                {body}
            </body>
        </html>
    }
}

/// Application root: sets up page metadata and the router.
#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();

    view! {
        <Title text="Bocka"/>
        <Router>
            <main>
                <Routes fallback=|| "Page not found.".into_view()>
                    <Route path=StaticSegment("") view=HomePage/>
                    <Route path=StaticSegment("login") view=LoginPage/>
                    <Route path=StaticSegment("setup") view=SetupPage/>
                    <Route path=StaticSegment("settings") view=SettingsPage/>
                    <Route path=StaticSegment("templates") view=TemplatesPage/>
                </Routes>
            </main>
        </Router>
    }
}
