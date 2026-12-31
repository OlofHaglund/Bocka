//! The home page's lists (TK002, VL001, TA002, VL002, EV001, `design/views.md`): the active
//! tasks of a view, those completed today, the pane, and what the create form is prefilled
//! with.

use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashMap, HashSet},
};

use super::{
    super::{
        api::{EventLink, PhaseDates, Prefill, TaskList, TaskView, ViewLink},
        custom_views::{MatchMode, WindowBasis},
        phases::Phase,
        recurrence::{RecurSpec, add_days},
        validation::{CalDate, DATE_MAX, DATE_MIN},
        views::View,
    },
    Book, Moment,
    pins::event_link,
    records::{CustomView, Event, Repeat, Task},
};

/// Most rows a list shows, subtasks included.
const MAX_ROWS: usize = 500;

/// A task as a list looks at it. A repeating task checked today is in the completed list with
/// the dates it had before the check.
struct Candidate<'a> {
    /// The handle.
    id: &'a str,
    /// The task.
    task: &'a Task,
    /// The due date to look at and show.
    due: Option<CalDate>,
    /// The start date to look at and show.
    start: Option<CalDate>,
    /// What the list is sorted by, the latest first.
    at: i64,
}

/// What a view shows, with everything that is the same for all tasks worked out once.
enum Filter<'a> {
    /// Due today or earlier.
    Today,
    /// Due tomorrow.
    Tomorrow,
    /// Everything.
    All,
    /// With one of these tags.
    Tagged(BTreeSet<String>),
    /// Matching a custom view, with each of its tags as a set with the sub tags.
    Custom(&'a CustomView, Vec<BTreeSet<String>>),
    /// In an event: with one of these tags.
    Event(&'a str, &'a Event, BTreeSet<String>),
}

/// True when the task has one of `tags`.
fn has_tag(task: &Task, tags: &BTreeSet<String>) -> bool {
    task.tags.iter().any(|tag| tags.contains(tag))
}

impl Filter<'_> {
    /// Whether the view shows a task, active or completed.
    fn shows(&self, row: &Candidate<'_>, today: CalDate) -> bool {
        match self {
            Self::Today => row.due.is_some_and(|due| due <= today),
            Self::Tomorrow => row.due.is_some() && row.due == add_days(today, 1),
            Self::All => true,
            Self::Tagged(tags) | Self::Event(_, _, tags) => has_tag(row.task, tags),
            Self::Custom(view, tags) => custom_shows(view, tags, row, today),
        }
    }

    /// The further conditions for an active task: in the default views it must have started,
    /// and in an event a repeating task leaves when its next date is after its phase (EV006).
    fn shows_active(&self, row: &Candidate<'_>, today: CalDate) -> bool {
        let started_by = |day: Option<CalDate>| match (row.start, day) {
            (Some(start), Some(day)) => start <= day,
            _ => true,
        };
        match self {
            Self::Today => started_by(Some(today)),
            Self::Tomorrow => started_by(add_days(today, 1)),
            Self::Event(id, event, _) => !has_left_phase(row.task, id, event),
            Self::All | Self::Tagged(_) | Self::Custom(..) => true,
        }
    }
}

/// Whether a custom view shows a task: with `all` every condition it has must hold, with
/// `any` at least one. A task without the date a condition looks at doesn't match it.
fn custom_shows(
    view: &CustomView,
    tags: &[BTreeSet<String>],
    row: &Candidate<'_>,
    today: CalDate,
) -> bool {
    let mut conditions: Vec<bool> = tags.iter().map(|tag| has_tag(row.task, tag)).collect();
    if view.start.is_set() {
        conditions.push(view.start.contains(row.start));
    }
    if view.due.is_set() {
        conditions.push(view.due.contains(row.due));
    }
    if let Some((basis, days)) = view.window {
        let day = match basis {
            WindowBasis::Due => row.due,
            WindowBasis::Start => row.start,
        };
        let last = add_days(today, days.into());
        conditions.push(day.is_some_and(|day| day >= today && Some(day) <= last));
    }
    match view.mode {
        MatchMode::All => conditions.iter().all(|holds| *holds),
        MatchMode::Any => conditions.iter().any(|holds| *holds),
    }
}

