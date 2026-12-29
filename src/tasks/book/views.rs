//! Creating, changing and deleting custom views (VL002, VL003, VL005, `design/views.md`), and
//! the limits and names they share with events. Names are never logged.

use super::{
    super::{
        api::{ViewDetail, ViewLink},
        custom_views::{NewView, ViewError, ViewForm, validate_view},
        error::TaskError,
        tags::name_key,
        validation::{CalDate, parse_handle},
    },
    Book, free_moment, new_handle,
    records::CustomView,
};
use crate::clock::SECOND;

/// Most custom views the instance can have.
pub const MAX_VIEWS: i64 = 20;

/// Most events the instance can have (EV001).
pub const MAX_EVENTS: i64 = 100;

/// Most views and events that can be created within [`VIEW_RATE_WINDOW_SECS`].
pub const MAX_VIEWS_PER_WINDOW: i64 = 5;

/// Length of the rolling creation window, in seconds.
pub const VIEW_RATE_WINDOW_SECS: i64 = 60;

/// What [`check_limits`] is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Creating {
    /// A custom view.
    View,
    /// An event (EV001).
    Event,
}

/// Logs a missing view or event (never the handle) and returns
/// [`TaskError::ViewGone`].
pub(crate) fn view_gone() -> TaskError {
    leptos::logging::warn!("view gone");
    TaskError::ViewGone
}

/// `ids` in the order they are stored in.
pub(super) fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

/// The record of a checked view.
fn record(new: &NewView, created_at: i64, pinned_at: Option<i64>) -> CustomView {
    CustomView {
        name: new.name.clone(),
        mode: new.mode,
        start: new.start,
        due: new.due,
        window: new.window,
        tags: sorted(new.tags.clone()),
        created_at,
        pinned_at,
    }
}

impl Book {
    /// Checks that one more view or event may be created now: each kind has its own limit,
    /// and the number per minute counts both.
    pub(super) fn check_new_view(&self, creating: Creating, now: i64) -> Result<(), TaskError> {
        let (total, most, error) = match creating {
            Creating::View => (self.views.len(), MAX_VIEWS, ViewError::Limit),
            Creating::Event => (self.events.len(), MAX_EVENTS, ViewError::EventLimit),
        };
        if total >= most as usize {
            leptos::logging::warn!("{} reached", error.code());
            return Err(error.into());
        }
        let since = now - VIEW_RATE_WINDOW_SECS * SECOND;
        let views = self.views.iter().map(|(_, view)| view.created_at);
        let events = self.events.iter().map(|(_, event)| event.created_at);
        let recent = views.chain(events).filter(|at| *at > since).count();
        if recent >= MAX_VIEWS_PER_WINDOW as usize {
            leptos::logging::warn!("view rate limit hit");
            return Err(ViewError::Rate.into());
        }
        Ok(())
    }

    /// Checks that no view or event is called `name`, ignoring case, except the one that has
    /// the name `own` now.
    pub(super) fn check_name_is_free(
        &self,
        name: &str,
        own: Option<&str>,
    ) -> Result<(), TaskError> {
        let key = name_key(name);
        if own.is_some_and(|own| name_key(own) == key) {
            return Ok(());
        }
        let views = self.views.iter().map(|(_, view)| &view.name);
        let events = self.events.iter().map(|(_, event)| &event.name);
        if views.chain(events).any(|other| name_key(other) == key) {
            leptos::logging::warn!("view name taken");
            return Err(ViewError::NameTaken.into());
        }
        Ok(())
    }

    /// The handle of a view from a request, as stored.
    fn find_view(&self, handle: &str) -> Result<String, TaskError> {
        parse_handle(handle)
            .filter(|id| self.views.get(id).is_some())
            .ok_or_else(view_gone)
    }

    /// Creates a custom view.
    pub fn create_view(&mut self, form: &ViewForm<'_>, now: i64) -> Result<ViewLink, TaskError> {
        let new = validate_view(form).inspect_err(|e| {
            let length = form.name.chars().count();
            leptos::logging::warn!("view rejected: code={} name_length={length}", e.code());
        })?;
        self.find_tags(&new.tags)?;
        self.check_new_view(Creating::View, now)?;
        self.check_name_is_free(&new.name, None)?;
        let created_at = free_moment(now, self.views.iter().map(|(_, view)| view.created_at));
        let id = new_handle()?;
        self.views.insert(&id, record(&new, created_at, None));
        leptos::logging::log!(
            "view created: name_length={} tags={}",
            new.name.chars().count(),
            new.tags.len()
        );
        Ok(ViewLink { id, name: new.name })
    }

    /// A custom view with its conditions, for its dialog.
    pub fn get_view(&self, handle: &str) -> Result<ViewDetail, TaskError> {
        let id = self.find_view(handle)?;
        let view = self.views.get(&id).ok_or_else(view_gone)?;
        let text = |day: Option<CalDate>| day.map(|day| day.to_string()).unwrap_or_default();
        let (window_basis, window_days) = view
            .window
            .map(|(basis, days)| (basis.as_str().to_owned(), days.to_string()))
            .unwrap_or_default();
        Ok(ViewDetail {
            name: view.name.clone(),
            match_mode: view.mode.as_str().to_owned(),
            tags: self.tag_views(view.tags.iter().map(String::as_str)),
            start_from: text(view.start.from),
            start_to: text(view.start.to),
            due_from: text(view.due.from),
            due_to: text(view.due.to),
            window_basis,
            window_days,
            id,
        })
    }

    /// Replaces the name and conditions of a custom view.
    pub fn update_view(
        &mut self,
        handle: &str,
        form: &ViewForm<'_>,
    ) -> Result<ViewLink, TaskError> {
        let new = validate_view(form).inspect_err(|e| {
            let length = form.name.chars().count();
            leptos::logging::warn!(
                "view change rejected: code={} name_length={length}",
                e.code()
            );
        })?;
        let id = self.find_view(handle)?;
        self.find_tags(&new.tags)?;
        let old = self.views.get(&id).cloned().ok_or_else(view_gone)?;
        self.check_name_is_free(&new.name, Some(&old.name))?;
        self.views
            .insert(&id, record(&new, old.created_at, old.pinned_at));
        self.delete_unused_tags(&old.tags);
        leptos::logging::log!(
            "view changed: name_length={} tags={}",
            new.name.chars().count(),
            new.tags.len()
        );
        Ok(ViewLink { id, name: new.name })
    }

    /// Deletes a custom view; its tasks don't change.
    pub fn delete_view(&mut self, handle: &str) -> Result<(), TaskError> {
        let id = self.find_view(handle)?;
        if let Some(view) = self.views.remove(&id) {
            self.delete_unused_tags(&view.tags);
        }
        leptos::logging::log!("view deleted");
        Ok(())
    }
}
