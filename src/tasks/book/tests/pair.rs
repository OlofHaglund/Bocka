//! What the owner does, step by step: a [`Change`] names tasks, tags and the rest by title or
//! name. After each one the changed book must be the same as what was saved and is read
//! again, and [`assert_valid`] must hold.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Debug,
};

use serde::{Serialize, de::DeserializeOwned};

use super::{
    super::{
        super::{
            error::TaskError,
            events::EventForm,
            recurrence::RecurFields,
            tags::{ancestor_names, name_key},
            templates::EventTemplateForm,
            views::View,
        },
        Book, Moment, Records,
        create::{InEvent, NewTask},
        records::{Notification, Task},
        reminders::Fired,
        zone::Zone,
    },
    forms::{EventValues, PlanValues, TemplateValues, ViewValues},
    moment,
};
use crate::{
    backup::{self, check::Checked},
    clock,
    storage::memory::Memory,
};

/// Calls `work` with the request values of a new task.
macro_rules! with_new_task {
    ($names:expr, $new:expr, |$task:ident, $in_event:ident| $work:expr) => {{
        let tags: Vec<String> = $new.tags.iter().map(|tag| $names.id(tag)).collect();
        let (tags, event) = (tags.join(" "), $names.id(&$new.event));
        let $task = NewTask {
            title: &$new.title,
            due: &$new.due,
            start: &$new.start,
            tags: &tags,
            recur: $new.recur(),
            remind: $new.remind,
        };
        let $in_event = InEvent {
            event: &event,
            phase: $new.phase,
        };
        $work
    }};
}

