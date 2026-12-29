//! The same changes on the book and with SQL must have the same result: the same answer or
//! error, and the same data and lists afterwards. New records get other handles, so those
//! are compared by title or name.

use std::collections::{BTreeMap, BTreeSet};

use sqlx::PgPool;

use super::{
    super::{
        super::{
            error::TaskError,
            list, pin_store,
            recurrence::RecurFields,
            service::{InEvent, NewTask, create_in_event},
            subtask_store, tag_store,
            views::View,
        },
        Book,
        records::Task,
        zone::Zone,
    },
    NOW, book_of, mirror, moment,
    world::{Random, TAG_NAMES, When, fill},
};
use crate::{
    clock::{self, SECOND},
    storage::memory::Memory,
};

/// A change. Tasks, tags, views and events are named by title or name; a name that doesn't
/// exist is sent as it is, which is a malformed handle.
#[derive(Debug, Clone)]
enum Change {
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
    /// Pins or unpins `tag:<name>`, `custom:<name>`, `event:<name>` or a default view.
    Pin(String, bool),
}

/// The values of a new task.
#[derive(Debug, Clone, Default)]
struct New {
    title: String,
    due: String,
    start: String,
    tags: Vec<String>,
    recur: &'static str,
    weekday: &'static str,
    until: String,
    remind: &'static str,
    event: String,
    phase: &'static str,
}

impl New {
    /// A task with only a title.
    fn titled(title: impl Into<String>) -> Change {
        Change::Create(Box::new(Self {
            title: title.into(),
            ..Self::default()
        }))
    }
}

/// The handles of a book by title or name, and the other way around.
struct Names {
    ids: BTreeMap<String, String>,
    names: BTreeMap<String, String>,
}

impl Names {
    /// The names in `book`.
    fn of(book: &Book) -> Self {
        let tasks = book.tasks.iter().map(|(id, task)| (id, &task.title));
        let tags = book.tags.iter().map(|(id, tag)| (id, &tag.name));
        let views = book.views.iter().map(|(id, view)| (id, &view.name));
        let events = book.events.iter().map(|(id, event)| (id, &event.name));
        let all = tasks.chain(tags).chain(views).chain(events);
        let names: BTreeMap<String, String> = all
            .map(|(id, name)| (id.to_owned(), name.clone()))
            .collect();
        let ids: BTreeMap<_, _> = names
            .iter()
            .map(|(id, name)| (name.clone(), id.clone()))
            .collect();
        assert_eq!(ids.len(), names.len(), "the names must be different");
        Self { ids, names }
    }

    /// The handle of what is called `name`, or `name` itself.
    fn id(&self, name: &str) -> String {
        self.ids.get(name).cloned().unwrap_or(name.to_owned())
    }

    /// The name of the handle `id`.
    fn name(&self, id: &str) -> String {
        self.names.get(id).cloned().expect("a known handle")
    }

    /// `text` with every handle replaced by its name.
    fn readable(&self, text: &str) -> String {
        let replace = |text: String, (id, name): (&String, &String)| text.replace(id, name);
        self.names.iter().fold(text.to_owned(), replace)
    }

    /// The view named like `tag:<name>`.
    fn view(&self, name: &str) -> View {
        match name.split_once(':') {
            Some((kind, name)) => View::parse(&format!("{kind}:{}", self.id(name))),
            None => View::parse(name),
        }
    }
}

