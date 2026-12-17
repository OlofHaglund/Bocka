//! The colour theme (APP007, `design/settings.md`, "Theme").
//!
//! The choice is a per-browser cookie `theme` with exactly three values. The
//! server maps whatever the cookie holds to one of them ([`Theme::parse`]; anything
//! else is `system`) and renders only that fixed word as the `data-theme`
//! attribute of `<html>`, so the first paint has the right colours and no cookie
//! text ever reaches the markup. The browser changes the cookie and the attribute
//! together (`pages::browser::set_theme`); there is no server function.

/// The cookie name.
pub const COOKIE_NAME: &str = "theme";

/// A colour theme choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    /// Follow the operating system (`prefers-color-scheme`); the default.
    #[default]
    System,
    /// Always the light colours.
    Light,
    /// Always the dark colours.
    Dark,
}

impl Theme {
    /// All choices, in the order the settings page lists them.
    pub const ALL: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];

    /// The fixed word stored in the cookie and rendered in `data-theme`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// The label shown next to the choice.
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    /// The colours of the title bar around the installed app (`theme-color`,
    /// APP008) when the system is light and when it is dark: the page background
    /// (`--bg` in `style/main.css`) of the theme shown then.
    pub fn bar_colours(self) -> (&'static str, &'static str) {
        const LIGHT: &str = "#f5f5f7";
        const DARK: &str = "#131316";
        match self {
            Self::System => (LIGHT, DARK),
            Self::Light => (LIGHT, LIGHT),
            Self::Dark => (DARK, DARK),
        }
    }

    /// Maps text to a theme: exactly `system`, `light` or `dark`; anything else
    /// (empty, other case, hostile or very long text) is [`Theme::System`].
    pub fn parse(raw: &str) -> Self {
        match raw {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    /// The theme in the first `theme` cookie of the `Cookie` header values; no
    /// cookie is [`Theme::System`]. Later `theme` cookies are ignored.
    pub fn from_cookies<'a>(headers: impl IntoIterator<Item = &'a str>) -> Self {
        headers
            .into_iter()
            .flat_map(|header| header.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(name, _)| *name == COOKIE_NAME)
            .map_or(Self::System, |(_, value)| Self::parse(value))
    }
}

/// The theme of the current page: on the server the request's cookie, in the
/// browser the `data-theme` the server rendered (so hydration matches).
pub fn current() -> Theme {
    #[cfg(feature = "ssr")]
    {
        use axum::http::{header, request::Parts};
        leptos::prelude::use_context::<Parts>()
            .map(|parts| {
                Theme::from_cookies(
                    parts
                        .headers
                        .get_all(header::COOKIE)
                        .iter()
                        .filter_map(|v| v.to_str().ok()),
                )
            })
            .unwrap_or_default()
    }
    #[cfg(not(feature = "ssr"))]
    {
        Theme::parse(&crate::pages::browser::document_theme())
    }
}