/// A change. Tasks, tags, views and events are named by title or name, templates by `tt:` and
/// their text or `et:` and their name; a name that doesn't exist is sent as it is, which is a
/// malformed handle.
#[derive(Debug, Clone)]
pub enum Change {
    /// Creates a task: title, due date, start date, tags, repeat rule, reminder, event, phase.
    Create(Box<New>),
    /// Adds a tag to a task: the task and the tag as typed.
    AddTag(String, String),
    /// Removes a tag from a task.
    RemoveTag(String, String),
    /// Creates a subtask: the parent and the title.
    Subtask(String, String),
    /// Connects a task to a parent; an empty parent makes it independent.
    SetParent(String, String),
    /// Moves a task next to another one, to the side of the newer ones or not.
    Move(String, String, bool),
    /// Pins or unpins `tag:<name>`, `custom:<name>`, `event:<name>` or a default view.
    Pin(String, bool),
    /// Checks a task: the due date shown, and whether its open subtasks are completed too.
    Check(String, String, bool),
    /// Unchecks a task.
    Uncheck(String),
    /// Saves a title.
    Title(String, String),
    /// Saves a description.
    Description(String, String),
    /// Saves the dates, the repeat rule and the reminder of a task; the other values of `New`
    /// are not used.
    Dates(String, Box<New>),
    /// Saves the actions of a task for a trigger, as the browser sends them.
    Actions(String, &'static str, String),
    /// Sets the phase of a task in an event.
    Phase(String, String, &'static str),
    /// Delays a task.
    Delay(String, String),
    /// Starts the timer of a task: its length as typed.
    StartTimer(String, &'static str),
    /// Stops the timer of a task.
    StopTimer(String),
    /// Ends the timers whose time is up.
    EndTimers,
    /// Deletes a task.
    Delete(String),
    /// Brings back what the delete with this number (from 0) removed; an unknown token when
    /// there was none.
    Undo(usize),
    /// Forgets the deleted tasks that can't be brought back any more.
    Purge,
    /// Sets how long completed tasks are kept.
    Keep(&'static str),
    /// Removes the old completed tasks.
    RemoveOld,
    /// Creates a custom view.
    CreateView(Box<ViewValues>),
    /// Changes a custom view.
    UpdateView(String, Box<ViewValues>),
    /// Deletes a custom view.
    DeleteView(String),
    /// Creates an event, with the tasks of an event template unless that is empty.
    CreateEvent(Box<EventValues>, String),
    /// Changes an event.
    UpdateEvent(String, Box<EventValues>),
    /// Deletes an event.
    DeleteEvent(String),
    /// Deletes those of the events that are old.
    DeleteOldEvents(Vec<String>),
    /// Saves a task template: a new one when the first value is empty.
    SaveTaskTemplate(String, Box<TemplateValues>),
    /// Saves an event template: a new one when the first value is empty.
    SaveEventTemplate(String, Box<PlanValues>),
    /// Deletes a template.
    DeleteTemplate(String),
    /// Creates a task from a task template.
    UseTemplate(String),
    /// Saves a task as a template.
    SaveTask(String),
    /// Saves an event as a template.
    SaveEvent(String),
    /// Renames a tag: its own part of the name, as typed.
    RenameTag(String, String),
    /// Deletes a tag; what the owner agreed to delete with it.
    DeleteTag(String, Vec<String>),
    /// Sends the reminders that are due.
    Remind,
    /// Sends the waiting notifications.
    Notify,
}

/// The values of a new task, or of the dates of one.
#[derive(Debug, Clone, Default)]
pub struct New {
    pub title: String,
    pub due: String,
    pub start: String,
    pub tags: Vec<String>,
    pub recur: &'static str,
    pub n: &'static str,
    pub unit: &'static str,
    pub weekday: &'static str,
    pub until: String,
    pub remind: &'static str,
    pub event: String,
    pub phase: &'static str,
}

impl New {
    /// A task with only a title.
    pub fn titled(title: impl Into<String>) -> Change {
        Change::Create(Box::new(Self {
            title: title.into(),
            ..Self::default()
        }))
    }

    /// The fields of the repeat rule.
    pub fn recur(&self) -> RecurFields<'_> {
        RecurFields {
            recur: self.recur,
            n: self.n,
            unit: self.unit,
            weekday: self.weekday,
            until: &self.until,
            ..RecurFields::default()
        }
    }
}

/// Names records in the order of the times in `texts` by their text: of several with the same
/// text the oldest has it alone; the others are called `text (2)` and so on.
fn numbered<'a>(mut texts: Vec<(i64, &'a str, String)>) -> Vec<(&'a str, String)> {
    texts.sort_by_key(|(created_at, ..)| *created_at);
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    let name = |(_, id, text): (i64, &'a str, String)| {
        let count = count.entry(text.clone()).or_default();
        *count += 1;
        match count {
            1 => (id, text),
            _ => (id, format!("{text} ({count})")),
        }
    };
    texts.into_iter().map(name).collect()
}

/// The handles of a book by title or name, and the other way around ([`numbered`]). Templates
/// have `tt:` or `et:` before their text or name.
pub struct Names {
    ids: BTreeMap<String, String>,
    names: BTreeMap<String, String>,
    /// The names of the tasks, in the order of the alphabet.
    pub tasks: Vec<String>,
}

impl Names {
    /// The names in `book`.
    pub fn of(book: &Book) -> Self {
        let tasks = book.tasks.iter();
        let tasks = numbered(
            tasks
                .map(|(id, task)| (task.created_at, id, task.title.clone()))
                .collect(),
        );
        let templates = book.task_templates.iter();
        let templates = numbered(
            templates
                .map(|(id, t)| (t.created_at, id, format!("tt:{}", t.text)))
                .collect(),
        );
        let plans = book.event_templates.iter();
        let plans = plans.map(|(id, plan)| (id, format!("et:{}", plan.name)));
        let tags = book.tags.iter().map(|(id, tag)| (id, tag.name.clone()));
        let views = book.views.iter().map(|(id, view)| (id, view.name.clone()));
        let events = book
            .events
            .iter()
            .map(|(id, event)| (id, event.name.clone()));
        let others = tags
            .chain(views)
            .chain(events)
            .chain(templates)
            .chain(plans);
        let names: BTreeMap<String, String> = tasks
            .iter()
            .cloned()
            .chain(others)
            .map(|(id, name)| (id.to_owned(), name))
            .collect();
        let ids: BTreeMap<_, _> = names
            .iter()
            .map(|(id, name)| (name.clone(), id.clone()))
            .collect();
        assert_eq!(ids.len(), names.len(), "the names must be different");
        let mut tasks: Vec<String> = tasks.into_iter().map(|(_, name)| name).collect();
        tasks.sort();
        Self { ids, names, tasks }
    }

    /// The handle of what is called `name`, or `name` itself.
    pub fn id(&self, name: &str) -> String {
        self.ids.get(name).cloned().unwrap_or(name.to_owned())
    }

    /// The name of the handle `id`.
    pub fn name(&self, id: &str) -> String {
        self.names.get(id).cloned().expect("a known handle")
    }