/// Everything in a book, readable and without what differs on purpose: handles, and the
/// microseconds between records created at the same moment.
fn contents(book: &Book) -> BTreeSet<String> {
    let names = Names::of(book);
    let named = |ids: &[String]| ids.iter().map(|id| names.name(id)).collect::<BTreeSet<_>>();
    let mut out = BTreeSet::new();
    for (_, task) in book.tasks.iter() {
        let phases = task
            .phases
            .iter()
            .map(|(event, phase)| (names.name(event), *phase));
        let task = Task {
            created_at: task.created_at / SECOND,
            parent: task.parent.as_ref().map(|parent| names.name(parent)),
            tags: named(&task.tags).into_iter().collect(),
            phases: phases.collect(),
            ..task.clone()
        };
        out.insert(format!("{task:?}"));
    }
    for (_, tag) in book.tags.iter() {
        let (at, pinned) = (tag.created_at / SECOND, tag.pinned_at.is_some());
        out.insert(format!("tag {} {at} {pinned}", tag.name));
    }
    let pins = |name: &str, pinned: Option<i64>| format!("{name} {}", pinned.is_some());
    out.extend(book.views.iter().map(|(_, v)| pins(&v.name, v.pinned_at)));
    out.extend(book.events.iter().map(|(_, e)| pins(&e.name, e.pinned_at)));
    out
}

/// The same data with and without SQL.
struct Pair<'a> {
    pool: &'a PgPool,
    saved: Memory,
}

impl<'a> Pair<'a> {
    /// The data that is in the test database now.
    async fn new(pool: &'a PgPool) -> Self {
        let saved = mirror(pool).await;
        Self { pool, saved }
    }

    /// The book as saved.
    fn book(&self) -> Book {
        Book::load(&self.saved).unwrap()
    }

    /// Runs `change` at `now` (seconds) on both, checks that the answers are the same and
    /// returns them: a readable text, or the error code.
    async fn run(&mut self, change: &Change, now: i64) -> Result<String, &'static str> {
        let sql_names = Names::of(&book_of(self.pool).await);
        let sql = with_sql(self.pool, &sql_names, change, now).await;
        let sql = match sql {
            Ok(text) => Ok(Names::of(&book_of(self.pool).await).readable(&text)),
            Err(error) => Err(error.code()),
        };
        let mut book = self.book();
        let names = Names::of(&book);
        let new = match with_book(&mut book, &names, change, now * SECOND) {
            Ok(text) => {
                book.save(&mut self.saved).unwrap();
                Ok(Names::of(&book).readable(&text))
            }
            Err(error) => Err(error.code()),
        };
        assert_eq!(sql, new, "{change:?} at {now}");
        sql
    }

    /// Checks that both have the same data and show the same for `view`.
    async fn check(&self, view: &str, now: i64) {
        let (old, new) = (book_of(self.pool).await, self.book());
        let (old_names, new_names) = (Names::of(&old), Names::of(&new));
        assert_eq!(contents(&old), contents(&new));
        let sql = list::list(self.pool, old_names.view(view), "UTC", Some(now));
        let sql = serde_json::to_string(&sql.await.unwrap()).unwrap();
        let book = new.list(&new_names.view(view), moment(now, &Zone::or_utc(None)));
        let book = serde_json::to_string(&book).unwrap();
        assert_eq!(
            old_names.readable(&sql),
            new_names.readable(&book),
            "{view}"
        );
    }
}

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
            recur: RecurFields {
                recur: $new.recur,
                weekday: $new.weekday,
                until: &$new.until,
                ..RecurFields::default()
            },
            remind: $new.remind,
        };
        let $in_event = InEvent {
            event: &event,
            phase: $new.phase,
        };
        $work
    }};
}

/// The change with SQL; the answer has handles.
async fn with_sql(
    pool: &PgPool,
    names: &Names,
    change: &Change,
    now: i64,
) -> Result<String, TaskError> {
    let id = |name: &str| names.id(name);
    let at = Some(now);
    Ok(match change {
        Change::Create(new) => {
            let task = with_new_task!(names, new, |task, in_event| {
                create_in_event(pool, &task, &in_event, at).await?
            });
            sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE id = $1")
                .bind(task)
                .fetch_one(pool)
                .await?
        }
        Change::AddTag(task, tag) => {
            format!(
                "{:?}",
                tag_store::add_task_tag(pool, &id(task), tag, at).await?
            )
        }
        Change::RemoveTag(task, tag) => {
            format!(
                "{:?}",
                tag_store::remove_task_tag(pool, &id(task), &id(tag)).await?
            )
        }
        Change::Subtask(parent, title) => {
            format!(
                "{:?}",
                subtask_store::create(pool, &id(parent), title, at).await?
            )
        }
        Change::SetParent(task, parent) => {
            format!(
                "{:?}",
                subtask_store::set_parent(pool, &id(task), &id(parent)).await?
            )
        }
        Change::Pin(view, pinned) => {
            pin_store::set_pinned(pool, &names.view(view), *pinned).await?;
            String::new()
        }
    })
}

