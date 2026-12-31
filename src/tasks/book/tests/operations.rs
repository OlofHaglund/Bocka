//! Long random sequences of changes ([`super::pair`]), and the limits and rules for new
//! records and connections.

use std::collections::BTreeMap;

use super::{
    super::{
        super::{custom_views::DateRange, recurrence::add_days, validation::CalDate},
        Book, new_handle,
        records::{Tag, Task},
        zone::Zone,
    },
    Moment, NOW,
    forms::{EventValues, PlanValues, TemplateValues, ViewValues},
    moment,
    pair::{Change, Names, New, Steps, assert_same, assert_valid, forget_ended_pauses},
    world::{Random, TAG_NAMES, When, fill},
};
use crate::clock::SECOND;

/// A sorted copy of the names, so that a choice is the same for the same seed: the handles of
/// new records are not.
fn sorted<'a>(names: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut names: Vec<String> = names.cloned().collect();
    names.sort();
    names
}

/// Makes the random changes of one sequence.
pub struct Changes<'a> {
    random: &'a mut Random,
    book: Book,
    names: Names,
    tags: Vec<String>,
    events: Vec<String>,
    views: Vec<String>,
    /// The task templates, as in [`Names`].
    templates: Vec<String>,
    /// The event templates, as in [`Names`].
    plans: Vec<String>,
    today: CalDate,
    /// The number of this change, for texts that no other has.
    number: usize,
    /// The number of deletes so far.
    deletes: usize,
    /// The latest change was a delete.
    was_delete: bool,
}

impl<'a> Changes<'a> {
    /// The next change of `book` at `now`. `number` is that of the change, `deletes` how many
    /// deletes there were, and `was_delete` whether the latest change was one.
    pub fn new(
        random: &'a mut Random,
        book: Book,
        now: Moment<'_>,
        number: usize,
        (deletes, was_delete): (usize, bool),
    ) -> Self {
        let names = Names::of(&book);
        let named = |ids: Vec<&str>| {
            let names: Vec<String> = ids.iter().map(|id| names.name(id)).collect();
            sorted(names.iter())
        };
        Self {
            tags: sorted(book.tags.iter().map(|(_, tag)| &tag.name)),
            events: sorted(book.events.iter().map(|(_, event)| &event.name)),
            views: sorted(book.views.iter().map(|(_, view)| &view.name)),
            templates: named(book.task_templates.iter().map(|(id, _)| id).collect()),
            plans: named(book.event_templates.iter().map(|(id, _)| id).collect()),
            names,
            today: now.today(),
            book,
            number,
            deletes,
            was_delete,
            random,
        }
    }

    /// The task called `name`.
    fn task(&self, name: &str) -> Option<&Task> {
        self.book.tasks.get(&self.names.id(name))
    }

    /// One of `names`, or sometimes, and when there are none, a handle that nothing has.
    fn any_of(&mut self, names: &[String]) -> String {
        match names.is_empty() || self.random.chance(3) {
            true => self.random.handle(),
            false => self.random.pick(names).clone(),
        }
    }

    /// A random task, or sometimes, and when there are none, a handle that no task has.
    fn any_task(&mut self) -> String {
        match self.random.chance(3) || self.names.tasks.is_empty() {
            true => self.random.handle(),
            false => self.random.pick(&self.names.tasks).clone(),
        }
    }

    /// A random task that `is_wanted`, mostly; any task if there is none.
    fn task_that(&mut self, is_wanted: impl Fn(&Book, &str, &Task) -> bool) -> String {
        let wanted: Vec<String> = self
            .names
            .tasks
            .iter()
            .filter(|name| {
                let task = self.task(name);
                task.is_some_and(|task| is_wanted(&self.book, &self.names.id(name), task))
            })
            .cloned()
            .collect();
        match wanted.is_empty() || self.random.chance(15) {
            true => self.any_task(),
            false => self.random.pick(&wanted).clone(),
        }
    }

    /// A tag as typed: a known name in some spelling, or a new one, or a wrong one.
    fn typed_tag(&mut self) -> String {
        let name = self.random.pick(&TAG_NAMES).to_string();
        match self.random.between(0, 9) {
            0..=5 => name,
            6 => name.to_uppercase(),
            7 => format!("new{}/Sub", self.random.between(0, 30)),
            8 => format!("new{}", self.random.between(0, 30)),
            _ => {
                let wrong = ["", "a//b", "a/b/c/d", "a b", &"x".repeat(31)];
                self.random.pick(&wrong).to_string()
            }
        }
    }

    /// A title that no other task has, with some tags, or sometimes a wrong one.
    fn title(&mut self, word: &str) -> String {
        if self.random.chance(4) {
            return self.random.pick(&["", "#a #b"]).to_string();
        }
        let mut title = format!("{word} {}", self.number);
        for _ in 0..self.random.between(-1, 2) {
            title += &format!(" #{}", self.typed_tag());
        }
        title
    }

    /// The day some days from today.
    fn day(&mut self, from: i64, to: i64) -> String {
        let days = self.random.between(from, to);
        add_days(self.today, days).map_or(String::new(), |day| day.to_string())
    }