/// True for a repeating task that was checked after the event was created and is next due
/// after the end of its phase in it (EV006).
fn has_left_phase(task: &Task, id: &str, event: &Event) -> bool {
    let checked = task
        .last_completed_at
        .is_some_and(|at| at > event.created_at);
    if task.active_repeat().is_none() || !checked {
        return false;
    }
    let last = match task.phases.get(id).copied().unwrap_or_default() {
        Phase::Before => add_days(event.start, -1),
        Phase::StartDay => Some(event.start),
        Phase::During => Some(event.end),
        Phase::After => None,
    };
    matches!((task.due, last), (Some(due), Some(last)) if due > last)
}

/// The rows of a list with the subtasks under their parents (TK009): a subtask whose parent
/// is in the list too is only shown there, and one without its parent names it. At most
/// [`MAX_ROWS`], subtasks included.
fn arrange(
    book: &Book,
    rows: Vec<TaskView>,
    children: &HashMap<&str, Vec<(&str, &Task)>>,
    show: impl Fn(&str, &Task) -> Option<TaskView>,
) -> Vec<TaskView> {
    let shown: HashSet<String> = rows.iter().map(|row| row.id.clone()).collect();
    let mut left = MAX_ROWS;
    let mut out = Vec::new();
    for mut row in rows {
        let task = book.tasks.get(&row.id);
        let parent = task.and_then(|task| task.parent.as_deref());
        if parent.is_some_and(|parent| shown.contains(parent)) {
            continue;
        }
        if left == 0 {
            break;
        }
        left -= 1;
        row.parent = parent.and_then(|parent| book.task_ref(parent));
        if let Some(subtasks) = children.get(row.id.as_str()) {
            let done = subtasks.iter().filter(|(_, t)| t.completed_at.is_some());
            row.subtasks_done = done.count() as u32;
            row.subtasks_total = subtasks.len() as u32;
            let visible = subtasks.iter().filter_map(|(id, task)| show(id, task));
            row.subtasks = visible.take(left).collect();
            left -= row.subtasks.len();
        }
        out.push(row);
    }
    out
}

impl Book {
    /// Everything the home page shows for `view`. A tag, custom view or event that doesn't
    /// exist shows Today.
    pub fn list(&self, view: &View, now: Moment<'_>) -> TaskList {
        let today = now.today();
        let (view, filter) = match self.filter(view) {
            Some(filter) => (view.clone(), filter),
            None => {
                leptos::logging::warn!("unknown view handle");
                (View::Today, Filter::Today)
            }
        };
        let mut children: HashMap<&str, Vec<(&str, &Task)>> = HashMap::new();
        for (id, task) in self.tasks.iter() {
            if let Some(parent) = &task.parent {
                children.entry(parent).or_default().push((id, task));
            }
        }
        for subtasks in children.values_mut() {
            subtasks.sort_by_key(|(id, task)| (task.order(), Reverse(*id)));
        }
        let mut active = arrange(
            self,
            self.active_rows(&filter, today),
            &children,
            |id, task| {
                let is_active = task.completed_at.is_none();
                is_active.then(|| self.row(id, task, task.due, task.start, true))
            },
        );
        let completed = arrange(
            self,
            self.completed_rows(&filter, now),
            &children,
            |id, task| {
                let is_today = task.completed_at.is_some_and(|at| now.is_today(at));
                is_today.then(|| self.row(id, task, task.due, task.start, false))
            },
        );
        if let Filter::Event(event, ..) = &filter {
            for row in &mut active {
                let phases = self.tasks.get(&row.id).map(|task| &task.phases);
                let phase = phases.and_then(|phases| phases.get(*event)).copied();
                row.phase = Some(phase.unwrap_or_default().as_str().to_owned());
            }
        }
        let (event, shown_event) = match &filter {
            Filter::Event(id, event, _) => (Some(event_link(id, event)), Some(*id)),
            _ => (None, None),
        };
        let (sub_tags, parent_tag) = match &view {
            View::Tag(tag) => (self.sub_tags(tag), self.parent_tag(tag)),
            _ => (Vec::new(), None),
        };
        TaskList {
            today: today.to_string(),
            view: view.to_value(),
            active,
            completed,
            pinned: self.pinned(),
            views: self.view_links(),
            events: self.pane_events(shown_event, today),
            event,
            tags: self.main_tags(),
            prefill: self.prefill(&view, &filter),
            sub_tags,
            parent_tag,
        }
    }

