//! Pinned views, events and tags (VL004, `design/views.md` "Pinning").

use super::{
    super::{
        api::{EventLink, PinnedItem, TagView, ViewLink},
        error::TaskError,
        tags::TagError,
        view_store::view_gone,
        views::View,
    },
    Book,
    records::Event,
};

/// An event for the browser.
pub fn event_link(id: &str, event: &Event) -> EventLink {
    EventLink {
        id: id.to_owned(),
        name: event.name.clone(),
        start_date: event.start.to_string(),
        end_date: event.end.to_string(),
        paused: event.paused.len() as i64,
    }
}

impl Book {
    /// Pins or unpins what `view` names. Pinning again keeps its place. The default views
    /// can't be pinned.
    pub fn set_pinned(&mut self, view: &View, pinned: bool, now: i64) -> Result<(), TaskError> {
        let place = match view {
            View::Custom(id) => self.views.get_mut(id).map(|view| &mut view.pinned_at),
            View::Event(id) => self.events.get_mut(id).map(|event| &mut event.pinned_at),
            View::Tag(id) => self.tags.get_mut(id).map(|tag| &mut tag.pinned_at),
            View::Today | View::Tomorrow | View::All => None,
        };
        let Some(pinned_at) = place else {
            if matches!(view, View::Tag(_)) {
                leptos::logging::warn!("tag gone");
                return Err(TagError::Gone.into());
            }
            return Err(view_gone());
        };
        *pinned_at = pinned.then(|| pinned_at.unwrap_or(now));
        leptos::logging::log!("view pin saved: pinned={pinned}");
        Ok(())
    }

    /// What is pinned, first pinned first.
    pub fn pinned(&self) -> Vec<PinnedItem> {
        let mut pinned: Vec<(i64, PinnedItem)> = Vec::new();
        // In the order that decides when two were pinned at the same time.
        for (id, event) in self.events.iter() {
            let item = || PinnedItem::Event(event_link(id, event));
            pinned.extend(event.pinned_at.map(|at| (at, item())));
        }
        for (id, tag) in self.tags.iter() {
            let (id, name) = (id.to_owned(), tag.name.clone());
            let item = PinnedItem::Tag(TagView { id, name });
            pinned.extend(tag.pinned_at.map(|at| (at, item)));
        }
        for (id, view) in self.views.iter() {
            let (id, name) = (id.to_owned(), view.name.clone());
            let item = PinnedItem::View(ViewLink { id, name });
            pinned.extend(view.pinned_at.map(|at| (at, item)));
        }
        pinned.sort_by_key(|(at, _)| *at);
        pinned.into_iter().map(|(_, item)| item).collect()
    }
}