    /// Dates, a repeat rule and a reminder, sometimes ones that don't fit.
    fn dates(&mut self) -> New {
        let due = match self.random.between(0, 19) {
            0..=5 => String::new(),
            6 => self.random.pick(&["2026-02-30", "2101-01-01"]).to_string(),
            7 => "2100-12-31".to_owned(),
            _ => self.day(-2, 3),
        };
        let start = match self.random.chance(30) {
            true => self.day(-3, 1),
            false => String::new(),
        };
        let (recur, n, unit, weekday) = *self.random.pick(&[
            ("", "", "", ""),
            ("", "", "", ""),
            ("weekly", "", "", "15"),
            ("monthly_last", "", "", ""),
            ("interval", "1", "day", ""),
            ("interval", "2", "week", ""),
            ("after_done", "3", "day", ""),
        ]);
        let until = match self.random.chance(25) {
            true => self.day(0, 9),
            false => String::new(),
        };
        New {
            due,
            start,
            recur,
            n,
            unit,
            weekday,
            until,
            remind: self
                .random
                .pick(&["", "", "00:05", "08:30", "23:55", "08:31"]),
            ..New::default()
        }
    }

    /// Actions as the browser sends them, sometimes refused ones.
    fn actions(&mut self) -> String {
        if self.random.chance(6) {
            let too_many = ["notify\t\t"; 11].join("\n");
            let wrong = [
                "delete\t\tx",
                "create_task\t366\tx",
                "change_title\t\tx #a",
                "notify\t\tx",
                "create_task",
                &too_many,
            ];
            return self.random.pick(&wrong).to_string();
        }
        let count = self.random.between(0, 3);
        let action = |line| match self.random.between(0, 5) {
            0..=2 => {
                let days = *self.random.pick(&["", "0", "3", "365"]);
                let text = format!("act {}.{line}", self.number);
                let tag = match self.random.between(0, 3) {
                    0 => format!(" #{}", self.random.pick(&TAG_NAMES)),
                    1 => format!(" #act{}/x", self.random.between(0, 9)),
                    _ => String::new(),
                };
                format!("create_task\t{days}\t{text}{tag}")
            }
            3..=4 => format!("change_title\t\tturned {}.{line}", self.number),
            _ => "notify\t\t".to_owned(),
        };
        (0..count).map(action).collect::<Vec<_>>().join("\n")
    }

    /// Checks a task: mostly an open one with the due date it has.
    fn check(&mut self) -> Change {
        let kind = self.random.between(0, 9);
        let task = self.task_that(|book, id, task| match kind {
            0..=4 => task.active_repeat().is_some() && task.completed_at.is_none(),
            5..=7 => !task.actions.is_empty() || !book.subtasks_of(id).is_empty(),
            _ => task.completed_at.is_none(),
        });
        let due = self.task(&task).and_then(|task| task.due);
        let due = due.map_or(String::new(), |day| day.to_string());
        let shown = match self.random.between(0, 19) {
            0 => String::new(),
            1 => self.day(-1, 1),
            _ => due,
        };
        Change::Check(task, shown, self.random.chance(80))
    }

    /// A change of the tags, connections and pins, or a new task.
    fn of_records(&mut self) -> Change {
        match self.random.between(0, 11) {
            0..=2 => {
                let most = *self.random.pick(&[1, 1, 3, 11]);
                let new = New {
                    title: self.title("made"),
                    tags: self.random.some(&self.tags, most),
                    event: self.any_of(&self.events.clone()),
                    phase: self.random.pick(&[
                        "",
                        "before",
                        "start_day",
                        "during",
                        "after",
                        "never",
                    ]),
                    ..self.dates()
                };
                Change::Create(Box::new(new))
            }
            3..=4 => Change::AddTag(self.any_task(), self.typed_tag()),
            5..=6 => {
                // Mostly a tag the task has, so that tags become unused.
                let task = self.any_task();
                let on_task = self.book.tags_of_task(&self.names.id(&task));
                let tag = match on_task.is_empty() || self.random.chance(10) {
                    true => self.any_of(&self.tags.clone()),
                    false => self.random.pick(&on_task).name.clone(),
                };
                Change::RemoveTag(task, tag)
            }
            7 => Change::Subtask(self.any_task(), self.title("made")),
            8 => {
                let parent = match self.random.chance(70) {
                    true => self.any_task(),
                    false => String::new(),
                };
                Change::SetParent(self.any_task(), parent)
            }
            9..=10 => {
                let (task, other) = (self.any_task(), self.any_task());
                Change::Move(task, other, self.random.chance(50))
            }
            _ => {
                let view = match self.random.between(0, 9) {
                    0 => "today".to_owned(),
                    1 => format!("tag:{}", self.random.handle()),
                    2 => format!("event:{}", self.random.handle()),
                    3..=5 => format!("tag:{}", self.any_of(&self.tags.clone())),
                    6..=7 => format!("custom:{}", self.any_of(&self.views.clone())),
                    _ => format!("event:{}", self.any_of(&self.events.clone())),
                };
                Change::Pin(view, self.random.chance(60))
            }
        }
    }