    /// The names of the handles `ids` as text, in the order of the alphabet.
    fn all(&self, ids: Vec<String>) -> String {
        let names: BTreeSet<String> = ids.iter().map(|id| self.name(id)).collect();
        assert_eq!(names.len(), ids.len());
        text(names)
    }

    /// `text` with every handle replaced by its name.
    pub fn readable(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        // A handle is 36 characters of ASCII.
        while let Some(char) = rest.chars().next() {
            let name = rest.get(..36).and_then(|id| self.names.get(id));
            let taken = match name {
                Some(name) => {
                    out.push_str(name);
                    36
                }
                None => {
                    out.push(char);
                    char.len_utf8()
                }
            };
            rest = &rest[taken..];
        }
        out
    }

    /// The view named like `tag:<name>`.
    pub fn view(&self, name: &str) -> View {
        match name.split_once(':') {
            Some((kind, name)) => View::parse(&format!("{kind}:{}", self.id(name))),
            None => View::parse(name),
        }
    }
}

/// The records of one kind as text, the handle and what it has.
fn records<R: Clone + Debug + Serialize + DeserializeOwned>(
    records: &Records<R>,
    what: &str,
) -> Vec<String> {
    let line = |(id, record): (&str, &R)| format!("{what} {id}: {record:?}");
    records.iter().map(line).collect()
}

/// Everything in a book, readable.
pub fn contents(book: &Book) -> Vec<String> {
    let mut all = records(&book.tasks, "task");
    all.extend(records(&book.tags, "tag"));
    all.extend(records(&book.views, "view"));
    all.extend(records(&book.events, "event"));
    all.extend(records(&book.task_templates, "task template"));
    all.extend(records(&book.event_templates, "event template"));
    all.extend(records(&book.deleted_tasks, "deleted"));
    all.extend(records(&book.notifications, "notification"));
    all.push(format!("{:?}", book.settings()));
    all
}

/// Checks that two books have the same contents, and shows only what differs.
pub fn assert_same(one: &Book, other: &Book, what: &str) {
    let (one, other) = (contents(one), contents(other));
    let only = |some: &[String], others: &[String]| -> Vec<String> {
        let others: BTreeSet<&String> = others.iter().collect();
        some.iter()
            .filter(|line| !others.contains(line))
            .cloned()
            .collect()
    };
    let (first, second) = (only(&one, &other), only(&other, &one));
    assert!(
        first.is_empty() && second.is_empty(),
        "{what}\nonly in the first: {first:#?}\nonly in the second: {second:#?}"
    );
}

/// Checks that no record names a task, tag or event that is gone, and that every record keeps
/// to the rules that each change has to keep. Only the picture of how a task of an action
/// looked at first may have old tags: that task was changed since, so it stays.
pub fn assert_valid(book: &Book) {
    assert_valid_within(book, 1);
}

/// [`assert_valid`] for a book whose limits are `factor` times as high: the sync doubles them.
pub fn assert_valid_within(book: &Book, factor: usize) {
    let has_task = |id: &String| assert!(book.tasks.get(id).is_some(), "a task that is gone");
    let has_tag = |id: &String| assert!(book.tags.get(id).is_some(), "a tag that is gone");
    let mut subtasks: BTreeMap<&String, usize> = BTreeMap::new();
    for (id, task) in book.tasks.iter() {
        task.tags.iter().for_each(has_tag);
        let unique: BTreeSet<_> = task.tags.iter().collect();
        assert_eq!(unique.len(), task.tags.len());
        assert!(task.tags.len() <= factor * 10, "too many tags: {task:?}");
        assert!(
            task.start.is_none() || task.due.is_none() || task.start <= task.due,
            "starts after it is due: {task:?}"
        );
        assert!(task.repeat.is_none() || task.due.is_some(), "{task:?}");
        assert!(task.remind_at.is_none() || task.due.is_some(), "{task:?}");
        if let Some(parent) = &task.parent {
            has_task(parent);
            assert_ne!(parent, id);
            assert_eq!(book.tasks.get(parent).unwrap().parent, None);
            assert_eq!(task.repeat, None);
            *subtasks.entry(parent).or_default() += 1;
        }
        for event in task.phases.keys() {
            assert!(book.events.get(event).is_some(), "an event that is gone");
        }
        if let Some(change) = &task.title_change {
            has_task(&change.undone_with);
        }
        if let Some(by) = &task.created_by {
            has_task(&by.undone_with);
        }
    }
    assert!(subtasks.values().all(|count| *count <= factor * 50));
    assert!(book.tasks.len() <= factor * 2000 && book.tags.len() <= factor * 100);
    assert!(book.views.len() <= factor * 20 && book.events.len() <= factor * 100);
    assert!(book.task_templates.len() <= factor * 100);
    assert!(book.event_templates.len() <= factor * 20);
    let mut keys = BTreeSet::new();
    for (_, tag) in book.tags.iter() {
        assert!(keys.insert(name_key(&tag.name)), "two tags {}", tag.name);
        for parent in ancestor_names(&tag.name) {
            let key = name_key(parent);
            assert!(book.tag_by_key(&key).is_some(), "a parent that is gone");
        }
    }
    let mut names = BTreeSet::new();
    for (_, event) in book.events.iter() {
        event.paused.iter().for_each(has_task);
        event.tags.iter().for_each(has_tag);
        assert!(event.start <= event.end && !event.tags.is_empty());
        assert!(names.insert(name_key(&event.name)), "{}", event.name);
    }
    for (_, view) in book.views.iter() {
        view.tags.iter().for_each(has_tag);
        assert!(names.insert(name_key(&view.name)), "{}", view.name);
    }
    let mut names = BTreeSet::new();
    for (_, template) in book.event_templates.iter() {
        template.paused.iter().for_each(has_task);
        template.tags.iter().for_each(has_tag);
        assert!(names.insert(name_key(&template.name)), "{}", template.name);
    }
    for (id, _) in book.notifications.iter() {
        has_task(&id.to_owned());
    }
}

/// Takes the tasks that don't repeat any more or are completed, of those `is_named`, from what
/// the events and event templates pause: a pause of them does nothing, so neither a backup
/// file nor an undo has it (`design/backup-format.md`).
pub fn forget_ended_pauses(book: &mut Book, is_named: impl Fn(&str) -> bool) {
    let ended = |task: &Task| task.active_repeat().is_none() || task.completed_at.is_some();
    let ended: BTreeSet<String> = book
        .tasks
        .iter()
        .filter(|(id, task)| ended(task) && is_named(id))
        .map(|(id, _)| id.to_owned())
        .collect();
    let events: Vec<String> = book.events.iter().map(|(id, _)| id.to_owned()).collect();
    for id in events {
        let event = book.events.get_mut(&id).unwrap();
        event.paused.retain(|task| !ended.contains(task));
    }
    let plans = book.event_templates.iter();
    let plans: Vec<String> = plans.map(|(id, _)| id.to_owned()).collect();
    for id in plans {
        let plan = book.event_templates.get_mut(&id).unwrap();
        plan.paused.retain(|task| !ended.contains(task));
    }
}

/// Counts every record as changed.
fn mark_changed<R: Clone + Serialize + DeserializeOwned>(records: &mut Records<R>) {
    let ids: Vec<String> = records.iter().map(|(id, _)| id.to_owned()).collect();
    for id in ids {
        records.get_mut(&id);
    }
}

/// The saved records, and what the owner did with them.
pub struct Steps {
    zone: Zone,
    /// The saved records.
    saved: Memory,
    /// The undo tokens of the deleted tasks.
    tokens: Vec<String>,
}

impl Steps {
    /// Nothing yet, for an owner in UTC.
    pub fn new() -> Self {
        Self::in_zone("UTC")
    }

