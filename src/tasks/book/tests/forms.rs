//! The request values of views, events and templates, with tags, tasks and events by name.

use super::{
    super::super::{
        custom_views::ViewForm,
        events::EventForm,
        templates::{EventTemplateForm, TaskTemplateForm},
    },
    pair::{Names, New},
};

/// The handles of what is called `names`, as the browser sends them.
fn handles(names: &Names, called: &[String]) -> String {
    let ids: Vec<String> = called.iter().map(|name| names.id(name)).collect();
    ids.join(" ")
}

/// The values of a custom view.
#[derive(Debug, Clone, Default)]
pub struct ViewValues {
    pub name: String,
    pub mode: &'static str,
    pub tags: Vec<String>,
    /// The first and last start date.
    pub start: (String, String),
    /// The first and last due date.
    pub due: (String, String),
    pub basis: &'static str,
    pub days: &'static str,
}

impl ViewValues {
    /// A view that shows the tasks with one of `tags`.
    pub fn tagged(name: &str, tags: &[&str]) -> Box<Self> {
        Box::new(Self {
            name: name.into(),
            mode: "any",
            tags: owned(tags),
            ..Self::default()
        })
    }

    /// Calls `work` with the form.
    pub async fn with<T>(&self, names: &Names, work: impl AsyncFnOnce(ViewForm<'_>) -> T) -> T {
        let tags = handles(names, &self.tags);
        work(self.form(&tags)).await
    }

    /// Calls `work` with the form.
    pub fn with_now<T>(&self, names: &Names, work: impl FnOnce(ViewForm<'_>) -> T) -> T {
        work(self.form(&handles(names, &self.tags)))
    }

    /// The form with the handles `tags`.
    fn form<'a>(&'a self, tags: &'a str) -> ViewForm<'a> {
        ViewForm {
            name: &self.name,
            match_mode: self.mode,
            tags,
            start_from: &self.start.0,
            start_to: &self.start.1,
            due_from: &self.due.0,
            due_to: &self.due.1,
            window_basis: self.basis,
            window_days: self.days,
        }
    }
}

/// The values of an event.
#[derive(Debug, Clone, Default)]
pub struct EventValues {
    pub name: String,
    pub start: String,
    pub end: String,
    pub tags: Vec<String>,
    pub pauses: Vec<String>,
}

impl EventValues {
    /// An event with its period, tags and paused tasks.
    pub fn new(name: &str, period: (&str, &str), tags: &[&str], pauses: &[&str]) -> Box<Self> {
        Box::new(Self {
            name: name.into(),
            start: period.0.into(),
            end: period.1.into(),
            tags: owned(tags),
            pauses: owned(pauses),
        })
    }

    /// Calls `work` with the form.
    pub async fn with<T>(&self, names: &Names, work: impl AsyncFnOnce(EventForm<'_>) -> T) -> T {
        let (tags, pauses) = (handles(names, &self.tags), handles(names, &self.pauses));
        work(self.form(&tags, &pauses)).await
    }

    /// Calls `work` with the form.
    pub fn with_now<T>(&self, names: &Names, work: impl FnOnce(EventForm<'_>) -> T) -> T {
        let (tags, pauses) = (handles(names, &self.tags), handles(names, &self.pauses));
        work(self.form(&tags, &pauses))
    }

    /// The form with the handles `tags` and `pauses`.
    fn form<'a>(&'a self, tags: &'a str, pauses: &'a str) -> EventForm<'a> {
        EventForm {
            name: &self.name,
            start: &self.start,
            end: &self.end,
            tags,
            pauses,
        }
    }
}

/// The values of a task template. `task` has the text as its title, and days as its dates.
#[derive(Debug, Clone, Default)]
pub struct TemplateValues {
    pub task: New,
    pub description: String,
    /// One subtask per line.
    pub subtasks: String,
}

impl TemplateValues {
    /// A template with only a text and subtasks.
    pub fn new(text: &str, subtasks: &str) -> Box<Self> {
        Box::new(Self {
            task: New {
                title: text.into(),
                ..New::default()
            },
            subtasks: subtasks.into(),
            ..Self::default()
        })
    }

    /// The form.
    pub fn form(&self) -> TaskTemplateForm<'_> {
        TaskTemplateForm {
            text: &self.task.title,
            description: &self.description,
            due_offset: &self.task.due,
            start_offset: &self.task.start,
            recur: self.task.recur(),
            remind: self.task.remind,
            subtasks: &self.subtasks,
        }
    }
}

/// The values of an event template.
#[derive(Debug, Clone, Default)]
pub struct PlanValues {
    pub name: String,
    pub length: String,
    pub tags: Vec<String>,
    pub pauses: Vec<String>,
    /// The task lines as the browser sends them.
    pub lines: String,
}

impl PlanValues {
    /// An event template without a length that pauses nothing.
    pub fn new(name: &str, tags: &[&str], lines: &str) -> Box<Self> {
        Box::new(Self {
            name: name.into(),
            tags: owned(tags),
            lines: lines.into(),
            ..Self::default()
        })
    }

    /// Calls `work` with the form.
    pub async fn with<T>(
        &self,
        names: &Names,
        work: impl AsyncFnOnce(EventTemplateForm<'_>) -> T,
    ) -> T {
        let (tags, pauses) = (handles(names, &self.tags), handles(names, &self.pauses));
        work(self.form(&tags, &pauses)).await
    }

    /// Calls `work` with the form.
    pub fn with_now<T>(&self, names: &Names, work: impl FnOnce(EventTemplateForm<'_>) -> T) -> T {
        let (tags, pauses) = (handles(names, &self.tags), handles(names, &self.pauses));
        work(self.form(&tags, &pauses))
    }

    /// The form with the handles `tags` and `pauses`.
    fn form<'a>(&'a self, tags: &'a str, pauses: &'a str) -> EventTemplateForm<'a> {
        EventTemplateForm {
            name: &self.name,
            length: &self.length,
            tags,
            pauses,
            tasks: &self.lines,
        }
    }
}

/// `texts` as owned texts.
fn owned(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| text.to_string()).collect()
}
