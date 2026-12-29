//! Random changes on the book and with SQL ([`super::pair`]), and the limits and rules for
//! new records and connections.

use std::collections::BTreeMap;

use sqlx::PgPool;

use super::{
    super::{
        super::{recurrence::add_days, validation::CalDate},
        Book,
        records::Task,
        zone::Zone,
    },
    NOW, moment,
    pair::{Change, Names, New, Pair},
    world::{Random, TAG_NAMES, When, distinct_moments, fill},
};

/// A sorted copy of the names, so that a choice is the same for the same seed: the handles of
/// new records are not.
fn sorted<'a>(names: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut names: Vec<String> = names.cloned().collect();
    names.sort();
    names
}

/// Makes the random changes of one sequence.
struct Changes<'a> {
    random: &'a mut Random,
    book: Book,
    names: Names,
    tags: Vec<String>,
    events: Vec<String>,
    today: CalDate,
    /// The number of this change, for texts that no other has.
    number: usize,
    /// The number of deletes so far.
    deletes: usize,
    /// The latest change was a delete.
    was_delete: bool,
}

impl Changes<'_> {
    /// The task called `name`.
    fn task(&self, name: &str) -> Option<&Task> {
        self.book.tasks.get(&self.names.id(name))
    }

    /// A random task, or sometimes a handle that no task has.
    fn any_task(&mut self) -> String {
        match self.random.chance(3) {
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
        match self.random.between(0, 9) {
            0..=2 => {
                let most = *self.random.pick(&[1, 1, 3, 11]);
                let new = New {
                    title: self.title("made"),
                    tags: self.random.some(&self.tags, most),
                    event: self.random.pick(&self.events).clone(),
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
                    true => self.random.pick(&self.tags).clone(),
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
            _ => {
                let views = sorted(self.book.views.iter().map(|(_, view)| &view.name));
                let view = match self.random.between(0, 9) {
                    0 => "today".to_owned(),
                    1 => format!("tag:{}", self.random.handle()),
                    2 => format!("event:{}", self.random.handle()),
                    3..=5 => format!("tag:{}", self.random.pick(&self.tags)),
                    6..=7 => format!("custom:{}", self.random.pick(&views)),
                    _ => format!("event:{}", self.random.pick(&self.events)),
                };
                Change::Pin(view, self.random.chance(60))
            }
        }
    }

    /// A change of what the detail view shows.
    fn of_details(&mut self) -> Change {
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
                let event = match self.random.chance(5) {
                    true => self.random.handle(),
                    false => self.random.pick(&self.events).clone(),
                };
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

    /// Any change.
    fn next(&mut self) -> Change {
        // Later the token has mostly expired.
        if self.was_delete && self.random.chance(60) {
            return Change::Undo(self.deletes - 1);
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
            80..=84 => Change::EndTimers,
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

/// Long random sequences of changes in a time zone, one for each seed: the same answers, errors, data, lists,
/// details, timers and completed tasks. `is_full` starts it close to the limits of open tasks
/// and tags.
async fn compare_sequences(
    pool: PgPool,
    seeds: std::ops::Range<u64>,
    start: (&'static str, &str),
    is_full: bool,
) {
    distinct_moments(&pool).await;
    let mut answers = BTreeMap::new();
    for seed in seeds {
        println!("seed {seed}");
        compare_sequence(&pool, seed, start, is_full, &mut answers).await;
    }
    println!("{answers:#?}");
    // Every kind of change must have succeeded at least once.
    for kind in ["Check", "Uncheck", "Delete", "Undo", "Actions", "Title"] {
        let done = format!("{kind} done");
        assert!(answers.contains_key(&done), "never {done}: {answers:?}");
    }
}

/// One of [`compare_sequences`]; counts the answers.
async fn compare_sequence(
    pool: &PgPool,
    seed: u64,
    start: (&'static str, &str),
    is_full: bool,
    answers: &mut BTreeMap<String, usize>,
) {
    let mut random = Random::new(seed);
    let (zone, local) = start;
    let when = When::at(pool, zone, local).await;
    fill(pool, &mut random, &when, 30).await;
    if is_full {
        let open = "SELECT count(*) FROM tasks WHERE completed_at IS NULL";
        let open: i64 = sqlx::query_scalar(open).fetch_one(pool).await.unwrap();
        add_tasks(pool, 498 - open, "filler", false, 3000).await;
        let tags = "SELECT count(*) FROM tags";
        let tags: i64 = sqlx::query_scalar(tags).fetch_one(pool).await.unwrap();
        add_tags(pool, 98 - tags, "filler", 9_000_000).await;
    }
    // In the app a rule only ends together with its task, and the removal of old tasks waits
    // a day after the start.
    sqlx::raw_sql(
        "UPDATE task_recurrence r SET active = true FROM tasks t
          WHERE t.id = r.task_id AND t.completed_at IS NULL;
         UPDATE instance SET cleanup_after = NULL, keep_completed = 'month';
         DELETE FROM deleted_tasks",
    )
    .execute(pool)
    .await
    .unwrap();
    let mut pair = Pair::in_zone(pool, zone).await;
    let calendar = Zone::named(zone).unwrap();
    let mut now = when.now;
    let mut was_delete = false;
    let steps = if is_full { 110 } else { 220 };
    for number in 0..steps {
        now += pause(&mut random);
        let book = pair.book();
        let mut changes = Changes {
            names: Names::of(&book),
            tags: sorted(book.tags.iter().map(|(_, tag)| &tag.name)),
            events: sorted(book.events.iter().map(|(_, event)| &event.name)),
            book,
            today: moment(now, &calendar).today(),
            number,
            deletes: pair.deletes(),
            was_delete,
            random: &mut random,
        };
        // First some actions and timers, so that the changes after them have something to do.
        let change = match number {
            0..25 => changes.of_details(),
            _ => changes.next(),
        };
        let answer = pair.run(&change, now).await;
        let kind = format!("{change:?}");
        let kind = kind.split('(').next().unwrap();
        was_delete = kind == "Delete" && answer.is_ok();
        let answer = answer.err().unwrap_or("done");
        *answers.entry(format!("{kind} {answer}")).or_default() += 1;
        if number % 20 == 19 {
            let book = pair.book();
            let events = sorted(book.events.iter().map(|(_, event)| &event.name));
            let event = random.pick(&events).clone();
            for view in ["all", "today", "tomorrow", &format!("event:{event}")] {
                pair.check(view, now).await;
            }
            let mut tasks = random.shuffled(&Names::of(&book).tasks);
            tasks.truncate(60);
            pair.check_details(&tasks, now).await;
        }
    }
}

/// [`compare_sequences`] in UTC.
#[sqlx::test]
async fn random_changes_have_the_same_result_in_utc(pool: PgPool) {
    compare_sequences(pool, 1000..1002, ("UTC", "2026-06-15 12:00:00"), false).await;
}

/// [`compare_sequences`] 14 hours before UTC, just after midnight.
#[sqlx::test]
async fn random_changes_have_the_same_result_far_east(pool: PgPool) {
    let start = ("Pacific/Kiritimati", "2026-06-15 00:05:00");
    compare_sequences(pool, 2000..2002, start, false).await;
}

/// [`compare_sequences`] 11 hours after UTC, just before midnight.
#[sqlx::test]
async fn random_changes_have_the_same_result_far_west(pool: PgPool) {
    let start = ("Pacific/Pago_Pago", "2026-01-30 23:58:00");
    compare_sequences(pool, 3000..3002, start, false).await;
}

/// [`compare_sequences`] over the end of summer time.
#[sqlx::test]
async fn random_changes_have_the_same_result_when_clocks_change(pool: PgPool) {
    let start = ("America/St_Johns", "2026-10-30 22:00:00");
    compare_sequences(pool, 4000..4002, start, false).await;
}

/// [`compare_sequences`] close to the limits.
#[sqlx::test]
async fn random_changes_have_the_same_result_at_the_limits(pool: PgPool) {
    let start = ("Europe/Stockholm", "2026-11-08 13:00:00");
    compare_sequences(pool, 5000..5002, start, true).await;
}

/// Adds `count` tasks called `{prefix} {i}`, one after the other from
/// `hours` hours before [`NOW`].
pub async fn add_tasks(pool: &PgPool, count: i64, prefix: &str, completed: bool, hours: i32) {
    sqlx::query(
        "INSERT INTO tasks (title, created_at, completed_at)
         SELECT $1 || ' ' || g, to_timestamp($3) - $5 * interval '1 hour' + g * interval '1 second',
                CASE WHEN $4 THEN to_timestamp($3) - interval '30 minutes' END
           FROM generate_series(1, $2::bigint) AS g",
    )
    .bind(prefix)
    .bind(count)
    .bind(NOW as f64)
    .bind(completed)
    .bind(hours)
    .execute(pool)
    .await
    .unwrap();
}

/// Adds `count` main tags called `{prefix}{i}`, created `ago` seconds before [`NOW`].
pub async fn add_tags(pool: &PgPool, count: i64, prefix: &str, ago: i64) {
    sqlx::query(
        "INSERT INTO tags (name, name_key, created_at)
         SELECT $1 || g, $1 || g, to_timestamp($3) FROM generate_series(1, $2::bigint) AS g",
    )
    .bind(prefix)
    .bind(count)
    .bind((NOW - ago) as f64)
    .execute(pool)
    .await
    .unwrap();
}

/// At most 500 active tasks, and that error comes after the one for all tasks.
#[sqlx::test]
async fn active_tasks_have_the_same_limit(pool: PgPool) {
    add_tasks(&pool, 498, "open", false, 3).await;
    add_tasks(&pool, 10, "done", true, 2).await;
    let mut pair = Pair::new(&pool).await;
    pair.run(&New::titled("499"), NOW).await.unwrap();
    let subtask = Change::Subtask("open 1".into(), "500".into());
    pair.run(&subtask, NOW).await.unwrap();
    assert_eq!(pair.run(&New::titled("501"), NOW).await, Err("task_limit"));
    let subtask = Change::Subtask("open 1".into(), "501".into());
    assert_eq!(pair.run(&subtask, NOW).await, Err("task_limit"));
    add_tasks(&pool, 1490, "more", true, 1).await;
    let mut pair = Pair::new(&pool).await;
    assert_eq!(pair.run(&New::titled("2001"), NOW).await, Err("task_total"));
    pair.check("all", NOW).await;
}

/// At most 2,000 tasks in all.
#[sqlx::test]
async fn all_tasks_have_the_same_limit(pool: PgPool) {
    add_tasks(&pool, 1998, "done", true, 2).await;
    let mut pair = Pair::new(&pool).await;
    pair.run(&New::titled("1999"), NOW).await.unwrap();
    pair.run(&New::titled("2000"), NOW).await.unwrap();
    assert_eq!(pair.run(&New::titled("2001"), NOW).await, Err("task_total"));
    let subtask = Change::Subtask("done 1".into(), "2001".into());
    assert_eq!(pair.run(&subtask, NOW).await, Err("task_total"));
}

/// At most 20 new tasks per minute, subtasks included; after exactly a minute there is
/// room again.
#[sqlx::test]
async fn new_tasks_per_minute_have_the_same_limit(pool: PgPool) {
    add_tasks(&pool, 1, "old", false, 1).await;
    let mut pair = Pair::new(&pool).await;
    pair.run(&New::titled("new 0"), NOW).await.unwrap();
    for i in 1..20 {
        let change = match i % 2 {
            0 => New::titled(format!("new {i}")),
            _ => Change::Subtask("old 1".into(), format!("new {i}")),
        };
        pair.run(&change, NOW + 1).await.unwrap();
    }
    for later in [1, 59] {
        let refused = pair.run(&New::titled("late"), NOW + later).await;
        assert_eq!(refused, Err("task_rate"));
    }
    pair.run(&New::titled("late 1"), NOW + 60).await.unwrap();
    let refused = pair.run(&New::titled("late 2"), NOW + 60).await;
    assert_eq!(refused, Err("task_rate"));
}

/// At most 100 tags, with the parents that a new sub tag needs; a refused task is not
/// created.
#[sqlx::test]
async fn tags_have_the_same_limit(pool: PgPool) {
    add_tasks(&pool, 1, "old", false, 1).await;
    add_tags(&pool, 97, "t", 3600).await;
    let mut pair = Pair::new(&pool).await;
    let refused = pair.run(&New::titled("x #p/q/r #s"), NOW).await;
    assert_eq!(refused, Err("tag_limit"));
    pair.check("all", NOW).await;
    pair.run(&New::titled("x #p/q/r #P/Q #T1"), NOW)
        .await
        .unwrap();
    for name in ["s", "p/s", "s/t"] {
        let change = Change::AddTag("old 1".into(), name.into());
        assert_eq!(pair.run(&change, NOW).await, Err("tag_limit"));
    }
    pair.run(&Change::AddTag("old 1".into(), "P/q".into()), NOW)
        .await
        .unwrap();
    pair.check("all", NOW).await;
}

/// At most 20 new tags per minute, parents included; after exactly a minute there is room.
#[sqlx::test]
async fn new_tags_per_minute_have_the_same_limit(pool: PgPool) {
    add_tasks(&pool, 1, "old", false, 1).await;
    add_tags(&pool, 17, "t", 59).await;
    add_tags(&pool, 5, "u", 60).await;
    let mut pair = Pair::new(&pool).await;
    let add = |name: &str| Change::AddTag("old 1".into(), name.into());
    assert_eq!(
        pair.run(&New::titled("x #a/b #c/d"), NOW).await,
        Err("tag_rate")
    );
    pair.run(&New::titled("x #a/b #c"), NOW).await.unwrap();
    assert_eq!(pair.run(&add("d"), NOW).await, Err("tag_rate"));
    pair.run(&add("a/B"), NOW).await.unwrap();
    pair.run(&add("d"), NOW + 1).await.unwrap();
}

/// At most 10 tags on a task, whether by handle, by name or added later.
#[sqlx::test]
async fn tags_per_task_have_the_same_limit(pool: PgPool) {
    add_tags(&pool, 11, "t", 3600).await;
    let mut pair = Pair::new(&pool).await;
    let with = |title: &str, count: usize| {
        Change::Create(Box::new(New {
            title: title.into(),
            tags: (1..=count).map(|i| format!("t{i}")).collect(),
            ..New::default()
        }))
    };
    assert_eq!(pair.run(&with("a", 11), NOW).await, Err("tag_count"));
    assert_eq!(
        pair.run(&with("b #t9 #t10 #new", 8), NOW).await,
        Err("tag_count")
    );
    pair.run(&with("c #t9 #T1 #new", 8), NOW).await.unwrap();
    let add = |name: &str| Change::AddTag("c".into(), name.into());
    assert_eq!(pair.run(&add("t10"), NOW).await, Err("tag_count"));
    assert_eq!(pair.run(&add("new2"), NOW).await, Err("tag_count"));
    pair.run(&add("T9"), NOW).await.unwrap();
    pair.run(&Change::RemoveTag("c".into(), "new".into()), NOW)
        .await
        .unwrap();
    pair.run(&add("t10"), NOW).await.unwrap();
    pair.check("all", NOW).await;
}

/// At most 50 subtasks; connecting one again to its own parent is allowed. A full task is
/// no possible parent.
#[sqlx::test]
async fn subtasks_have_the_same_limit(pool: PgPool) {
    add_tasks(&pool, 60, "task", false, 1).await;
    let mut pair = Pair::new(&pool).await;
    let connect = |i: i64| Change::SetParent(format!("task {i}"), "task 1".into());
    for i in 2..=50 {
        pair.run(&connect(i), NOW).await.unwrap();
    }
    let subtask = Change::Subtask("task 1".into(), "fiftieth".into());
    pair.run(&subtask, NOW).await.unwrap();
    assert_eq!(pair.run(&connect(51), NOW).await, Err("subtask_limit"));
    let subtask = Change::Subtask("task 1".into(), "too many".into());
    assert_eq!(pair.run(&subtask, NOW).await, Err("subtask_limit"));
    let again = pair.run(&connect(2), NOW).await.unwrap();
    assert_eq!(again, "Some(\"task 1\")");
    let titles = |book: &Book, task: &str| {
        let found = book.parent_candidates(&Names::of(book).id(task)).unwrap();
        found.into_iter().map(|task| task.title).collect::<Vec<_>>()
    };
    assert!(!titles(&pair.book(), "task 51").contains(&"task 1".to_owned()));
    pair.run(&Change::SetParent("task 2".into(), String::new()), NOW)
        .await
        .unwrap();
    assert!(titles(&pair.book(), "task 51").contains(&"task 1".to_owned()));
    pair.check("all", NOW).await;
}

/// The other rules for connecting: not itself, one level, no repeating task.
#[sqlx::test]
async fn connections_are_refused_the_same_way(pool: PgPool) {
    add_tasks(&pool, 6, "task", false, 1).await;
    let mut pair = Pair::new(&pool).await;
    let set = |a: &str, b: &str| Change::SetParent(a.into(), b.into());
    pair.run(&set("task 2", "task 1"), NOW).await.unwrap();
    let repeating = Change::Create(Box::new(New {
        title: "repeating".into(),
        due: "2026-11-09".into(),
        recur: "monthly_first",
        ..New::default()
    }));
    pair.run(&repeating, NOW).await.unwrap();
    for (task, parent, code) in [
        ("task 1", "task 1", "subtask_self"),
        ("task 3", "task 2", "subtask_depth"),
        ("task 1", "task 3", "subtask_depth"),
        ("repeating", "task 3", "subtask_recur"),
        ("repeating", "task 2", "subtask_depth"),
        ("nothing", "task 3", "task_gone"),
        ("task 3", "nothing", "task_gone"),
    ] {
        assert_eq!(pair.run(&set(task, parent), NOW).await, Err(code), "{task}");
    }
    for (parent, code) in [("task 2", "subtask_depth"), ("nothing", "task_gone")] {
        let subtask = Change::Subtask(parent.into(), "x".into());
        assert_eq!(pair.run(&subtask, NOW).await, Err(code));
    }
    pair.run(&set("task 3", "repeating"), NOW).await.unwrap();
    pair.check("all", NOW).await;
}