    /// A change of what the detail view shows.
    pub fn of_details(&mut self) -> Change {
        match self.random.between(0, 11) {
            0 => Change::Title(self.any_task(), self.title("typed")),
            1 => {
                // The title it has; an action's change of it still counts as one.
                let task = self.task_that(|_, _, task| task.original_title.is_some());
                let title = self.task(&task).map(|task| task.title.clone());
                Change::Title(task, title.unwrap_or_default())
            }
            2 => {
                let long = "x".repeat(2001);
                let texts = ["", " a *text*\r\n", long.as_str()];
                let text = self.random.pick(&texts).to_string();
                Change::Description(self.any_task(), text)
            }
            3..=5 => Change::Dates(self.any_task(), Box::new(self.dates())),
            6..=8 => {
                let task = self.task_that(|book, id, task| {
                    let is_family = task.parent.is_some() || !book.subtasks_of(id).is_empty();
                    is_family || task.active_repeat().is_some()
                });
                let trigger = match self.random.between(0, 19) {
                    0 => "never",
                    1..=6 => "timer_ended",
                    _ => "completed",
                };
                Change::Actions(task, trigger, self.actions())
            }
            _ => {
                let event = self.any_of(&self.events.clone());
                let id = self.names.id(&event);
                let task = self.task_that(|book, _, task| {
                    let event = book.events.get(&id);
                    event.is_some_and(|event| book.is_in_event(task, event))
                });
                let phases = ["before", "start_day", "during", "after", "never"];
                Change::Phase(task, event, self.random.pick(&phases))
            }
        }
    }

    /// A name for a view, event or event template: one of a few, in some spelling, so that it
    /// is often taken, or sometimes a wrong one.
    fn name(&mut self, word: &str) -> String {
        let name = format!("{word} {}", self.random.between(0, 14));
        match self.random.between(0, 19) {
            0 => name.to_uppercase(),
            1 => format!("  {name} "),
            2 => "Öppet hus".to_owned(),
            3 => "ÖPPET HUS".to_owned(),
            4 => self.random.pick(&["", "x\u{200b}y"]).to_string(),
            _ => name,
        }
    }

    /// Two days in order around today, sometimes at an end of the calendar or in the wrong
    /// order.
    fn period(&mut self) -> (String, String) {
        let first = self.random.between(-6, 3);
        let last = first + self.random.between(0, 6);
        match self.random.between(0, 29) {
            0 => ("2000-01-01".into(), "2000-01-02".into()),
            1 => ("2100-12-30".into(), "2100-12-31".into()),
            2 => (self.day(2, 2), self.day(1, 1)),
            3 => (self.day(0, 0), String::new()),
            _ => (self.day(first, first), self.day(last, last)),
        }
    }

    /// Some open repeating tasks, sometimes also one that can't be paused.
    fn pauses(&mut self) -> Vec<String> {
        let is_repeating = |name: &&String| {
            let task = self.task(name);
            task.is_some_and(|t| t.active_repeat().is_some() && t.completed_at.is_none())
        };
        let repeating: Vec<String> = self
            .names
            .tasks
            .iter()
            .filter(is_repeating)
            .cloned()
            .collect();
        let mut pauses = self.random.some(&repeating, 5);
        if self.random.chance(4) {
            pauses.push(self.any_task());
        }
        pauses
    }

    /// Some tags for a view or event, sometimes too many or none.
    fn some_tags(&mut self) -> Vec<String> {
        let most = *self.random.pick(&[1, 2, 2, 3, 3, 12]);
        let mut tags = self.random.some(&self.tags, most);
        if tags.is_empty() && self.random.chance(80) {
            tags.push(self.any_of(&self.tags.clone()));
        }
        tags
    }

    /// The values of a custom view.
    fn view(&mut self) -> Box<ViewValues> {
        let empty = (String::new(), String::new());
        let start = match self.random.chance(25) {
            true => self.period(),
            false => empty.clone(),
        };
        let due = match self.random.chance(25) {
            true => (String::new(), self.day(-2, 5)),
            false => empty,
        };
        let windows = [
            ("", ""),
            ("", ""),
            ("due", "3"),
            ("start", "365"),
            ("due", "0"),
        ];
        let (basis, days) = *self.random.pick(&windows);
        Box::new(ViewValues {
            name: self.name("View"),
            mode: self
                .random
                .pick(&["any", "any", "any", "all", "all", "all", "none"]),
            tags: self.some_tags(),
            start,
            due,
            basis,
            days,
        })
    }

    /// The values of an event.
    fn event(&mut self) -> Box<EventValues> {
        let (start, end) = self.period();
        Box::new(EventValues {
            name: self.name("Event"),
            start,
            end,
            tags: self.some_tags(),
            pauses: self.pauses(),
        })
    }

    /// The task lines of an event template as the browser sends them, sometimes wrong ones.
    fn lines(&mut self) -> String {
        if self.random.chance(6) {
            let wrong = [
                "sub\t\tx",
                "never\t1\tx",
                "start_day\t1\tx",
                "before\t366\tx",
            ];
            return self.random.pick(&wrong).to_string();
        }
        let count = self.random.between(0, 5);
        let line = |line| {
            let tag = match self.random.between(0, 3) {
                0 => format!(" #{}", self.random.pick(&TAG_NAMES)),
                1 => format!(" #line{}/x", self.random.between(0, 9)),
                _ => String::new(),
            };
            let text = format!("line {}.{line}{tag}", self.number);
            let days = *self.random.pick(&["", "0", "1", "3", "365"]);
            match self.random.between(0, 6) {
                0 => format!("start_day\t0\t{text}"),
                1..=2 => format!("during\t{days}\t{text}"),
                3 => format!("after\t{days}\t{text}"),
                4..=5 if line > 0 => format!("sub\t\t{text}"),
                _ => format!("before\t{days}\t{text}"),
            }
        };
        (0..count).map(line).collect::<Vec<_>>().join("\n")
    }

