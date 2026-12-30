//! Random data: tasks, tags, views and events with what is hard about them (dates around today, times around midnight, tags with similar names,
//! the ends of the date range). The same seed always gives the same data.

use super::super::{
    super::{
        custom_views::{DateRange, MatchMode, WindowBasis},
        phases::Phase,
        recurrence::{Rule, Unit, Weekdays, add_days},
        tags::{ancestor_names, name_key},
        validation::{CalDate, DATE_MAX, DATE_MIN, RemindAt, parse_date},
    },
    Book, Calendar,
    records::{CustomView, Event, Repeat, Tag, Task},
    zone::Zone,
};
use crate::clock::{DAY, SECOND};

/// A small random number generator (SplitMix64).
pub struct Random(u64);

impl Random {
    /// The generator for a seed.
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next 64 random bits.
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number from `low` to `high`, both included.
    pub fn between(&mut self, low: i64, high: i64) -> i64 {
        low + (self.next() % (high - low + 1) as u64) as i64
    }

    /// True in `percent` of the calls.
    pub fn chance(&mut self, percent: i64) -> bool {
        self.between(1, 100) <= percent
    }

    /// One of `items`.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.between(0, items.len() as i64 - 1) as usize]
    }

    /// `items` in a random order.
    pub fn shuffled<T: Clone>(&mut self, items: &[T]) -> Vec<T> {
        let mut left = items.to_vec();
        for i in (1..left.len()).rev() {
            left.swap(i, self.between(0, i as i64) as usize);
        }
        left
    }

    /// Up to `most` different ones of `items`.
    pub fn some<T: Clone>(&mut self, items: &[T], most: usize) -> Vec<T> {
        let count = self.between(0, most as i64) as usize;
        let mut chosen = self.shuffled(items);
        chosen.truncate(count);
        chosen
    }

    /// A random handle.
    pub fn handle(&mut self) -> String {
        let hex = format!("{:016x}{:016x}", self.next(), self.next());
        let part = |from: usize, to: usize| &hex[from..to];
        format!(
            "{}-{}-4{}-a{}-{}",
            part(0, 8),
            part(8, 12),
            part(13, 16),
            part(17, 20),
            part(20, 32)
        )
    }
}

/// A moment in a time zone.
#[derive(Debug, Clone, Copy)]
pub struct When {
    /// The time zone.
    pub zone: &'static str,
    /// The time, in seconds.
    pub now: i64,
    /// The day in the zone.
    pub today: CalDate,
    /// When that day began ([`crate::clock`]).
    pub midnight: i64,
    /// When the next day begins.
    pub next_midnight: i64,
}

impl When {
    /// The moment when the clocks in `zone` show `local` (`YYYY-MM-DD HH:MM:SS`).
    pub fn at(zone: &'static str, local: &str) -> Self {
        let calendar = Zone::named(zone).unwrap();
        let (day, time) = local.split_once(' ').unwrap();
        let today = parse_date(day).unwrap().unwrap();
        let minutes = parse_minutes(&time[..5]);
        let seconds: i64 = time[6..].parse().unwrap();
        let midnight = |day| calendar.moment(day, parse_minutes("00:00"));
        Self {
            zone,
            now: calendar.moment(today, minutes) / SECOND + seconds,
            today,
            midnight: midnight(today),
            next_midnight: midnight(add_days(today, 1).unwrap()),
        }
    }
}

/// The time of day written as `HH:MM`.
fn parse_minutes(text: &str) -> RemindAt {
    let (hour, minute) = text.split_once(':').unwrap();
    RemindAt {
        hour: hour.parse().unwrap(),
        minute: minute.parse().unwrap(),
    }
}

/// Tag names that are easily mixed up: one the start of another, the characters that mean
/// something in SQL patterns, and letters outside ASCII. No two are the same ignoring case.
pub const TAG_NAMES: [&str; 24] = [
    "a",
    "ab",
    "A_b",
    "a-b",
    "a0",
    "a/b",
    "a/B_c",
    "a/b/c",
    "a/bc",
    "a/b/ö",
    "a_b/c",
    "Ab/a",
    "_x",
    "-y",
    "9",
    "Öl",
    "öl/Ål",
    "ÖLA",
    "Ärende/x/y",
    "Straße",
    "ΟΔΟΣ",
    "οδος/α",
    "日本/東京",
    "zz/a",
];

/// One rule of every kind, and some more.
pub fn rules() -> Vec<Rule> {
    let weekly = |days| Rule::Weekly {
        weekdays: Weekdays::parse(days).unwrap(),
    };
    let interval = |n, unit| Rule::Interval { n, unit };
    vec![
        weekly("135"),
        weekly("1234567"),
        Rule::MonthlyDay { day: 31 },
        Rule::MonthlyFirst,
        Rule::MonthlyLast,
        Rule::Yearly { month: 2, day: 29 },
        interval(365, Unit::Day),
        interval(2, Unit::Week),
        Rule::AfterDone {
            n: 3,
            unit: Unit::Month,
        },
    ]
}

