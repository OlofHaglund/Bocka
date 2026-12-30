//! Tags (TA001, TA002, TA003, `design/tags.md`): find and create them, put them on tasks,
//! remove unused ones, search, and the lists of the pane and the tag view. Names and search
//! texts are never logged.

use std::collections::BTreeSet;

use super::{
    super::{
        api::TagView,
        error::TaskError,
        tags::{
            TAG_SEPARATOR, TAGS_PER_TASK, TagError, ancestor_names, is_tag_prefix, name_key,
            parent_name, validate_tag_name,
        },
        validation::parse_handle,
    },
    Book, free_moment, new_handle,
    records::Tag,
};
use crate::clock::SECOND;

/// Most tags the instance can have.
pub const MAX_TAGS: i64 = 100;

/// Most new tags that can be created within [`TAG_RATE_WINDOW_SECS`].
pub const MAX_NEW_TAGS_PER_WINDOW: i64 = 20;

/// Length of the rolling window for new tags, in seconds.
pub const TAG_RATE_WINDOW_SECS: i64 = 60;

/// Most entries `search` returns.
pub const SEARCH_LIMIT: i64 = 8;

/// True when the tag with the key `key` is a sub tag, at any level, of the one with `parent`.
fn is_under(key: &str, parent: &str) -> bool {
    key.strip_prefix(parent)
        .is_some_and(|rest| rest.starts_with(TAG_SEPARATOR))
}

impl Book {
    /// The handle of the tag with this key.
    pub fn tag_by_key(&self, key: &str) -> Option<&str> {
        let mut tags = self.tags.iter();
        tags.find(|(_, tag)| tag.key() == key).map(|(id, _)| id)
    }

    /// The tags `ids` for the browser, sorted by name ignoring case.
    pub fn tag_views<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Vec<TagView> {
        let mut tags: Vec<(String, TagView)> = ids
            .into_iter()
            .filter_map(|id| {
                let tag = self.tags.get(id)?;
                let view = TagView {
                    id: id.to_owned(),
                    name: tag.name.clone(),
                };
                Some((tag.key(), view))
            })
            .collect();
        tags.sort_by(|(a, _), (b, _)| a.cmp(b));
        tags.into_iter().map(|(_, view)| view).collect()
    }

    /// The tags of the task `id`, sorted by name.
    pub fn tags_of_task(&self, id: &str) -> Vec<TagView> {
        let tags = self.tasks.get(id).map(|task| task.tags.as_slice());
        self.tag_views(tags.unwrap_or_default().iter().map(String::as_str))
    }

    /// The handles `ids` and those of all their sub tags: a view or an event with a tag
    /// also has its sub tags.
    pub fn with_sub_tags(&self, ids: &[String]) -> BTreeSet<String> {
        let keys: Vec<String> = ids
            .iter()
            .filter_map(|id| self.tags.get(id).map(Tag::key))
            .collect();
        self.tags
            .iter()
            .filter(|(_, tag)| {
                let key = tag.key();
                keys.iter()
                    .any(|parent| key == *parent || is_under(&key, parent))
            })
            .map(|(id, _)| id.to_owned())
            .collect()
    }

    /// The main tags, sorted by name (pane).
    pub fn main_tags(&self) -> Vec<TagView> {
        let main = |(id, tag): (_, &Tag)| parent_name(&tag.name).is_none().then_some(id);
        self.tag_views(self.tags.iter().filter_map(main))
    }

    /// The sub tags of the tag `id` at every level, sorted by name.
    pub fn sub_tags(&self, id: &str) -> Vec<TagView> {
        let family = self.with_sub_tags(&[id.to_owned()]);
        self.tag_views(family.iter().map(String::as_str).filter(|sub| *sub != id))
    }

    /// The parent of the tag `id`; `None` for a main tag.
    pub fn parent_tag(&self, id: &str) -> Option<TagView> {
        let parent = parent_name(&self.tags.get(id)?.name)?;
        self.tag_views(self.tag_by_key(&name_key(parent))).pop()
    }