    /// A change of a view or an event.
    fn of_views(&mut self) -> Change {
        let events = self.events.clone();
        match self.random.between(0, 19) {
            0..=2 => Change::CreateView(self.view()),
            3..=5 => Change::UpdateView(self.any_of(&self.views.clone()), self.view()),
            6 => Change::DeleteView(self.any_of(&self.views.clone())),
            7..=9 => Change::CreateEvent(self.event(), String::new()),
            10..=11 => Change::CreateEvent(self.event(), self.any_of(&self.plans.clone())),
            12 => {
                // With the period it has, only the pauses count.
                let name = self.any_of(&events);
                let mut new = self.event();
                if let Some(event) = self.book.events.get(&self.names.id(&name)) {
                    new.name = event.name.clone();
                    (new.start, new.end) = (event.start.to_string(), event.end.to_string());
                }
                Change::UpdateEvent(name, new)
            }
            13..=15 => Change::UpdateEvent(self.any_of(&events), self.event()),
            16..=18 => Change::DeleteEvent(self.any_of(&events)),
            _ => Change::DeleteOldEvents(self.random.some(&events, 8)),
        }
    }

    /// A change or use of templates, or of a tag everywhere.
    pub fn of_templates(&mut self) -> Change {
        let (templates, plans) = (self.templates.clone(), self.plans.clone());
        let new_or = |random: &mut Random, name| match random.chance(70) {
            true => String::new(),
            false => name,
        };
        match self.random.between(0, 19) {
            0..=2 => {
                let name = self.any_of(&templates);
                let days = ["", "0", "1", "3", "365", "366"];
                let new = TemplateValues {
                    task: New {
                        title: self.title("templ"),
                        due: self.random.pick(&days).to_string(),
                        start: self.random.pick(&["", "", "0", "2"]).to_string(),
                        until: String::new(),
                        ..self.dates()
                    },
                    description: self.random.pick(&["", " some *text*\r\n"]).to_string(),
                    subtasks: match self.random.between(0, 2) {
                        0 => String::new(),
                        1 => self.title("step"),
                        _ => format!("{}\nlast {}", self.title("step"), self.number),
                    },
                };
                Change::SaveTaskTemplate(new_or(self.random, name), Box::new(new))
            }
            3..=6 => {
                let name = self.any_of(&plans);
                let new = PlanValues {
                    name: self.name("Plan"),
                    length: self
                        .random
                        .pick(&["", "", "1", "4", "366", "367"])
                        .to_string(),
                    tags: self.some_tags(),
                    pauses: self.pauses(),
                    lines: self.lines(),
                };
                Change::SaveEventTemplate(new_or(self.random, name), Box::new(new))
            }
            7 => {
                let all = [templates, plans].concat();
                Change::DeleteTemplate(self.any_of(&all))
            }
            8..=9 => Change::UseTemplate(self.any_of(&templates)),
            10..=11 => Change::SaveTask(self.any_task()),
            12..=13 => Change::SaveEvent(self.any_of(&self.events.clone())),
            14..=16 => {
                let tag = self.any_of(&self.tags.clone());
                let own = tag.rsplit('/').next().unwrap_or_default();
                let new = match self.random.between(0, 9) {
                    0..=1 => own.to_uppercase(),
                    2 => "a/b".to_owned(),
                    3 => "x".repeat(30),
                    4 => "x".repeat(31),
                    _ => {
                        let name = self.typed_tag();
                        name.rsplit('/').next().unwrap_or_default().to_owned()
                    }
                };
                Change::RenameTag(tag, new)
            }
            _ => {
                let tag = self.any_of(&self.tags.clone());
                let mut agreed = match self.book.tag_usage(&self.names.id(&tag)) {
                    Ok(usage) => {
                        let sub_tags = usage.sub_tags.into_iter().map(|tag| tag.id);
                        let all = sub_tags.chain(usage.deleted.into_iter().map(|user| user.id));
                        all.map(|id| self.names.name(&id)).collect()
                    }
                    Err(_) => Vec::new(),
                };
                match self.random.between(0, 9) {
                    0 => agreed.clear(),
                    1 => drop(agreed.pop()),
                    2 => agreed.push(self.any_task()),
                    _ => {}
                }
                Change::DeleteTag(tag, agreed)
            }
        }
    }