    /// Nothing yet, for an owner in `zone`.
    pub fn in_zone(zone: &str) -> Self {
        let mut book = Book::empty();
        book.remember_zone(zone);
        Self::with(&book, zone)
    }

    /// The data of `book`, for an owner in `zone`.
    pub fn with(book: &Book, zone: &str) -> Self {
        let mut saved = Memory::default();
        book.save(&mut saved).unwrap();
        Self {
            zone: Zone::named(zone).unwrap(),
            saved,
            tokens: Vec::new(),
        }
    }

    /// The book as saved.
    pub fn book(&self) -> Book {
        Book::load(&self.saved).unwrap()
    }

    /// The task called `name` in the book.
    pub fn task(&self, name: &str) -> Task {
        let book = self.book();
        let task = book.tasks.get(&Names::of(&book).id(name));
        task.unwrap_or_else(|| panic!("no task {name}")).clone()
    }

    /// Changes the book by hand.
    pub fn edit(&mut self, work: impl FnOnce(&mut Book)) {
        let mut book = self.book();
        work(&mut book);
        book.save(&mut self.saved).unwrap();
    }

    /// The number of deletes so far.
    pub fn deletes(&self) -> usize {
        self.tokens.len()
    }

    /// The moment `now` (seconds) for the owner.
    fn moment(&self, now: i64) -> Moment<'_> {
        moment(now, &self.zone)
    }

