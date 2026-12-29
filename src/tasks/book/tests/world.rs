//! Random data for the comparisons with SQL: tasks, tags, views and events with what is
//! hard about them (dates around today, times around midnight, tags with similar names,
//! the ends of the date range). The same seed always gives the same data.

use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};

use super::super::super::{
    recurrence::{Rule, Unit, Weekdays, add_days},
    tags::{ancestor_names, name_key},
    validation::{CalDate, DATE_MAX, DATE_MIN, parse_date},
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

/// A moment in a time zone, with its day worked out by Postgres.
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
    /// The moment when the clocks in `zone` show `local`.
    pub async fn at(pool: &PgPool, zone: &'static str, local: &str) -> Self {
        let (now, today, midnight, next_midnight): (i64, String, i64, i64) = sqlx::query_as(
            "WITH c AS (SELECT $2::text::timestamp AT TIME ZONE $1 AS at,
                               ($2::text::timestamp AT TIME ZONE $1 AT TIME ZONE $1)::date AS day)
             SELECT extract(epoch FROM at)::bigint, day::text,
                    (extract(epoch FROM day::timestamp AT TIME ZONE $1) * 1000000)::bigint,
                    (extract(epoch FROM (day + 1)::timestamp AT TIME ZONE $1) * 1000000)::bigint
               FROM c",
        )
        .bind(zone)
        .bind(local)
        .fetch_one(pool)
        .await
        .unwrap();
        Self {
            zone,
            now,
            today: parse_date(&today).unwrap().unwrap(),
            midnight,
            next_midnight,
        }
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

/// A time as Postgres reads it.
pub fn time(at: i64) -> String {
    jiff::Timestamp::from_microsecond(at).unwrap().to_string()
}

/// Inserts rows given as JSON objects, which all have the same columns.
pub async fn insert(pool: &PgPool, table: &str, rows: Vec<Value>) {
    let Some(first) = rows.first().and_then(Value::as_object) else {
        return;
    };
    let columns: Vec<&str> = first.keys().map(String::as_str).collect();
    let columns = columns.join(", ");
    let sql = format!(
        "INSERT INTO {table} ({columns}) OVERRIDING SYSTEM VALUE
         SELECT {columns} FROM jsonb_populate_recordset(NULL::{table}, $1::text::jsonb)"
    );
    sqlx::query(AssertSqlSafe(sql))
        .bind(Value::from(rows).to_string())
        .execute(pool)
        .await
        .unwrap();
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
fn pinned(random: &mut Random, when: &When) -> Option<String> {
    let ago = random.between(0, 5) * SECOND;
    random
        .chance(30)
        .then(|| time(when.now * SECOND - DAY - ago))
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

/// The internal numbers of `count` rows: negative, so that the numbers the database gives to
/// rows added later are free, and in the order of creation as in the app.
fn numbers(count: usize) -> Vec<i64> {
    (0..count as i64).map(|i| i - 1_000_000).collect()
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

/// Replaces everything in the database with random data around `when`: `tasks` tasks, some
/// tags, 8 custom views and 10 events, but no templates.
pub async fn fill(pool: &PgPool, random: &mut Random, when: &When, tasks: usize) {
    sqlx::query("TRUNCATE tasks, tags, views, events, task_templates, event_templates CASCADE")
        .execute(pool)
        .await
        .unwrap();
    let names = tag_names(random);
    let tag_ids = numbers(names.len());
    let mut rows = Vec::new();
    for ((name, id), at) in names
        .iter()
        .zip(&tag_ids)
        .zip(created(random, when, names.len()))
    {
        let parent = ancestor_names(name).last().map(|parent| name_key(parent));
        let parent = parent.map(|key| names.iter().position(|n| name_key(n) == key).unwrap());
        rows.push(json!({
            "id": id, "public_id": random.handle(), "name": name, "name_key": name_key(name),
            "parent_id": parent.map(|at| tag_ids[at]), "created_at": time(at),
            "pinned_at": pinned(random, when),
        }));
    }
    insert(pool, "tags", rows).await;
    let (tasks, repeating) = fill_tasks(pool, random, when, tasks, &tag_ids).await;
    fill_views(pool, random, when, &tag_ids).await;
    fill_events(pool, random, when, &tag_ids, &tasks, &repeating).await;
}

/// Adds the tasks with their repeat rules and tags; returns the numbers of all and of those
/// that repeat. The number of a task is its time of creation, as in [`distinct_moments`].
async fn fill_tasks(
    pool: &PgPool,
    random: &mut Random,
    when: &When,
    count: usize,
    tags: &[i64],
) -> (Vec<i64>, Vec<i64>) {
    let ids = created(random, when, count);
    let rules = rules();
    let (mut tasks, mut repeats, mut links) = (Vec::new(), Vec::new(), Vec::new());
    let mut repeating = Vec::new();
    // A random third can have subtasks, which can be older than their parent.
    let order = random.shuffled(&ids);
    let (parents, others) = order.split_at(count / 3);
    for (number, id) in ids.iter().enumerate() {
        let today = when.today;
        let due = maybe_day(random, today, 75);
        let start = maybe_day(random, today, 40);
        let start = match (start, due) {
            (Some(start), Some(due)) => Some(start.min(due)),
            (start, _) => start,
        };
        let is_subtask = others.contains(id) && random.chance(40);
        let parent = is_subtask.then(|| *random.pick(parents));
        let anchor = due.filter(|_| !is_subtask && random.chance(45));
        let mut done = random.chance(40).then(|| completed(random, when));
        let mut last_done = random.chance(20).then(|| completed(random, when));
        if let Some(anchor) = anchor {
            let active = random.chance(75);
            if active {
                done = done.filter(|_| random.chance(10));
            }
            last_done = random.chance(75).then(|| completed(random, when));
            let spec = random.pick(&rules).to_spec();
            let moved = maybe_day(random, today, 10);
            let until = maybe_day(random, today, 40);
            let previous_due = maybe_day(random, today, 80);
            let previous_start = maybe_day(random, today, 40);
            let previous_start = previous_due.and_then(|due| Some(previous_start?.min(due)));
            repeating.push(*id);
            repeats.push(json!({
                "task_id": id, "kind": spec.kind, "n": spec.n, "unit": spec.unit,
                "weekday": spec.weekday, "month": spec.month, "day": spec.day,
                "anchor": anchor.to_string(), "active": active,
                "until": until.map(|day| day.to_string()),
                "prev_due_date": previous_due.map(|day| day.to_string()),
                "prev_start_date": previous_start.map(|day| day.to_string()),
                "unpaused_due_date": moved.map(|_| anchor.to_string()),
                "moved_due_date": moved.map(|day| day.to_string()),
            }));
        }
        let remind = due.filter(|_| random.chance(40));
        let hour = random.between(0, 23);
        tasks.push(json!({
            "id": id, "public_id": random.handle(), "title": format!("task {number}"),
            "description": random.chance(20).then_some("some *text*"),
            "due_date": due.map(|day| day.to_string()),
            "start_date": start.map(|day| day.to_string()),
            "remind_at": remind.map(|_| format!("{hour:02}:{:02}", 5 * (hour % 12))),
            "reminded_for": remind.filter(|_| random.chance(50)).map(|day| day.to_string()),
            "created_at": time(*id), "updated_at": time(*id),
            "completed_at": done.map(time), "last_completed_at": last_done.map(time),
            "parent_id": parent,
        }));
        let most = *random.pick(&[1, 2, 2, 10]);
        let linked = random.some(tags, most);
        links.extend(
            linked
                .iter()
                .map(|tag| json!({"task_id": id, "tag_id": tag})),
        );
    }
    insert(pool, "tasks", tasks).await;
    insert(pool, "task_recurrence", repeats).await;
    insert(pool, "task_tags", links).await;
    (ids, repeating)
}

/// Gives new records the times the book gives them: made at the same moment, they are
/// a microsecond apart. A task gets that time as its number too, so that one that was deleted
/// and brought back is again sorted where it was; with SQL alone it would come last among
/// tasks of the same moment. Both are accepted differences (`design/storage.md`).
pub async fn distinct_moments(pool: &PgPool) {
    sqlx::raw_sql(
        "CREATE FUNCTION distinct_moment() RETURNS trigger LANGUAGE plpgsql AS $$
         DECLARE taken boolean;
         BEGIN
             LOOP
                 EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I WHERE created_at = $1)',
                                TG_TABLE_NAME) INTO taken USING NEW.created_at;
                 EXIT WHEN NOT taken;
                 NEW.created_at := NEW.created_at + interval '1 microsecond';
             END LOOP;
             IF TG_TABLE_NAME = 'tasks' THEN
                 NEW.id := (extract(epoch FROM NEW.created_at) * 1000000)::bigint;
             END IF;
             RETURN NEW;
         END $$;
         CREATE TRIGGER distinct_moment BEFORE INSERT ON tasks
             FOR EACH ROW EXECUTE FUNCTION distinct_moment();
         CREATE TRIGGER distinct_moment BEFORE INSERT ON tags
             FOR EACH ROW EXECUTE FUNCTION distinct_moment();
         CREATE TRIGGER distinct_moment BEFORE INSERT ON views
             FOR EACH ROW EXECUTE FUNCTION distinct_moment();
         CREATE TRIGGER distinct_moment BEFORE INSERT ON events
             FOR EACH ROW EXECUTE FUNCTION distinct_moment();
         CREATE TRIGGER distinct_moment BEFORE INSERT ON task_templates
             FOR EACH ROW EXECUTE FUNCTION distinct_moment();
         CREATE TRIGGER distinct_moment BEFORE INSERT ON event_templates
             FOR EACH ROW EXECUTE FUNCTION distinct_moment();",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// Adds the custom views, also ones without any condition.
async fn fill_views(pool: &PgPool, random: &mut Random, when: &When, tags: &[i64]) {
    let (mut views, mut links) = (Vec::new(), Vec::new());
    let ids = numbers(8);
    let created = created(random, when, ids.len());
    for (id, at) in ids.iter().zip(created) {
        let (start_from, start_to) = range(random, when.today, 25);
        let (due_from, due_to) = range(random, when.today, 25);
        let days = *random.pick(&[1, 2, 4, 365]);
        let basis = random.chance(40).then(|| *random.pick(&["due", "start"]));
        let name = format!("View {}", id + 1_000_000);
        views.push(json!({
            "id": id, "public_id": random.handle(), "name": name, "name_key": name_key(&name),
            "match_mode": random.pick(&["all", "any"]), "created_at": time(at),
            "start_from": start_from.map(|day| day.to_string()),
            "start_to": start_to.map(|day| day.to_string()),
            "due_from": due_from.map(|day| day.to_string()),
            "due_to": due_to.map(|day| day.to_string()),
            "window_basis": basis, "window_days": basis.map(|_| days),
            "pinned_at": pinned(random, when),
        }));
        let most = *random.pick(&[0, 1, 2, 10]);
        let linked = random.some(tags, most);
        links.extend(
            linked
                .iter()
                .map(|tag| json!({"view_id": id, "tag_id": tag})),
        );
    }
    insert(pool, "views", views).await;
    insert(pool, "view_tags", links).await;
}

/// Adds the events with their tags, paused tasks and phases (also of tasks that are not
/// part of the event any more).
async fn fill_events(
    pool: &PgPool,
    random: &mut Random,
    when: &When,
    tags: &[i64],
    tasks: &[i64],
    repeating: &[i64],
) {
    let (mut events, mut links) = (Vec::new(), Vec::new());
    let (mut phases, mut pauses) = (Vec::new(), Vec::new());
    let ids = numbers(10);
    let mut created = created(random, when, ids.len());
    // Created today, so that some repeating tasks were checked before and some after.
    created[8] = when.midnight + SECOND;
    created[9] = when.midnight + SECOND + 1;
    for (id, at) in ids.iter().zip(created) {
        let first = day(random, when.today);
        let last = match random.between(0, 2) {
            0 => first,
            1 => day(random, when.today),
            _ => add_days(first, 2).unwrap(),
        };
        let (start, end) = (first.min(last), first.max(last).min(DATE_MAX));
        let name = format!("Event {}", id + 1_000_000);
        events.push(json!({
            "id": id, "public_id": random.handle(), "name": name, "name_key": name_key(&name),
            "start_date": start.to_string(), "end_date": end.to_string(),
            "created_at": time(at), "pinned_at": pinned(random, when),
        }));
        let linked = random.some(tags, 2);
        links.extend(
            linked
                .iter()
                .map(|tag| json!({"event_id": id, "tag_id": tag})),
        );
        for task in random.some(tasks, tasks.len()) {
            let phase = random.pick(&["start_day", "during", "after"]);
            phases.push(json!({"event_id": id, "task_id": task, "phase": phase}));
        }
        let paused = random.some(repeating, 3);
        pauses.extend(
            paused
                .iter()
                .map(|task| json!({"event_id": id, "task_id": task})),
        );
    }
    insert(pool, "events", events).await;
    insert(pool, "event_tags", links).await;
    insert(pool, "event_task_phases", phases).await;
    insert(pool, "event_pauses", pauses).await;
}