    /// Any change.
    pub fn next(&mut self) -> Change {
        // Later the token has mostly expired.
        if self.was_delete && self.random.chance(60) {
            return Change::Undo(self.deletes - 1);
        }
        match self.random.between(0, 99) {
            0..=19 => return self.of_views(),
            20..=34 => return self.of_templates(),
            _ => {}
        }
        match self.random.between(0, 99) {
            0..=15 => self.of_records(),
            16..=37 => self.of_details(),
            38..=57 => self.check(),
            58..=69 => {
                let zone_free = self.random.chance(50);
                Change::Uncheck(self.task_that(|book, id, task| {
                    let made = |by: &str| {
                        let mut tasks = book.tasks.iter();
                        tasks.any(|(_, task)| {
                            let by_it = task.created_by.as_ref().map(|c| c.undone_with.as_str());
                            by_it == Some(by)
                        })
                    };
                    match zone_free {
                        true => made(id) || task.title_change.is_some(),
                        false => task.completed_at.is_some() || task.last_completed_at.is_some(),
                    }
                }))
            }
            70..=73 => {
                let to = match self.random.between(0, 9) {
                    0..=4 => "tomorrow".to_owned(),
                    5 => self
                        .random
                        .pick(&["", "2026-02-30", "2101-01-01"])
                        .to_string(),
                    _ => self.day(0, 9),
                };
                Change::Delay(self.any_task(), to)
            }
            74..=78 => {
                let task = self.task_that(|_, _, task| !task.timer_actions.is_empty());
                let minutes = ["1", "2", "5", "1440", "0", "1441", "x"];
                Change::StartTimer(task, self.random.pick(&minutes))
            }
            79 => Change::StopTimer(self.task_that(|_, _, task| task.timer.is_some())),
            80..=81 => Change::EndTimers,
            82..=83 => Change::Remind,
            84 => Change::Notify,
            85..=89 => {
                let is_paused = self.random.chance(40);
                Change::Delete(self.task_that(|book, id, task| match is_paused {
                    true => !book.pauses_of(id).is_empty(),
                    false => {
                        let is_family = task.parent.is_some() || !book.subtasks_of(id).is_empty();
                        is_family || task.created_by.is_some() || task.title_change.is_some()
                    }
                }))
            }
            90..=94 => Change::Undo(match self.random.chance(85) {
                true => self.deletes.saturating_sub(1),
                false => self.random.between(0, self.deletes as i64) as usize,
            }),
            95 => Change::Purge,
            96 => Change::Keep(self.random.pick(&["month", "month", "never", "always"])),
            _ => Change::RemoveOld,
        }
    }
}

/// How long until the next change: mostly seconds, sometimes minutes, days or a month.
fn pause(random: &mut Random) -> i64 {
    match random.between(0, 99) {
        0..=84 => random.between(1, 4),
        85..=92 => random.between(20, 400),
        93..=98 => random.between(6, 60) * 3600,
        _ => random.between(20, 40) * 24 * 3600,
    }
}