    /// Runs `change` at `now` (seconds) and returns the answer: a readable text, or the error
    /// code. Only without an error it is saved, as in the app.
    pub fn run(&mut self, change: &Change, now: i64) -> Result<String, &'static str> {
        let unknown = "00000000-0000-4000-8000-000000000000";
        let token = match change {
            Change::Undo(number) => self.tokens.get(*number).map(String::as_str),
            _ => None,
        };
        let mut book = self.book();
        let names = Names::of(&book);
        let token = token.unwrap_or(unknown);
        let answer = with_book(&mut book, &names, change, token, self.moment(now));
        let answer = answer.map_err(|e| e.code())?;
        book.save(&mut self.saved).unwrap();
        assert_same(&book, &self.book(), &format!("saved after {change:?}"));
        assert_valid(&book);
        if matches!(change, Change::Delete(_)) {
            self.tokens.push(answer);
            return Ok(String::new());
        }
        Ok(Names::of(&book).readable(&answer))
    }

    /// [`Steps::run`] for a change that must succeed.
    pub fn done(&mut self, change: Change, now: i64) -> String {
        let answer = self.run(&change, now);
        answer.unwrap_or_else(|code| panic!("{code}: {change:?}"))
    }

    /// A copy, to try something that isn't part of the steps.
    pub fn copy(&self) -> Self {
        let mut book = self.book();
        // Only what was changed is saved.
        book.set_settings(book.settings());
        mark_changed(&mut book.tasks);
        mark_changed(&mut book.tags);
        mark_changed(&mut book.views);
        mark_changed(&mut book.events);
        mark_changed(&mut book.task_templates);
        mark_changed(&mut book.event_templates);
        mark_changed(&mut book.deleted_tasks);
        mark_changed(&mut book.notifications);
        let copy = Self::with(&book, self.zone.name());
        assert_same(&copy.book(), &self.book(), "a copy");
        Self {
            tokens: self.tokens.clone(),
            ..copy
        }
    }

    /// The titles in the list for `view`: the rows, each followed by its subtasks. Checks that
    /// no task is in it twice, and that a list has at most 500.
    pub fn list(&self, view: &str, now: i64) -> Vec<String> {
        let book = self.book();
        let list = book.list(&Names::of(&book).view(view), self.moment(now));
        for rows in [&list.active, &list.completed] {
            let all = rows
                .iter()
                .flat_map(|row| [row].into_iter().chain(&row.subtasks));
            let ids: Vec<&str> = all.map(|row| row.id.as_str()).collect();
            let unique: BTreeSet<&&str> = ids.iter().collect();
            assert!(unique.len() == ids.len() && ids.len() <= 500, "{view}");
        }
        let rows = list.active.into_iter();
        rows.flat_map(|row| {
            let subtasks = row.subtasks.into_iter().map(|task| task.title);
            [row.title].into_iter().chain(subtasks).collect::<Vec<_>>()
        })
        .collect()
    }

    /// The backup file, made at `now`.
    pub fn export(&self, now: i64) -> Vec<u8> {
        backup::book::export(&self.book(), self.moment(now))
            .unwrap()
            .json
    }

    /// Restores a checked file at `now`. Returns the numbers of tasks, tags, views and events
    /// before and after.
    pub fn restore(&mut self, checked: &Checked, now: i64) -> ([usize; 4], [usize; 4]) {
        let moment = moment(now, &self.zone);
        let restored = backup::book::restore(&mut self.saved, checked, moment);
        let (before, after) = restored.unwrap();
        assert_valid(&self.book());
        (
            [before.tasks, before.tags, before.views, before.events],
            [after.tasks, after.tags, after.views, after.events],
        )
    }

    /// Checks that the backup file gives the same data when it is restored, apart from what is
    /// not in a file, and then makes exactly that file again.
    pub fn check_restore(&mut self, now: i64) {
        let file = self.export(now);
        let parsed = backup::format::parse(&file).unwrap();
        let checked = backup::check::check(&parsed, now);
        let mut before = self.book();
        self.restore(&checked.unwrap_or_else(|e| panic!("{e:?}")), now);
        let ids = |ids: Vec<&str>| ids.into_iter().map(str::to_owned).collect::<Vec<_>>();
        for id in ids(before.tasks.iter().map(|(id, _)| id).collect()) {
            let restored = self.book();
            let restored = restored.tasks.get(&id).unwrap();
            let task = before.tasks.get_mut(&id).unwrap();
            // A file has no running timers and nothing of the check that can be undone. Which
            // reminders are still to come is decided anew.
            *task = Task {
                reminded_for: restored.reminded_for,
                created_by: None,
                title_change: None,
                ..task.at_rest()
            };
        }
        for id in ids(before.deleted_tasks.iter().map(|(id, _)| id).collect()) {
            before.deleted_tasks.remove(&id);
        }
        for id in ids(before.notifications.iter().map(|(id, _)| id).collect()) {
            before.notifications.remove(&id);
        }
        forget_ended_pauses(&mut before, |_| true);
        // No old completed task is removed for a day; a longer wait stays.
        let mut settings = before.settings();
        settings.cleanup_after = settings
            .cleanup_after
            .max(Some(now * clock::SECOND + clock::DAY));
        before.set_settings(settings);
        assert_same(&before, &self.book(), "after a restore");
        let text = |json: &[u8]| String::from_utf8(json.to_owned()).unwrap();
        assert_eq!(text(&self.export(now)), text(&file));
    }

    /// Opens every task and dialog, and checks what they show with the records.
    pub fn check_dialogs(&self, now: i64) {
        let book = self.book();
        for (id, task) in book.tasks.iter() {
            let shown = book.get_detail(id).unwrap();
            assert_eq!(shown.title, task.title);
            assert_eq!(shown.tags.len(), task.tags.len());
            let subtasks = book.tasks.iter();
            let subtasks = subtasks.filter(|(_, other)| other.parent.as_deref() == Some(id));
            assert_eq!(shown.subtasks.len(), subtasks.count());
        }
        for (id, view) in book.views.iter() {
            let shown = book.get_view(id).unwrap();
            assert_eq!(
                (shown.name, shown.tags.len()),
                (view.name.clone(), view.tags.len())
            );
        }
        for (id, event) in book.events.iter() {
            let shown = book.get_event(id).unwrap();
            assert_eq!(
                (shown.name, shown.tags.len()),
                (event.name.clone(), event.tags.len())
            );
        }
        for (id, tag) in book.tags.iter() {
            let family = |id: &String| {
                let name = name_key(&book.tags.get(id).unwrap().name);
                let own = name_key(&tag.name);
                name == own || name.starts_with(&format!("{own}/"))
            };
            let tasks = book.tasks.iter();
            let tasks = tasks.filter(|(_, task)| task.tags.iter().any(family));
            assert_eq!(book.tag_usage(id).unwrap().tasks as usize, tasks.count());
        }
        let templates = book.templates();
        assert_eq!(templates.tasks.len(), book.task_templates.len());
        assert_eq!(templates.events.len(), book.event_templates.len());
        let today = self.moment(now).today();
        for old in book.old_event_links(today) {
            assert!(book.events.get(&old.id).unwrap().end < today);
        }
    }
}