    /// What `view` shows; `None` when its handle names nothing.
    fn filter<'a>(&'a self, view: &'a View) -> Option<Filter<'a>> {
        Some(match view {
            View::Today => Filter::Today,
            View::Tomorrow => Filter::Tomorrow,
            View::All => Filter::All,
            View::Tag(id) => {
                self.tags.get(id)?;
                Filter::Tagged(self.with_sub_tags(std::slice::from_ref(id)))
            }
            View::Custom(id) => {
                let view = self.views.get(id)?;
                let tags = view.tags.iter().map(std::slice::from_ref);
                Filter::Custom(view, tags.map(|tag| self.with_sub_tags(tag)).collect())
            }
            View::Event(id) => {
                let event = self.events.get(id)?;
                Filter::Event(id, event, self.with_sub_tags(&event.tags))
            }
        })
    }

    /// The active tasks of a view, the newest first, or as the owner ordered them (TK017).
    fn active_rows(&self, filter: &Filter<'_>, today: CalDate) -> Vec<TaskView> {
        let mut rows: Vec<Candidate<'_>> = self
            .tasks
            .iter()
            .filter(|(_, task)| task.completed_at.is_none())
            .map(|(id, task)| Candidate {
                id,
                task,
                due: task.due,
                start: task.start,
                at: task.order(),
            })
            .filter(|row| filter.shows(row, today) && filter.shows_active(row, today))
            .collect();
        rows.sort_by_key(|row| Reverse(row.at));
        rows.truncate(MAX_ROWS);
        rows.iter()
            .map(|row| self.row(row.id, row.task, row.due, row.start, true))
            .collect()
    }

    /// The tasks of a view that were completed today, the latest first; also repeating tasks
    /// checked today.
    fn completed_rows(&self, filter: &Filter<'_>, now: Moment<'_>) -> Vec<TaskView> {
        let today = now.today();
        let mut rows: Vec<Candidate<'_>> = self
            .tasks
            .iter()
            .filter_map(|(id, task)| {
                let (due, start, at) = match (&task.completed_at, &task.repeat) {
                    (Some(at), _) => (task.due, task.start, *at),
                    (None, Some(repeat)) => (
                        repeat.previous_due,
                        repeat.previous_start,
                        task.last_completed_at?,
                    ),
                    (None, None) => return None,
                };
                Some(Candidate {
                    id,
                    task,
                    due,
                    start,
                    at,
                })
            })
            .filter(|row| now.is_today(row.at) && filter.shows(row, today))
            .collect();
        // Those completed together (a parent with its subtasks): the newest first.
        rows.sort_by_key(|row| Reverse((row.at, row.task.created_at)));
        rows.truncate(MAX_ROWS);
        rows.iter()
            .map(|row| self.row(row.id, row.task, row.due, row.start, false))
            .collect()
    }