/// Long random sequences of changes in a time zone, one for each seed. After every change the
/// book is saved as it is and valid ([`Steps::run`]), a delete and a check can be undone, the
/// lists and dialogs can be shown, and in the end a backup gives the same data. `is_full`
/// starts it close to the limits of open tasks and tags.
fn run_sequences(seeds: std::ops::Range<u64>, start: (&'static str, &str), is_full: bool) {
    let mut answers = BTreeMap::new();
    for seed in seeds {
        println!("seed {seed}");
        run_sequence(seed, start, is_full, &mut answers);
    }
    println!("{answers:#?}");
    // Every kind of change must have succeeded at least once.
    let mut kinds = vec!["Check", "Uncheck", "Delete", "Undo", "Actions", "Title"];
    kinds.extend(["CreateView", "UpdateView", "CreateEvent", "UpdateEvent"]);
    kinds.extend(["DeleteEvent", "SaveEventTemplate", "RenameTag", "Remind"]);
    for kind in kinds {
        let done = format!("{kind} done");
        assert!(answers.contains_key(&done), "never {done}: {answers:?}");
    }
}

/// Makes the random data one that the app can have: a rule only ends together with its task,
/// no event is without tags and no view without a condition.
pub fn tidy(book: &mut Book) {
    let ids = |ids: Vec<&str>| ids.into_iter().map(str::to_owned).collect::<Vec<_>>();
    for id in ids(book.tasks.iter().map(|(id, _)| id).collect()) {
        let task = book.tasks.get_mut(&id).unwrap();
        if let (None, Some(repeat)) = (task.completed_at, &mut task.repeat) {
            repeat.active = true;
        }
    }
    let views = book.views.iter().filter(|(_, view)| {
        let dates = view.start != DateRange::default() || view.due != DateRange::default();
        view.tags.is_empty() && view.window.is_none() && !dates
    });
    for id in ids(views.map(|(id, _)| id).collect()) {
        book.views.remove(&id);
    }
    let events = book
        .events
        .iter()
        .filter(|(_, event)| event.tags.is_empty());
    for id in ids(events.map(|(id, _)| id).collect()) {
        book.events.remove(&id);
        for task in ids(book.tasks.iter().map(|(id, _)| id).collect()) {
            book.tasks.get_mut(&task).unwrap().phases.remove(&id);
        }
    }
}

/// Undoes the delete that was just made, in a copy. All is there again as it was `before`, but
/// other tasks have forgotten what a check of the deleted ones did to them.
fn check_undo(owner: &Steps, before: &Book, now: i64) {
    let mut copy = owner.copy();
    let deleted = owner.book();
    copy.done(Change::Undo(owner.deletes() - 1), now);
    let after = copy.book();
    let mut before = before.clone();
    let ids: Vec<String> = before.tasks.iter().map(|(id, _)| id.to_owned()).collect();
    for id in &ids {
        let was_deleted = deleted.tasks.get(id).is_none();
        let gone = |by: &str| deleted.tasks.get(by).is_none();
        let now_there = after.tasks.get(id).unwrap().clone();
        let task = before.tasks.get_mut(id).unwrap();
        if was_deleted {
            // Which reminders have passed is decided again.
            *task = Task {
                reminded_for: now_there.reminded_for,
                ..task.at_rest()
            };
        }
        if task
            .created_by
            .as_ref()
            .is_some_and(|by| gone(&by.undone_with))
        {
            task.created_by = None;
        }
        if task
            .title_change
            .as_ref()
            .is_some_and(|by| gone(&by.undone_with))
        {
            task.title_change = None;
        }
    }
    let ids = |ids: Vec<&str>| ids.into_iter().map(str::to_owned).collect::<Vec<_>>();
    for id in ids(before.notifications.iter().map(|(id, _)| id).collect()) {
        if deleted.tasks.get(&id).is_none() {
            before.notifications.remove(&id);
        }
    }
    for id in ids(before.event_templates.iter().map(|(id, _)| id).collect()) {
        let plan = before.event_templates.get_mut(&id).unwrap();
        // Like events, a template doesn't pause a task again whose rule has ended.
        let repeats = |task: &String| after.tasks.get(task).unwrap().active_repeat().is_some();
        let stays = |task: &String| deleted.tasks.get(task).is_some() || repeats(task);
        plan.paused.retain(stays);
    }
    forget_ended_pauses(&mut before, |id| deleted.tasks.get(id).is_none());
    assert_same(&before, &after, "after a delete and its undo");
}

/// Unchecks in a copy the task that was just checked: its title, dates and state are again as
/// they were `before`, and what the check created is gone. Only for a task without subtasks;
/// those stay as they are.
fn check_uncheck(owner: &Steps, before: &Book, id: &str, now: i64) {
    let mut copy = owner.copy();
    let name = Names::of(&copy.book()).name(id);
    copy.done(Change::Uncheck(name), now);
    let after = copy.book();
    let state = |book: &Book| {
        let task = book.tasks.get(id).unwrap().clone();
        let active = task.active_repeat().is_some();
        let titles = (task.title, task.original_title);
        (titles, task.due, task.start, task.completed_at, active)
    };
    assert_eq!(state(&after), state(before));
    let tasks = |book: &Book| {
        book.tasks
            .iter()
            .map(|(id, _)| id.to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(tasks(&after), tasks(before));
    let tags = |book: &Book| {
        book.tags
            .iter()
            .map(|(id, _)| id.to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(tags(&after), tags(before));
}

/// One of [`run_sequences`]; counts the answers.
fn run_sequence(
    seed: u64,
    start: (&'static str, &str),
    is_full: bool,
    answers: &mut BTreeMap<String, usize>,
) {
    let mut random = Random::new(seed);
    let (zone, local) = start;
    let when = When::at(zone, local);
    let mut book = fill(&mut random, &when, 30);
    tidy(&mut book);
    let mut owner = Steps::with(&book, zone);
    if is_full {
        let (open, tags) = (book.active_tasks() as i64, book.tags.len() as i64);
        add_tasks(&mut owner, 498 - open, "filler", false, 3000);
        add_tags(&mut owner, 98 - tags, "filler", 9_000_000);
    }
    assert_valid(&owner.book());
    let calendar = Zone::named(zone).unwrap();
    let mut now = when.now;
    let mut was_delete = false;
    let steps = if is_full { 150 } else { 300 };
    for number in 0..steps {
        now += pause(&mut random);
        let book = owner.book();
        let mut changes = Changes::new(
            &mut random,
            book.clone(),
            moment(now, &calendar),
            number,
            (owner.deletes(), was_delete),
        );
        // First some actions, timers and templates, so that the changes after them have
        // something to do.
        let change = match number {
            0..25 => changes.of_details(),
            25..40 => changes.of_templates(),
            _ => changes.next(),
        };
        let checked = match &change {
            Change::Check(task, due, _) => {
                let id = changes.names.id(task);
                let is_shown = |task: &&Task| {
                    let shown = task.due.map_or(String::new(), |day| day.to_string());
                    task.completed_at.is_none() && shown == *due
                };
                let task = book.tasks.get(&id).filter(is_shown);
                (task.is_some() && book.subtasks_of(&id).is_empty()).then_some(id)
            }
            _ => None,
        };
        let answer = owner.run(&change, now);
        let kind = format!("{change:?}");
        let kind = kind.split('(').next().unwrap();
        was_delete = kind == "Delete" && answer.is_ok();
        if was_delete {
            check_undo(&owner, &book, now);
        }
        if let (Some(id), Ok(_)) = (checked, &answer) {
            check_uncheck(&owner, &book, &id, now);
        }
        let answer = answer.err().unwrap_or("done");
        *answers.entry(format!("{kind} {answer}")).or_default() += 1;
        if number % 20 == 19 {
            let book = owner.book();
            let mut views = vec!["all".to_owned(), "today".to_owned(), "tomorrow".to_owned()];
            views.extend(book.events.iter().map(|(_, e)| format!("event:{}", e.name)));
            views.extend(book.views.iter().map(|(_, v)| format!("custom:{}", v.name)));
            views.extend(book.tags.iter().map(|(_, tag)| format!("tag:{}", tag.name)));
            for view in views {
                owner.list(&view, now);
            }
            owner.check_dialogs(now);
        }
    }
    owner.check_restore(now);
    owner.check_dialogs(now);
}

/// [`run_sequences`] in UTC.
#[test]
fn random_changes_keep_the_data_right_in_utc() {
    run_sequences(1000..1004, ("UTC", "2026-06-15 12:00:00"), false);
}

/// [`run_sequences`] 14 hours before UTC, just after midnight.
#[test]
fn random_changes_keep_the_data_right_far_east() {
    let start = ("Pacific/Kiritimati", "2026-06-15 00:05:00");
    run_sequences(2000..2004, start, false);
}

/// [`run_sequences`] 11 hours after UTC, just before midnight.
#[test]
fn random_changes_keep_the_data_right_far_west() {
    let start = ("Pacific/Pago_Pago", "2026-01-30 23:58:00");
    run_sequences(3000..3004, start, false);
}

/// [`run_sequences`] over the end of summer time.
#[test]
fn random_changes_keep_the_data_right_when_clocks_change() {
    let start = ("America/St_Johns", "2026-10-30 22:00:00");
    run_sequences(4000..4004, start, false);
}

/// [`run_sequences`] close to the limits.
#[test]
fn random_changes_keep_the_data_right_at_the_limits() {
    let start = ("Europe/Stockholm", "2026-11-08 13:00:00");
    run_sequences(5000..5002, start, true);
}

/// Adds `count` tasks called `{prefix} {i}`, one after the other from
/// `hours` hours before [`NOW`].
pub fn add_tasks(owner: &mut Steps, count: i64, prefix: &str, completed: bool, hours: i64) {
    owner.edit(|book| {
        for i in 1..=count {
            let task = Task {
                title: format!("{prefix} {i}"),
                created_at: (NOW - hours * 3600 + i) * SECOND,
                completed_at: completed.then_some((NOW - 1800) * SECOND),
                ..Task::default()
            };
            book.tasks.insert(&new_handle("test", "").unwrap(), task);
        }
    });
}

/// Adds `count` main tags called `{prefix}{i}`, created `ago` seconds before [`NOW`].
pub fn add_tags(owner: &mut Steps, count: i64, prefix: &str, ago: i64) {
    owner.edit(|book| {
        for i in 1..=count {
            let tag = Tag {
                name: format!("{prefix}{i}"),
                created_at: (NOW - ago) * SECOND - count + i,
                pinned_at: None,
            };
            book.tags.insert(&new_handle("test", "").unwrap(), tag);
        }
    });
}

/// At most 500 active tasks, and that error comes after the one for all tasks.
#[test]
fn active_tasks_have_the_same_limit() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 498, "open", false, 3);
    add_tasks(&mut owner, 10, "done", true, 2);
    owner.run(&New::titled("499"), NOW).unwrap();
    let subtask = Change::Subtask("open 1".into(), "500".into());
    owner.run(&subtask, NOW).unwrap();
    assert_eq!(owner.run(&New::titled("501"), NOW), Err("task_limit"));
    let subtask = Change::Subtask("open 1".into(), "501".into());
    assert_eq!(owner.run(&subtask, NOW), Err("task_limit"));
    add_tasks(&mut owner, 1490, "more", true, 1);
    assert_eq!(owner.run(&New::titled("2001"), NOW), Err("task_total"));
}

/// At most 2,000 tasks in all.
#[test]
fn all_tasks_have_the_same_limit() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 1998, "done", true, 2);
    owner.run(&New::titled("1999"), NOW).unwrap();
    owner.run(&New::titled("2000"), NOW).unwrap();
    assert_eq!(owner.run(&New::titled("2001"), NOW), Err("task_total"));
    let subtask = Change::Subtask("done 1".into(), "2001".into());
    assert_eq!(owner.run(&subtask, NOW), Err("task_total"));
}

/// At most 20 new tasks per minute, subtasks included; after exactly a minute there is
/// room again.
#[test]
fn new_tasks_per_minute_have_the_same_limit() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 1, "old", false, 1);
    owner.run(&New::titled("new 0"), NOW).unwrap();
    for i in 1..20 {
        let change = match i % 2 {
            0 => New::titled(format!("new {i}")),
            _ => Change::Subtask("old 1".into(), format!("new {i}")),
        };
        owner.run(&change, NOW + 1).unwrap();
    }
    for later in [1, 59] {
        let refused = owner.run(&New::titled("late"), NOW + later);
        assert_eq!(refused, Err("task_rate"));
    }
    owner.run(&New::titled("late 1"), NOW + 60).unwrap();
    let refused = owner.run(&New::titled("late 2"), NOW + 60);
    assert_eq!(refused, Err("task_rate"));
}