/// A day near `today`, sometimes far away or at an end of the accepted dates.
fn day(random: &mut Random, today: CalDate) -> CalDate {
    let offset = match random.between(0, 9) {
        0 => random.between(-400, 400),
        1 => return *random.pick(&[DATE_MIN, DATE_MAX]),
        _ => random.between(-3, 4),
    };
    add_days(today, offset).unwrap().clamp(DATE_MIN, DATE_MAX)
}

/// A day in `percent` of the calls.
fn maybe_day(random: &mut Random, today: CalDate, percent: i64) -> Option<CalDate> {
    random.chance(percent).then(|| day(random, today))
}

/// Two optional days in order.
fn range(random: &mut Random, today: CalDate, percent: i64) -> (Option<CalDate>, Option<CalDate>) {
    let from = maybe_day(random, today, percent);
    let to = match from {
        // Exactly one day, which fills in the create form.
        Some(from) if random.chance(30) => Some(from),
        _ => maybe_day(random, today, percent),
    };
    match (from, to) {
        (Some(a), Some(b)) => (Some(a.min(b)), Some(a.max(b))),
        range => range,
    }
}

/// When something was completed: mostly close to the start or the end of today.
fn completed(random: &mut Random, when: &When) -> i64 {
    let now = when.now * SECOND;
    match random.between(0, 9) {
        0 => when.midnight,
        1 => when.midnight - 1,
        2 => when.next_midnight - 1,
        3 => when.next_midnight,
        4 => when.midnight - random.between(1, DAY),
        5 => now - random.between(0, 40 * DAY),
        // Together, as a parent with its subtasks.
        6 => when.midnight + SECOND,
        _ => random.between(when.midnight, when.next_midnight - 1),
    }
}

/// When something was pinned; often two at the same time.
fn pinned(random: &mut Random, when: &When) -> Option<i64> {
    let ago = random.between(0, 5) * SECOND;
    random.chance(30).then(|| when.now * SECOND - DAY - ago)
}

/// `count` different times of creation in the last 90 days, the oldest first.
fn created(random: &mut Random, when: &When, count: usize) -> Vec<i64> {
    let mut times = std::collections::BTreeSet::new();
    while times.len() < count {
        // Some only a microsecond apart.
        let last = times.last().copied();
        times.insert(match last {
            Some(last) if random.chance(20) => last + 1,
            _ => when.now * SECOND - 3 * 60 * SECOND - random.between(0, 90 * DAY),
        });
    }
    times.into_iter().collect()
}

/// A random subset of [`TAG_NAMES`] with their parents, main tags first.
fn tag_names(random: &mut Random) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in TAG_NAMES {
        if random.chance(70) {
            for part in ancestor_names(name).into_iter().chain([name]) {
                if !names.iter().any(|other| name_key(other) == name_key(part)) {
                    names.push(part.to_owned());
                }
            }
        }
    }
    names.sort_by_key(|name| ancestor_names(name).len());
    names
}

/// Some of the handles `ids`, as many as `most`, in order.
fn some_of(random: &mut Random, ids: &[String], most: usize) -> Vec<String> {
    let mut some = random.some(ids, most);
    some.sort();
    some
}

/// Random data around `when`: `tasks` tasks, some tags, 8 custom views and 10 events, but no
/// templates.
pub fn fill(random: &mut Random, when: &When, tasks: usize) -> Book {
    let mut book = Book::empty();
    book.remember_zone(when.zone);
    let names = tag_names(random);
    let times = created(random, when, names.len());
    let mut tags = Vec::new();
    for (name, created_at) in names.into_iter().zip(times) {
        let id = random.handle();
        let pinned_at = pinned(random, when);
        let tag = Tag {
            name,
            created_at,
            pinned_at,
        };
        book.tags.insert(&id, tag);
        tags.push(id);
    }
    let (tasks, repeating) = fill_tasks(&mut book, random, when, tasks, &tags);
    fill_views(&mut book, random, when, &tags);
    fill_events(&mut book, random, when, &tags, &tasks, &repeating);
    book
}

