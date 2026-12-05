//! Root UI component, routes and the HTML document shell.

use leptos::prelude::*;
use leptos_meta::{MetaTags, Stylesheet, Title, provide_meta_context};
use leptos_router::{
    StaticSegment,
    components::{Route, Router, Routes},
};

use crate::pages::{HomePage, LoginPage, SettingsPage, SetupPage, TemplatesPage};

/// Full HTML document rendered by the server around [`App`].
///
/// `<html>` carries `data-theme` (`system`, `light` or `dark`) from the `theme`
/// cookie on every page, including login and setup (APP007).
pub fn shell(options: LeptosOptions) -> impl IntoView {
    let theme = crate::theme::current().as_str();
    // The page's Content-Security-Policy carries this render's script nonce.
    #[cfg(feature = "ssr")]
    crate::security_headers::set_page_csp();
    view! {
        <!DOCTYPE html>
        <html lang="en" data-theme=theme>
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                <AutoReload options=options.clone()/>
                <HydrationScripts options/>
                <MetaTags/>
            </head>
            <body>
                <App/>
            </body>
        </html>
    }
}

/// Application root: sets up page metadata and the router.
#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();

    view! {
        <Stylesheet id="leptos" href="/pkg/bocka.css"/>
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