/// At most 100 tags, with the parents that a new sub tag needs; a refused task is not
/// created.
#[test]
fn tags_have_the_same_limit() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 1, "old", false, 1);
    add_tags(&mut owner, 97, "t", 3600);
    let refused = owner.run(&New::titled("x #p/q/r #s"), NOW);
    assert_eq!(refused, Err("tag_limit"));
    owner.run(&New::titled("x #p/q/r #P/Q #T1"), NOW).unwrap();
    for name in ["s", "p/s", "s/t"] {
        let change = Change::AddTag("old 1".into(), name.into());
        assert_eq!(owner.run(&change, NOW), Err("tag_limit"));
    }
    owner
        .run(&Change::AddTag("old 1".into(), "P/q".into()), NOW)
        .unwrap();
}

/// At most 20 new tags per minute, parents included; after exactly a minute there is room.
#[test]
fn new_tags_per_minute_have_the_same_limit() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 1, "old", false, 1);
    add_tags(&mut owner, 17, "t", 59);
    add_tags(&mut owner, 5, "u", 60);
    let add = |name: &str| Change::AddTag("old 1".into(), name.into());
    assert_eq!(owner.run(&New::titled("x #a/b #c/d"), NOW), Err("tag_rate"));
    owner.run(&New::titled("x #a/b #c"), NOW).unwrap();
    assert_eq!(owner.run(&add("d"), NOW), Err("tag_rate"));
    owner.run(&add("a/B"), NOW).unwrap();
    owner.run(&add("d"), NOW + 1).unwrap();
}

