//! The book and the modules with SQL must read the same from the same data: every list, the
//! pane, autocomplete, possible parents and old events.

use std::collections::{BTreeMap, BTreeSet};

use sqlx::PgPool;

use super::{
    super::{
        super::{
            api::{TaskList, TaskView},
            error::TaskError,
            list, old_events,
            recurrence::add_days,
            subtask_store, tag_store,
            views::View,
        },
        Book,
        zone::Zone,
    },
    book_of, moment,
    world::{Random, TAG_NAMES, When, fill},
};

/// Local times to list at: ordinary ones, one second before and at midnight, around the
/// changes to and from summer time in Europe, America and none, and the ends of the dates a
/// task can have.
const TIMES: [&str; 12] = [
    "2026-11-08 12:00:00",
    "2026-11-08 23:59:59",
    "2026-11-09 00:00:00",
    "2026-10-25 02:30:00",
    "2026-10-25 23:59:59",
    "2026-11-01 01:30:00",
    "2027-03-14 03:00:00",
    "2027-03-28 00:00:00",
    "2027-03-28 23:59:59",
    "2028-02-29 23:59:59",
    "2000-01-01 00:00:00",
    "2100-12-31 23:59:59",
];

/// How often the compared lists showed each hard case, so that a test that compares nothing
/// is noticed.
#[derive(Default)]
struct Seen(BTreeMap<&'static str, usize>);

impl Seen {
    /// Counts the cases in one list; `all_events` is the number of events that exist.
    fn count(&mut self, list: &TaskList, all_events: usize) {
        let active = &list.active;
        let done = &list.completed;
        let mut add = |name, count| *self.0.entry(name).or_default() += count;
        add("active", active.len());
        add("completed", done.len());
        add(
            "active subtasks",
            active.iter().map(|t| t.subtasks.len()).sum(),
        );
        add(
            "completed subtasks",
            done.iter().map(|t| t.subtasks.len()).sum(),
        );
        add(
            "without their parent",
            active.iter().filter(|t| t.parent.is_some()).count(),
        );
        add(
            "in both lists",
            done.iter()
                .filter(|t| active.iter().any(|a| a.id == t.id))
                .count(),
        );
        add(
            "in a later phase",
            active
                .iter()
                .filter(|t| t.phase.as_deref().is_some_and(|phase| phase != "before"))
                .count(),
        );
        add("hidden events", all_events - list.events.len());
        add("sub tags", list.sub_tags.len());
        add("parent tag", list.parent_tag.iter().len());
        add("pinned", list.pinned.len());
        add("prefilled due date", list.prefill.due_date.iter().len());
        add("prefilled start date", list.prefill.start_date.iter().len());
    }

    /// Fails when a case was never seen.
    fn check(&self) {
        let never: Vec<_> = self.0.iter().filter(|(_, n)| **n == 0).collect();
        assert!(!self.0.is_empty() && never.is_empty(), "never: {never:?}");
    }
}

/// Every view of the data: the default ones, each tag, custom view and event, and handles
/// that name nothing or something else.
fn views(book: &Book, random: &mut Random) -> Vec<View> {
    let ids = |ids: Vec<&str>| ids.into_iter().map(str::to_owned).collect::<Vec<_>>();
    let tags = ids(book.tags.iter().map(|(id, _)| id).collect());
    let customs = ids(book.views.iter().map(|(id, _)| id).collect());
    let events = ids(book.events.iter().map(|(id, _)| id).collect());
    let mut views = View::DEFAULTS.to_vec();
    views.extend([
        View::Tag(random.handle()),
        View::Custom(random.handle()),
        View::Event(random.handle()),
        View::Tag(events[0].clone()),
        View::Custom(tags[0].clone()),
        View::Event(customs[0].clone()),
    ]);
    views.extend(tags.into_iter().map(View::Tag));
    views.extend(customs.into_iter().map(View::Custom));
    views.extend(events.into_iter().map(View::Event));
    views
}

/// Compares two lists part by part, so that a difference is easy to read.
fn assert_same(sql: &TaskList, book: &TaskList, place: &str) {
    let parts = [
        ("active", &sql.active, &book.active),
        ("completed", &sql.completed, &book.completed),
    ];
    for (part, sql, book) in parts {
        let titles = |rows: &[TaskView]| {
            let title = |row: &TaskView| {
                let subtasks: Vec<_> = row.subtasks.iter().map(|sub| &sub.title).collect();
                format!("{} {subtasks:?}", row.title)
            };
            rows.iter().map(title).collect::<Vec<_>>()
        };
        assert_eq!(titles(sql), titles(book), "titles of {part}, {place}");
        assert_eq!(sql, book, "{part}, {place}");
    }
    assert_eq!(sql, book, "{place}");
}

/// Lists every view of random data with both versions, at each of [`TIMES`] in `zone`.
async fn compare_lists(pool: &PgPool, zone: &'static str) {
    let calendar = Zone::named(zone).unwrap();
    let mut seen = Seen::default();
    for (at, local) in TIMES.iter().enumerate() {
        let when = When::at(pool, zone, local).await;
        let seed = when.now as u64 ^ (at as u64) << 40;
        let mut random = Random::new(seed);
        fill(pool, &mut random, &when, 60).await;
        let book = book_of(pool).await;
        for view in views(&book, &mut random) {
            let place = format!("seed {seed}, {zone}, {local}, {}", view.to_value());
            let sql = list::list(pool, view.clone(), when.zone, Some(when.now))
                .await
                .unwrap();
            let new = book.list(&view, moment(when.now, &calendar));
            assert_eq!(new.today, when.today.to_string(), "{place}");
            assert_same(&sql, &new, &place);
            seen.count(&sql, book.events.len());
        }
    }
    seen.check();
}

/// Every list in UTC.
#[sqlx::test]
async fn lists_are_the_same_in_utc(pool: PgPool) {
    compare_lists(&pool, "UTC").await;
}

/// Every list in Stockholm, with summer time.
#[sqlx::test]
async fn lists_are_the_same_in_stockholm(pool: PgPool) {
    compare_lists(&pool, "Europe/Stockholm").await;
}

/// Every list in New York, with summer time on other days.
#[sqlx::test]
async fn lists_are_the_same_in_new_york(pool: PgPool) {
    compare_lists(&pool, "America/New_York").await;
}

/// Every list on Kiritimati, 14 hours before UTC.
#[sqlx::test]
async fn lists_are_the_same_on_kiritimati(pool: PgPool) {
    compare_lists(&pool, "Pacific/Kiritimati").await;
}

/// Every list in Pago Pago, 11 hours after UTC.
#[sqlx::test]
async fn lists_are_the_same_in_pago_pago(pool: PgPool) {
    compare_lists(&pool, "Pacific/Pago_Pago").await;
}

/// Every list in Kathmandu, 5 hours and 45 minutes before UTC.
#[sqlx::test]
async fn lists_are_the_same_in_kathmandu(pool: PgPool) {
    compare_lists(&pool, "Asia/Kathmandu").await;
}

/// With more tasks than a list shows (500 rows, subtasks included) both cut it off at the
/// same place.
#[sqlx::test]
async fn long_lists_end_at_the_same_task(pool: PgPool) {
    let when = When::at(&pool, "UTC", "2026-11-08 12:00:00").await;
    let mut random = Random::new(7);
    fill(&pool, &mut random, &when, 1600).await;
    let book = book_of(&pool).await;
    for view in views(&book, &mut random) {
        let sql = list::list(&pool, view.clone(), "UTC", Some(when.now))
            .await
            .unwrap();
        let new = book.list(&view, moment(when.now, &Zone::or_utc(None)));
        assert_same(&sql, &new, &view.to_value());
        if view == View::All {
            let shown = |rows: &[_]| {
                let with_subtasks = |row: &TaskView| 1 + row.subtasks.len();
                rows.iter().map(with_subtasks).sum::<usize>()
            };
            // Subtasks shown with their parent take their own place, so the rows are fewer.
            assert!((400..=500).contains(&shown(&sql.active)));
            assert!((400..=500).contains(&shown(&sql.completed)));
        }
    }
}

/// Autocomplete, the possible parents of every task and the old events.
#[sqlx::test]
async fn other_reads_are_the_same(pool: PgPool) {
    let (mut hidden, mut parents, mut refused) = (0, 0, 0);
    for seed in 0..12 {
        let mut random = Random::new(seed);
        let when = When::at(&pool, "UTC", "2026-11-08 12:00:00").await;
        fill(&pool, &mut random, &when, 60).await;
        let book = book_of(&pool).await;

        let long = "ö".repeat(31);
        let mut prefixes = vec![
            "", "/", "a/", "A", "a/b/", "a/b/c/d", "%", "a%", "_", "a b", "#a",
        ];
        prefixes.extend([
            "ö",
            "Ö",
            "ΟΔΟ",
            "日",
            "zzz",
            "Str",
            "STRASSE",
            " a",
            long.as_str(),
        ]);
        prefixes.extend(TAG_NAMES);
        for prefix in prefixes {
            let sql = tag_store::search_tags(&pool, prefix).await.unwrap();
            assert_eq!(
                sql,
                book.search_tags(prefix),
                "seed {seed}, prefix {prefix}"
            );
        }

        let mut tasks: Vec<String> = book.tasks.iter().map(|(id, _)| id.to_owned()).collect();
        tasks.extend([random.handle(), "nonsense".to_owned(), String::new()]);
        tasks.push(tasks[0].to_uppercase());
        for task in tasks {
            let code = |e: TaskError| e.code();
            let sql = subtask_store::parent_candidates(&pool, &task).await;
            let sql = sql.map_err(code);
            let new = book.parent_candidates(&task).map_err(code);
            assert_eq!(sql, new, "seed {seed}, task {task}");
            match sql {
                Ok(found) => parents += found.len(),
                Err(_) => refused += 1,
            }
        }

        let mut conn = pool.acquire().await.unwrap();
        for days in -5..=5 {
            let day = add_days(when.today, days).unwrap();
            let sql = old_events::hidden(&mut conn, &day.to_string())
                .await
                .unwrap();
            let sql: Vec<String> = BTreeSet::from_iter(sql).into_iter().collect();
            let new: Vec<String> = book.old_events(day).into_iter().collect();
            assert_eq!(sql, new, "seed {seed}, {day}");
            hidden += sql.len();
        }
    }
    assert!(hidden > 0 && parents > 0 && refused > 0);
}
