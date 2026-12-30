//! Renaming and deleting a tag (TA004, `design/tags.md` "Renaming and deleting"). Names are
//! never logged.

use std::collections::BTreeSet;

use super::{
    super::{
        error::TaskError,
        tag_api::{TagUsage, TagUser, TagUserKind},
        tags::{
            TAG_SEPARATOR, TagError, name_key, parent_name, parse_title, rename_in_text,
            validate_tag_name,
        },
        validation::parse_handle,
    },
    Book, Moment, Records,
};
use serde::{Serialize, de::DeserializeOwned};

/// Changes the words of a tag in the texts that `texts` finds in each record of `records`.
/// Records without the tag are not written.
fn rename_in_records<R: Clone + Serialize + DeserializeOwned>(
    records: &mut Records<R>,
    old_key: &str,
    new_name: &str,
    texts: impl Fn(&mut R) -> Vec<&mut String>,
) -> Result<(), TaskError> {
    let ids: Vec<String> = records.iter().map(|(id, _)| id.to_owned()).collect();
    for id in ids {
        let Some(mut record) = records.get(&id).cloned() else {
            continue;
        };
        let mut is_changed = false;
        for text in texts(&mut record) {
            let Some(new) = rename_in_text(text, old_key, new_name) else {
                continue;
            };
            if parse_title(&new).is_err() {
                leptos::logging::warn!("tag not renamed: code=tag_template");
                return Err(TagError::Template.into());
            }
            *text = new;
            is_changed = true;
        }
        if is_changed {
            records.insert(&id, record);
        }
    }
    Ok(())
}

impl Book {
    /// The views, events and event templates that use one of the tags `ids`, with whether
    /// each has nothing to go by without them. Sorted by kind and name.
    fn tag_users(&self, ids: &BTreeSet<String>) -> Vec<(TagUser, bool)> {
        let uses = |tags: &[String]| tags.iter().any(|tag| ids.contains(tag));
        let has_only = |tags: &[String]| tags.iter().all(|tag| ids.contains(tag));
        let mut users: Vec<(TagUser, bool)> = Vec::new();
        let mut add = |kind, mut found: Vec<(&str, &String, bool)>| {
            found.sort_by_key(|(id, name, _)| (name.to_lowercase(), id.to_string()));
            users.extend(found.into_iter().map(|(id, name, is_emptied)| {
                let (id, name) = (id.to_owned(), name.clone());
                (TagUser { kind, id, name }, is_emptied)
            }));
        };
        let views = self.views.iter().filter(|(_, view)| uses(&view.tags));
        let views = views.map(|(id, view)| {
            let has_dates = view.start.is_set() || view.due.is_set() || view.window.is_some();
            (id, &view.name, !has_dates && has_only(&view.tags))
        });
        add(TagUserKind::View, views.collect());
        let events = self.events.iter().filter(|(_, event)| uses(&event.tags));
        let events = events.map(|(id, event)| (id, &event.name, has_only(&event.tags)));
        add(TagUserKind::Event, events.collect());
        let templates = self.event_templates.iter();
        let templates = templates.filter(|(_, template)| uses(&template.tags));
        let templates = templates.map(|(id, t)| (id, &t.name, has_only(&t.tags)));
        add(TagUserKind::EventTemplate, templates.collect());
        users
    }

    /// Where a tag and its sub tags are used, for the dialogs.
    pub fn tag_usage(&self, handle: &str) -> Result<TagUsage, TaskError> {
        let id = self.find_tags(&[handle.to_owned()])?.remove(0);
        let tag = self.tags.get(&id).ok_or(TagError::Gone)?;
        let family = self.with_sub_tags(std::slice::from_ref(&id));
        let has_tag = |task: &super::records::Task| task.tags.iter().any(|t| family.contains(t));
        let tasks = self.tasks.iter().filter(|(_, task)| has_tag(task)).count();
        let (deleted, changed): (Vec<_>, Vec<_>) = self
            .tag_users(&family)
            .into_iter()
            .partition(|(_, is_emptied)| *is_emptied);
        let user = |(user, _)| user;
        Ok(TagUsage {
            name: tag.name.clone(),
            sub_tags: self.sub_tags(&id),
            tasks: tasks as i64,
            deleted: deleted.into_iter().map(user).collect(),
            changed: changed.into_iter().map(user).collect(),
        })
    }