/// At most 10 tags on a task, whether by handle, by name or added later.
#[test]
fn tags_per_task_have_the_same_limit() {
    let mut owner = Steps::new();
    add_tags(&mut owner, 11, "t", 3600);
    let with = |title: &str, count: usize| {
        Change::Create(Box::new(New {
            title: title.into(),
            tags: (1..=count).map(|i| format!("t{i}")).collect(),
            ..New::default()
        }))
    };
    assert_eq!(owner.run(&with("a", 11), NOW), Err("tag_count"));
    assert_eq!(
        owner.run(&with("b #t9 #t10 #new", 8), NOW),
        Err("tag_count")
    );
    owner.run(&with("c #t9 #T1 #new", 8), NOW).unwrap();
    let add = |name: &str| Change::AddTag("c".into(), name.into());
    assert_eq!(owner.run(&add("t10"), NOW), Err("tag_count"));
    assert_eq!(owner.run(&add("new2"), NOW), Err("tag_count"));
    owner.run(&add("T9"), NOW).unwrap();
    owner
        .run(&Change::RemoveTag("c".into(), "new".into()), NOW)
        .unwrap();
    owner.run(&add("t10"), NOW).unwrap();
}

/// At most 50 subtasks; connecting one again to its own parent is allowed. A full task is
/// no possible parent.
#[test]
fn subtasks_have_the_same_limit() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 60, "task", false, 1);
    let connect = |i: i64| Change::SetParent(format!("task {i}"), "task 1".into());
    for i in 2..=50 {
        owner.run(&connect(i), NOW).unwrap();
    }
    let subtask = Change::Subtask("task 1".into(), "fiftieth".into());
    owner.run(&subtask, NOW).unwrap();
    assert_eq!(owner.run(&connect(51), NOW), Err("subtask_limit"));
    let subtask = Change::Subtask("task 1".into(), "too many".into());
    assert_eq!(owner.run(&subtask, NOW), Err("subtask_limit"));
    let again = owner.run(&connect(2), NOW).unwrap();
    assert_eq!(again, "Some(\"task 1\")");
    let titles = |book: &Book, task: &str| {
        let found = book.parent_candidates(&Names::of(book).id(task)).unwrap();
        found.into_iter().map(|task| task.title).collect::<Vec<_>>()
    };
    assert!(!titles(&owner.book(), "task 51").contains(&"task 1".to_owned()));
    owner
        .run(&Change::SetParent("task 2".into(), String::new()), NOW)
        .unwrap();
    assert!(titles(&owner.book(), "task 51").contains(&"task 1".to_owned()));
}

/// The other rules for connecting: not itself, one level, no repeating task.
#[test]
fn connections_are_refused_the_same_way() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 6, "task", false, 1);
    let set = |a: &str, b: &str| Change::SetParent(a.into(), b.into());
    owner.run(&set("task 2", "task 1"), NOW).unwrap();
    let repeating = Change::Create(Box::new(New {
        title: "repeating".into(),
        due: "2026-11-09".into(),
        recur: "monthly_first",
        ..New::default()
    }));
    owner.run(&repeating, NOW).unwrap();
    for (task, parent, code) in [
        ("task 1", "task 1", "subtask_self"),
        ("task 3", "task 2", "subtask_depth"),
        ("task 1", "task 3", "subtask_depth"),
        ("repeating", "task 3", "subtask_recur"),
        ("repeating", "task 2", "subtask_depth"),
        ("nothing", "task 3", "task_gone"),
        ("task 3", "nothing", "task_gone"),
    ] {
        assert_eq!(owner.run(&set(task, parent), NOW), Err(code), "{task}");
    }
    for (parent, code) in [("task 2", "subtask_depth"), ("nothing", "task_gone")] {
        let subtask = Change::Subtask(parent.into(), "x".into());
        assert_eq!(owner.run(&subtask, NOW), Err(code));
    }
    owner.run(&set("task 3", "repeating"), NOW).unwrap();
}