    /// Checks tag handles from a request and returns them as stored. A malformed or unknown
    /// one is [`TagError::Gone`].
    pub fn find_tags(&self, handles: &[String]) -> Result<Vec<String>, TaskError> {
        let found: Option<Vec<String>> = handles
            .iter()
            .map(|handle| parse_handle(handle).filter(|id| self.tags.get(id).is_some()))
            .collect();
        found.ok_or_else(|| {
            leptos::logging::warn!("tag gone");
            TagError::Gone.into()
        })
    }

    /// The handles of the tags `names`, creating those that don't exist, with their missing
    /// parents (TA003). An existing tag keeps its spelling. All new tags, parents included,
    /// must fit the limit ([`TagError::Limit`]) and the rate ([`TagError::Rate`]).
    pub fn find_or_create_tags(
        &mut self,
        names: &[String],
        now: i64,
    ) -> Result<Vec<String>, TaskError> {
        let spellings: Vec<&str> = names.iter().map(String::as_str).collect();
        if self.is_merging {
            self.note_aliases(&spellings)?;
        }
        let missing = self.missing_tags(&spellings);
        if !missing.is_empty() {
            self.check_new_tags(missing.len(), now)?;
        }
        for name in missing {
            let created_at = free_moment(now, self.tags.iter().map(|(_, tag)| tag.created_at));
            let tag = Tag {
                name: name.to_owned(),
                created_at,
                pinned_at: None,
            };
            self.tags.insert(&new_handle("tag", &name_key(name))?, tag);
        }
        let ids = names.iter().map(|name| self.tag_by_key(&name_key(name)));
        Ok(ids.flatten().map(str::to_owned).collect())
    }