    /// Gives a tag the new name `raw`: its own part, after the last `/`. The names of its sub
    /// tags follow, and so do its words in templates and actions.
    pub fn rename_tag(&mut self, handle: &str, raw: &str) -> Result<(), TaskError> {
        let segment = validate_tag_name(raw)?;
        if segment.contains(TAG_SEPARATOR) {
            return Err(TagError::Name.into());
        }
        let id = self.find_tags(&[handle.to_owned()])?.remove(0);
        let old = self.tags.get(&id).ok_or(TagError::Gone)?.clone();
        let name = match parent_name(&old.name) {
            Some(parent) => format!("{parent}{TAG_SEPARATOR}{segment}"),
            None => segment,
        };
        validate_tag_name(&name)?;
        let key = name_key(&name);
        if key != old.key() && self.tag_by_key(&key).is_some() {
            leptos::logging::warn!("tag name taken");
            return Err(TagError::Taken.into());
        }
        // The new name is free, so no sub tag of it exists either.
        let depth = old.name.split(TAG_SEPARATOR).count();
        let family = self.with_sub_tags(&[id]);
        for id in &family {
            if let Some(tag) = self.tags.get_mut(id) {
                let rest = tag.name.split(TAG_SEPARATOR).skip(depth);
                let parts: Vec<&str> = std::iter::once(name.as_str()).chain(rest).collect();
                tag.name = validate_tag_name(&parts.join("/"))?;
            }
        }
        let old_key = old.key();
        rename_in_records(&mut self.task_templates, &old_key, &name, |template| {
            let subtasks = template.subtasks.iter_mut();
            std::iter::once(&mut template.text)
                .chain(subtasks)
                .collect()
        })?;
        rename_in_records(&mut self.event_templates, &old_key, &name, |template| {
            let lines = template.lines.iter_mut();
            lines.map(|line| &mut line.text).collect()
        })?;
        rename_in_records(&mut self.tasks, &old_key, &name, |task| {
            let actions = task.actions.iter_mut().chain(&mut task.timer_actions);
            actions.map(|action| &mut action.text).collect()
        })?;
        leptos::logging::log!("tag renamed: sub_tags={}", family.len() - 1);
        Ok(())
    }

    /// Deletes a tag with its sub tags, and the views, events and event templates that have
    /// nothing else to go by; everything else only loses the tag. `confirmed` has the handles
    /// that the owner agreed to delete, separated by spaces: without one of them nothing is
    /// deleted. Returns the handles of the deleted tags.
    pub fn delete_tag(
        &mut self,
        handle: &str,
        confirmed: &str,
        now: Moment<'_>,
    ) -> Result<Vec<String>, TaskError> {
        let confirmed: BTreeSet<String> = confirmed
            .split_whitespace()
            .filter_map(parse_handle)
            .collect();
        let id = self.find_tags(&[handle.to_owned()])?.remove(0);
        let parent = self.parent_tag(&id);
        let family = self.with_sub_tags(std::slice::from_ref(&id));
        let emptied: Vec<TagUser> = self
            .tag_users(&family)
            .into_iter()
            .filter_map(|(user, is_emptied)| is_emptied.then_some(user))
            .collect();
        let sub_tags = family.iter().filter(|tag| **tag != id);
        let mut deleted = sub_tags.chain(emptied.iter().map(|user| &user.id));
        if !deleted.all(|id| confirmed.contains(id)) {
            leptos::logging::warn!("tag not deleted: code=tag_confirm");
            return Err(TagError::Confirm.into());
        }
        let mut released: BTreeSet<String> = BTreeSet::new();
        for user in &emptied {
            match user.kind {
                TagUserKind::View => {
                    self.views.remove(&user.id);
                }
                TagUserKind::Event => {
                    let event = self.remove_event(&user.id);
                    released.extend(event.into_iter().flat_map(|event| event.paused));
                }
                TagUserKind::EventTemplate => {
                    self.event_templates.remove(&user.id);
                }
            }
        }
        let released: Vec<String> = released.into_iter().collect();
        self.settle_released(&released, now);
        self.tasks.strip_tags(&family, |task| &mut task.tags);
        self.views.strip_tags(&family, |view| &mut view.tags);
        self.events.strip_tags(&family, |event| &mut event.tags);
        self.event_templates
            .strip_tags(&family, |template| &mut template.tags);
        for id in &family {
            self.tags.remove(id);
        }
        if let Some(parent) = parent {
            self.delete_tag_if_unused(&parent.id);
        }
        leptos::logging::log!(
            "tag deleted: sub_tags={} views_events_templates={}",
            family.len() - 1,
            emptied.len()
        );
        Ok(family.into_iter().collect())
    }
}

impl<R: Clone + Serialize + DeserializeOwned> Records<R> {
    /// Takes the tags `gone` out of every record that has one.
    fn strip_tags(&mut self, gone: &BTreeSet<String>, tags: impl Fn(&mut R) -> &mut Vec<String>) {
        let ids: Vec<String> = self.iter().map(|(id, _)| id.to_owned()).collect();
        for id in ids {
            let Some(mut record) = self.get(&id).cloned() else {
                continue;
            };
            let list = tags(&mut record);
            let before = list.len();
            list.retain(|tag| !gone.contains(tag));
            if list.len() < before {
                self.insert(&id, record);
            }
        }
    }
}