    /// A row of a list, without what [`arrange`] adds.
    fn row(
        &self,
        id: &str,
        task: &Task,
        due: Option<CalDate>,
        start: Option<CalDate>,
        with_reminder: bool,
    ) -> TaskView {
        let spec = |repeat: &Repeat| RecurSpec::new(repeat.rule, repeat.until);
        TaskView {
            id: id.to_owned(),
            title: task.title.clone(),
            due_date: due.map(|day| day.to_string()),
            start_date: start.map(|day| day.to_string()),
            remind_at: task
                .remind_at
                .filter(|_| with_reminder)
                .map(|at| at.to_string()),
            tags: self.tag_views(task.tags.iter().map(String::as_str)),
            recurrence: task.active_repeat().map(spec),
            phase: None,
            parent: None,
            subtasks: Vec::new(),
            subtasks_done: 0,
            subtasks_total: 0,
        }
    }

    /// The custom views, oldest first (pane).
    fn view_links(&self) -> Vec<ViewLink> {
        let mut views: Vec<_> = self.views.iter().collect();
        views.sort_by_key(|(_, view)| view.created_at);
        let link = |(id, view): (&str, &CustomView)| ViewLink {
            id: id.to_owned(),
            name: view.name.clone(),
        };
        views.into_iter().map(link).collect()
    }

    /// The events, oldest first (pane). Old ones with nothing left to do are left out
    /// (EV004), except the one that is `shown`.
    fn pane_events(&self, shown: Option<&str>, today: CalDate) -> Vec<EventLink> {
        let hidden = self.old_events(today);
        let mut events: Vec<_> = self
            .events
            .iter()
            .filter(|(id, _)| shown == Some(*id) || !hidden.contains(*id))
            .collect();
        events.sort_by_key(|(_, event)| event.created_at);
        let link = |(id, event): (&str, &Event)| event_link(id, event);
        events.into_iter().map(link).collect()
    }

    /// The handles of the old events: over, not pinned, and without an open task. A repeating
    /// task is not open, nor is one that is also part of an event that is not over.
    pub fn old_events(&self, today: CalDate) -> BTreeSet<String> {
        let events: Vec<(&str, &Event, BTreeSet<String>)> = self
            .events
            .iter()
            .map(|(id, event)| (id, event, self.with_sub_tags(&event.tags)))
            .collect();
        let is_over = |event: &Event| event.end < today;
        let open: Vec<&Task> = self
            .tasks
            .iter()
            .map(|(_, task)| task)
            .filter(|task| task.completed_at.is_none() && task.active_repeat().is_none())
            .filter(|task| {
                let mut events = events.iter();
                !events.any(|(_, event, tags)| !is_over(event) && has_tag(task, tags))
            })
            .collect();
        events
            .iter()
            .filter(|(_, event, _)| is_over(event) && event.pinned_at.is_none())
            .filter(|(_, _, tags)| !open.iter().any(|task| has_tag(task, tags)))
            .map(|(id, ..)| (*id).to_owned())
            .collect()
    }

    /// What the create form is prefilled with in a view.
    fn prefill(&self, view: &View, filter: &Filter<'_>) -> Prefill {
        let text = |day: Option<CalDate>| day.map(|day| day.to_string());
        let tags = |ids: &[String]| self.tag_views(ids.iter().map(String::as_str));
        match (view, filter) {
            (View::Tag(tag), _) => Prefill {
                tags: tags(std::slice::from_ref(tag)),
                ..Prefill::default()
            },
            (_, Filter::Custom(view, _)) if view.mode == MatchMode::All => Prefill {
                tags: tags(&view.tags),
                due_date: text(view.due.single_day()),
                start_date: text(view.start.single_day()),
                ..Prefill::default()
            },
            (_, Filter::Event(id, event, _)) => {
                let before = add_days(event.start, -1).filter(|day| *day >= DATE_MIN);
                let after = add_days(event.end, 1).filter(|day| *day <= DATE_MAX);
                Prefill {
                    tags: tags(&event.tags),
                    due_date: text(before),
                    start_date: None,
                    event: Some((*id).to_owned()),
                    phase_dates: Some(PhaseDates {
                        before: text(before),
                        start_day: text(Some(event.start)),
                        during: text(Some(event.start)),
                        after: text(after),
                    }),
                }
            }
            _ => Prefill::default(),
        }
    }
}