/// Adds the tasks with their repeat rules and tags; returns the handles of all and of those
/// that repeat.
fn fill_tasks(
    book: &mut Book,
    random: &mut Random,
    when: &When,
    count: usize,
    tags: &[String],
) -> (Vec<String>, Vec<String>) {
    let times = created(random, when, count);
    let rules = rules();
    let (mut handles, mut repeating) = (Vec::new(), Vec::new());
    // The time of creation of each subtask's parent, which can be added later.
    let mut parent_times = Vec::new();
    // A random third can have subtasks, which can be older than their parent.
    let order = random.shuffled(&times);
    let (parents, others) = order.split_at(count / 3);
    for (number, created_at) in times.iter().enumerate() {
        let today = when.today;
        let due = maybe_day(random, today, 75);
        let start = maybe_day(random, today, 40);
        let start = match (start, due) {
            (Some(start), Some(due)) => Some(start.min(due)),
            (start, _) => start,
        };
        let is_subtask = others.contains(created_at) && random.chance(40);
        let parent = is_subtask.then(|| *random.pick(parents));
        let anchor = due.filter(|_| !is_subtask && random.chance(45));
        let mut done = random.chance(40).then(|| completed(random, when));
        let mut last_done = random.chance(20).then(|| completed(random, when));
        let mut repeat = None;
        if let Some(anchor) = anchor {
            let active = random.chance(75);
            if active {
                done = done.filter(|_| random.chance(10));
            }
            last_done = random.chance(75).then(|| completed(random, when));
            let rule = *random.pick(&rules);
            let moved = maybe_day(random, today, 10);
            let until = maybe_day(random, today, 40);
            let previous_due = maybe_day(random, today, 80);
            let previous_start = maybe_day(random, today, 40);
            let previous_start = previous_due.and_then(|due| Some(previous_start?.min(due)));
            repeat = Some(Repeat {
                active,
                previous_due,
                previous_start,
                unpaused_due: moved.map(|_| anchor),
                moved_due: moved,
                ..Repeat::new(rule, until, anchor)
            });
        }
        let remind = due.filter(|_| random.chance(40));
        let hour = random.between(0, 23);
        let id = random.handle();
        let description = random.chance(20).then(|| "some *text*".to_owned());
        let reminded_for = remind.filter(|_| random.chance(50));
        let most = *random.pick(&[1, 2, 2, 10]);
        let task = Task {
            title: format!("task {number}"),
            description,
            due,
            start,
            remind_at: remind.map(|_| RemindAt {
                hour: hour as u32,
                minute: 5 * (hour as u32 % 12),
            }),
            reminded_for,
            created_at: *created_at,
            completed_at: done,
            last_completed_at: last_done,
            tags: some_of(random, tags, most),
            repeat,
            ..Task::default()
        };
        if task.repeat.is_some() {
            repeating.push(id.clone());
        }
        parent_times.push((id.clone(), parent));
        book.tasks.insert(&id, task);
        handles.push(id);
    }
    for (id, parent) in parent_times {
        let at = parent.and_then(|parent| times.iter().position(|time| *time == parent));
        book.tasks.get_mut(&id).unwrap().parent = at.map(|at| handles[at].clone());
    }
    (handles, repeating)
}

/// Adds the custom views, also ones without any condition.
fn fill_views(book: &mut Book, random: &mut Random, when: &When, tags: &[String]) {
    for (number, created_at) in created(random, when, 8).into_iter().enumerate() {
        let (start_from, start_to) = range(random, when.today, 25);
        let (due_from, due_to) = range(random, when.today, 25);
        let days = *random.pick(&[1, 2, 4, 365]);
        let bases = [WindowBasis::Due, WindowBasis::Start];
        let basis = random.chance(40).then(|| *random.pick(&bases));
        let id = random.handle();
        let mode = *random.pick(&[MatchMode::All, MatchMode::Any]);
        let pinned_at = pinned(random, when);
        let most = *random.pick(&[0, 1, 2, 10]);
        let view = CustomView {
            name: format!("View {number}"),
            mode,
            start: DateRange {
                from: start_from,
                to: start_to,
            },
            due: DateRange {
                from: due_from,
                to: due_to,
            },
            window: basis.map(|basis| (basis, days)),
            tags: some_of(random, tags, most),
            created_at,
            pinned_at,
        };
        book.views.insert(&id, view);
    }
}

/// Adds the events with their tags, paused tasks and phases (also of tasks that are not
/// part of the event any more).
fn fill_events(
    book: &mut Book,
    random: &mut Random,
    when: &When,
    tags: &[String],
    tasks: &[String],
    repeating: &[String],
) {
    let mut created = created(random, when, 10);
    // Created today, so that some repeating tasks were checked before and some after.
    created[8] = when.midnight + SECOND;
    created[9] = when.midnight + SECOND + 1;
    for (number, created_at) in created.into_iter().enumerate() {
        let first = day(random, when.today);
        let last = match random.between(0, 2) {
            0 => first,
            1 => day(random, when.today),
            _ => add_days(first, 2).unwrap(),
        };
        let (start, end) = (first.min(last), first.max(last).min(DATE_MAX));
        let id = random.handle();
        let pinned_at = pinned(random, when);
        let tags = some_of(random, tags, 2);
        for task in random.some(tasks, tasks.len()) {
            let phase = *random.pick(&[Phase::StartDay, Phase::During, Phase::After]);
            let task = book.tasks.get_mut(&task).unwrap();
            task.phases.insert(id.clone(), phase);
        }
        let event = Event {
            name: format!("Event {number}"),
            start,
            end,
            tags,
            paused: some_of(random, repeating, 3),
            created_at,
            pinned_at,
        };
        book.events.insert(&id, event);
    }
}