/// The change on the book; the answer has handles.
fn with_book(
    book: &mut Book,
    names: &Names,
    change: &Change,
    now: i64,
) -> Result<String, TaskError> {
    let id = |name: &str| names.id(name);
    Ok(match change {
        Change::Create(new) => with_new_task!(names, new, |task, in_event| {
            book.create_task_in_event(&task, &in_event, now)?
        }),
        Change::AddTag(task, tag) => format!("{:?}", book.add_task_tag(&id(task), tag, now)?),
        Change::RemoveTag(task, tag) => format!("{:?}", book.remove_task_tag(&id(task), &id(tag))?),
        Change::Subtask(parent, title) => {
            format!("{:?}", book.create_subtask(&id(parent), title, now)?)
        }
        Change::SetParent(task, parent) => {
            format!("{:?}", book.set_parent(&id(task), &id(parent))?)
        }
        Change::Pin(view, pinned) => {
            // SQL always takes the real time here.
            book.set_pinned(&names.view(view), *pinned, clock::now())?;
            String::new()
        }
    })
}

/// A random change of what is in `book`, sometimes one that must be refused. The same for the
/// same seed: the names are in order, because the handles of new records are not.
fn random_change(random: &mut Random, book: &Book, number: i64) -> Change {
    fn sorted<'a>(names: impl Iterator<Item = &'a String>) -> Vec<String> {
        let mut names: Vec<String> = names.cloned().collect();
        names.sort();
        names
    }
    let names = sorted(book.tags.iter().map(|(_, tag)| &tag.name));
    let events = sorted(book.events.iter().map(|(_, event)| &event.name));
    let views = sorted(book.views.iter().map(|(_, view)| &view.name));
    let tasks = sorted(book.tasks.iter().map(|(_, task)| &task.title));
    let task = |random: &mut Random| match random.chance(4) {
        true => random.handle(),
        false => random.pick(&tasks).clone(),
    };
    // A tag as typed: a known name in some spelling, or a new one.
    let typed = |random: &mut Random| {
        let name = random.pick(&TAG_NAMES).to_string();
        match random.between(0, 9) {
            0..=5 => name,
            6 => name.to_uppercase(),
            7 => format!("new{}/Sub", random.between(0, 30)),
            8 => format!("new{}", random.between(0, 30)),
            _ => ["", "a//b", "a/b/c/d", "a b", &"x".repeat(31)][random.between(0, 4) as usize]
                .to_owned(),
        }
    };
    match random.between(0, 9) {
        0..=2 => {
            let mut title = format!("made {number}");
            for _ in 0..random.between(0, 3) {
                title += &format!(" #{}", typed(random));
            }
            let days = [
                "",
                "",
                "2026-06-14",
                "2026-06-15",
                "2026-06-16",
                "2026-02-30",
                "2101-01-01",
            ];
            let most = *random.pick(&[1, 1, 3, 11]);
            let tags = random.some(&names, most);
            let (recur, until) = *random.pick(&[
                ("", ""),
                ("", ""),
                ("weekly", ""),
                ("monthly_last", "2026-12-24"),
                ("", "2026-12-24"),
            ]);
            Change::Create(Box::new(New {
                title: if random.chance(5) {
                    "#a #b".to_owned()
                } else {
                    title
                },
                due: random.pick(&days).to_string(),
                start: random.pick(&["", "", "", "2026-06-15"]).to_string(),
                tags,
                recur,
                weekday: if recur == "weekly" { "15" } else { "" },
                until: until.to_owned(),
                remind: random.pick(&["", "", "08:30", "08:31"]),
                event: random.pick(&events).clone(),
                phase: random.pick(&["", "before", "start_day", "during", "after", "never"]),
            }))
        }
        3..=4 => Change::AddTag(task(random), typed(random)),
        5..=6 => {
            // Mostly a tag the task has, so that tags become unused.
            let task = task(random);
            let of_task = book.tasks.iter().find(|(_, t)| t.title == task);
            let on_task = of_task
                .map(|(id, _)| book.tags_of_task(id))
                .unwrap_or_default();
            let tag = match on_task.is_empty() || random.chance(10) {
                true => random.pick(&names).clone(),
                false => random.pick(&on_task).name.clone(),
            };
            Change::RemoveTag(task, tag)
        }
        7 => Change::Subtask(task(random), format!("made {number} #{}", typed(random))),
        8 => {
            let parent = match random.chance(70) {
                true => task(random),
                false => String::new(),
            };
            Change::SetParent(task(random), parent)
        }
        _ => {
            let view = match random.between(0, 9) {
                0 => "today".to_owned(),
                1 => format!("tag:{}", random.handle()),
                2 => format!("event:{}", random.handle()),
                3..=5 => format!("tag:{}", random.pick(&names)),
                6..=7 => format!("custom:{}", random.pick(&views)),
                _ => format!("event:{}", random.pick(&events)),
            };
            Change::Pin(view, random.chance(60))
        }
    }
}