    /// Notes for each tag of `names` that exists, parents included, the handle it would have
    /// got as a new one: a device that didn't have it gave it that (`design/sync.md`).
    fn note_aliases(&mut self, names: &[&str]) -> Result<(), TaskError> {
        let mut keys: Vec<String> = names
            .iter()
            .flat_map(|name| ancestor_names(name).into_iter().chain([*name]))
            .map(name_key)
            .collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            if let Some(id) = self.tag_by_key(&key).map(str::to_owned) {
                self.tag_aliases.push((new_handle("tag", &key)?, id));
            }
        }
        Ok(())
    }

    /// The tags to create so that all of `names` exist, parents included and before their sub
    /// tags.
    pub(crate) fn missing_tags<'a>(&self, names: &[&'a str]) -> Vec<&'a str> {
        // Main tags first, so a name that is also a parent of another keeps its spelling.
        let mut spellings = names.to_vec();
        spellings.sort_by_key(|name| ancestor_names(name).len());
        let mut missing: Vec<&'a str> = Vec::new();
        for name in &spellings {
            for part in ancestor_names(name).into_iter().chain([*name]) {
                let key = name_key(part);
                let is_new = self.tag_by_key(&key).is_none()
                    && !missing.iter().any(|other| name_key(other) == key);
                if is_new {
                    missing.push(part);
                }
            }
        }
        missing
    }

    /// Checks that `count` more tags may be created now.
    fn check_new_tags(&self, count: usize, now: i64) -> Result<(), TaskError> {
        if self.counted(self.tags.len() + count) > MAX_TAGS as usize {
            leptos::logging::warn!("tag limit reached");
            return Err(TagError::Limit.into());
        }
        let since = now - TAG_RATE_WINDOW_SECS * SECOND;
        let recent = self.tags.iter().filter(|(_, tag)| tag.created_at > since);
        if !self.is_merging && recent.count() + count > MAX_NEW_TAGS_PER_WINDOW as usize {
            leptos::logging::warn!("tag rate limit hit");
            return Err(TagError::Rate.into());
        }
        Ok(())
    }

    /// Puts tags on the task `id`: those named by `handles` ([`TagError::Gone`]) and those
    /// called `names`, created when missing. Tags it already has are no error; more than 10
    /// afterwards is [`TagError::Count`].
    pub fn add_tags(
        &mut self,
        id: &str,
        handles: &[String],
        names: &[String],
        now: i64,
    ) -> Result<(), TaskError> {
        // A tag that was deleted meanwhile must not cost the task of another device.
        let is_kept = |handle: &&String| {
            !self.is_merging || parse_handle(handle).is_some_and(|id| self.tags.get(&id).is_some())
        };
        let handles: Vec<String> = handles.iter().filter(is_kept).cloned().collect();
        let mut wanted: BTreeSet<String> = self.find_tags(&handles)?.into_iter().collect();
        let current = self.tasks.get(id).ok_or(TaskError::Gone)?;
        wanted.extend(current.tags.iter().cloned());
        // Counted before anything is created, so this error comes before the tag limits.
        let mut new_keys = BTreeSet::new();
        for name in names {
            let key = name_key(name);
            match self.tag_by_key(&key) {
                Some(tag) => {
                    wanted.insert(tag.to_owned());
                }
                None => {
                    new_keys.insert(key);
                }
            }
        }
        if self.counted(wanted.len() + new_keys.len()) > TAGS_PER_TASK {
            return Err(TagError::Count.into());
        }
        wanted.extend(self.find_or_create_tags(names, now)?);
        if let Some(task) = self.tasks.get_mut(id) {
            task.tags = wanted.into_iter().collect();
        }
        Ok(())
    }

    /// Adds the tag called `raw_name` (without `#`) to a task and returns the task's tags.
    pub fn add_task_tag(
        &mut self,
        task: &str,
        raw_name: &str,
        now: i64,
    ) -> Result<Vec<TagView>, TaskError> {
        let name = validate_tag_name(raw_name)?;
        let task = self.find_task(task)?;
        self.add_tags(&task, &[], &[name], now)?;
        Ok(self.tags_of_task(&task))
    }

    /// Removes a tag from a task, and the tag itself when nothing uses it any more. Returns
    /// the task's tags.
    pub fn remove_task_tag(&mut self, task: &str, tag: &str) -> Result<Vec<TagView>, TaskError> {
        let id = self.find_task(task)?;
        let tag = self.find_tags(&[tag.to_owned()])?.remove(0);
        if let Some(task) = self.tasks.get_mut(&id) {
            task.tags.retain(|other| *other != tag);
        }
        self.delete_tag_if_unused(&tag);
        Ok(self.tags_of_task(&id))
    }

    /// True when a task, view, event or event template has the tag.
    fn is_tag_used(&self, id: &str) -> bool {
        let has = |tags: &[String]| tags.iter().any(|tag| tag == id);
        self.tasks.iter().any(|(_, task)| has(&task.tags))
            || self.views.iter().any(|(_, view)| has(&view.tags))
            || self.events.iter().any(|(_, event)| has(&event.tags))
            || self
                .event_templates
                .iter()
                .any(|(_, template)| has(&template.tags))
    }

    /// [`Book::delete_tag_if_unused`] for each of `ids`.
    pub(super) fn delete_unused_tags<'a>(&mut self, ids: impl IntoIterator<Item = &'a String>) {
        for id in ids {
            self.delete_tag_if_unused(id);
        }
    }

    /// Deletes the tag when nothing uses it and it has no sub tag, and then its parent in the
    /// same way, so that unused tags don't count toward the limit.
    pub fn delete_tag_if_unused(&mut self, id: &str) {
        let mut next = Some(id.to_owned());
        while let Some(id) = next.take() {
            let has_sub_tags = self.with_sub_tags(std::slice::from_ref(&id)).len() > 1;
            if has_sub_tags || self.is_tag_used(&id) {
                return;
            }
            next = self.parent_tag(&id).map(|parent| parent.id);
            self.tags.remove(&id);
        }
    }

    /// Autocomplete: the first [`SEARCH_LIMIT`] tags whose name starts with `prefix`, ignoring
    /// case. A text that can't be the start of a tag name finds nothing.
    pub fn search_tags(&self, prefix: &str) -> Vec<TagView> {
        if !is_tag_prefix(prefix) {
            return Vec::new();
        }
        let prefix = name_key(prefix);
        let matches = self
            .tags
            .iter()
            .filter(|(_, tag)| tag.key().starts_with(&prefix));
        let mut found = self.tag_views(matches.map(|(id, _)| id));
        found.truncate(SEARCH_LIMIT as usize);
        found
    }
}