/// An answer as text.
fn text(answer: impl std::fmt::Debug) -> String {
    format!("{answer:?}")
}

/// The change on the book; the answer has handles.
fn with_book(
    book: &mut Book,
    names: &Names,
    change: &Change,
    token: &str,
    now: Moment<'_>,
) -> Result<String, TaskError> {
    let id = |name: &str| names.id(name);
    let at = now.at;
    Ok(match change {
        Change::Create(new) => with_new_task!(names, new, |task, in_event| {
            book.create_task_in_event(&task, &in_event, at)?
        }),
        Change::AddTag(task, tag) => text(book.add_task_tag(&id(task), tag, at)?),
        Change::RemoveTag(task, tag) => text(book.remove_task_tag(&id(task), &id(tag))?),
        Change::Subtask(parent, title) => text(book.create_subtask(&id(parent), title, at)?),
        Change::SetParent(task, parent) => text(book.set_parent(&id(task), &id(parent))?),
        Change::Move(task, other, newer) => {
            text(book.move_task(&id(task), &id(other), *newer, at)?)
        }
        Change::Pin(view, pinned) => text(book.set_pinned(&names.view(view), *pinned, at)?),
        Change::Check(task, due, subtasks) => {
            text(book.check_task(&id(task), due, *subtasks, now)?)
        }
        Change::Uncheck(task) => text(book.uncheck_task(&id(task), now)?),
        Change::Title(task, title) => text(book.update_title(&id(task), title, at)?),
        Change::Description(task, value) => text(book.update_description(&id(task), value)?),
        Change::Dates(task, new) => {
            text(book.update_dates(&id(task), &new.due, &new.start, &new.recur(), new.remind)?)
        }
        Change::Actions(task, trigger, raw) => text(book.save_actions(&id(task), trigger, raw)?),
        Change::Phase(task, event, phase) => text(book.set_phase(&id(task), &id(event), phase)?),
        Change::Delay(task, to) => book.delay_task(&id(task), to, now)?,
        Change::StartTimer(task, minutes) => text(book.start_timer(&id(task), minutes, at)?),
        Change::StopTimer(task) => text(book.stop_timer(&id(task))?),
        Change::EndTimers => book.end_timers(now)?.to_string(),
        Change::Delete(task) => book.delete_task(&id(task), at)?,
        Change::Undo(_) => text(book.undo_delete_task(token, now)?),
        Change::Purge => book.purge_deleted(at).to_string(),
        Change::Keep(keep) => text(book.set_keep_completed(keep, at)?),
        Change::RemoveOld => book.remove_old_completed(at).to_string(),
        Change::CreateView(view) => text(view.with(names, |form| book.create_view(&form, at))?),
        Change::UpdateView(view, new) => {
            text(new.with(names, |form| book.update_view(&id(view), &form))?)
        }
        Change::DeleteView(view) => text(book.delete_view(&id(view))?),
        Change::CreateEvent(event, template) => {
            let create = |form: EventForm<'_>| book.create_event(&form, &id(template), now);
            text(event.with(names, create)?)
        }
        Change::UpdateEvent(event, new) => {
            text(new.with(names, |form| book.update_event(&id(event), &form, now))?)
        }
        Change::DeleteEvent(event) => text(book.delete_event(&id(event), now)?),
        Change::DeleteOldEvents(events) => {
            let events: Vec<String> = events.iter().map(|event| id(event)).collect();
            text(book.delete_old_events(&events.join(" "), now)?)
        }
        Change::SaveTaskTemplate(template, new) => {
            text(book.save_task_template(&id(template), &new.form(), at)?)
        }
        Change::SaveEventTemplate(template, new) => {
            let save =
                |form: EventTemplateForm<'_>| book.save_event_template(&id(template), &form, at);
            text(new.with(names, save)?)
        }
        Change::DeleteTemplate(template) => text(book.delete_template(&id(template))?),
        Change::UseTemplate(template) => book.create_task_from_template(&id(template), now)?,
        Change::SaveTask(task) => text(book.save_task_as_template(&id(task), now)?),
        Change::SaveEvent(event) => text(book.save_event_as_template(&id(event), at)?),
        Change::RenameTag(tag, new) => text(book.rename_tag(&id(tag), new)?),
        Change::DeleteTag(tag, confirmed) => {
            let confirmed: Vec<String> = confirmed.iter().map(|name| id(name)).collect();
            names.all(book.delete_tag(&id(tag), &confirmed.join(" "), now)?)
        }
        Change::Remind => {
            let taken = book.take_due_reminders(now);
            let (old, new): (Vec<_>, Vec<_>) = taken.iter().partition(|fired| fired.is_stale);
            let payload = |fired: &&Fired| {
                let title = book.title_if_still_due(fired).expect("still due");
                let title = format!("Due: {title}");
                serde_json::json!({"title": title, "time": fired.time.to_string()}).to_string()
            };
            let payloads: Vec<String> = new.iter().map(payload).collect();
            format!("{payloads:?}, too old: {}", old.len())
        }
        Change::Notify => {
            let taken = book.take_notifications(at);
            let (old, new): (Vec<_>, Vec<_>) = taken.into_iter().partition(|(_, stale)| *stale);
            let payload = |(sent, _): (Notification, bool)| {
                serde_json::json!({"title": sent.title, "body": sent.body}).to_string()
            };
            let payloads: Vec<String> = new.into_iter().map(payload).collect();
            format!("{payloads:?}, too old: {}", old.len())
        }
    })
}