/// Long random sequences of changes: the same answers, errors, data and lists.
///
/// The time never lies exactly a minute after an earlier change: records made at the same
/// moment are a microsecond apart in the book, so there they leave the limit per minute that
/// much later.
async fn compare_sequences(pool: PgPool, seeds: std::ops::Range<u64>) {
    let mut answers: BTreeMap<&str, usize> = BTreeMap::new();
    for seed in seeds {
        let mut random = Random::new(seed);
        let when = When::at(&pool, "UTC", "2026-06-15 12:00:00").await;
        fill(&pool, &mut random, &when, 30).await;
        let mut pair = Pair::new(&pool).await;
        let mut now = when.now;
        let mut used = BTreeSet::new();
        for number in 0..120 {
            now += random.between(0, 2);
            while used.contains(&(now - 60)) {
                now += 1;
            }
            used.insert(now);
            let change = random_change(&mut random, &pair.book(), number);
            let answer = pair.run(&change, now).await;
            *answers.entry(answer.err().unwrap_or("done")).or_default() += 1;
            if number % 10 == 0 {
                let book = pair.book();
                let events: Vec<_> = book.events.iter().map(|(_, e)| e.name.clone()).collect();
                pair.check("all", now).await;
                pair.check(&format!("event:{}", random.pick(&events)), now)
                    .await;
            }
        }
        pair.check("today", now).await;
    }
    // The changes that are refused must have been among them, too.
    for code in ["done", "task_gone", "tag_gone", "tag_count", "tag_name"] {
        assert!(answers.contains_key(code), "never {code}: {answers:?}");
    }
}

/// [`compare_sequences`], the first half.
#[sqlx::test]
async fn random_changes_have_the_same_result_1(pool: PgPool) {
    compare_sequences(pool, 100..104).await;
}

/// [`compare_sequences`], the second half.
#[sqlx::test]
async fn random_changes_have_the_same_result_2(pool: PgPool) {
    compare_sequences(pool, 200..204).await;
}

/// Adds `count` tasks called `{prefix} {i}`, one after the other from
/// `hours` hours before [`NOW`].
async fn add_tasks(pool: &PgPool, count: i64, prefix: &str, completed: bool, hours: i32) {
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
async fn add_tags(pool: &PgPool, count: i64, prefix: &str, ago: i64) {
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
