//! Views, events, templates, and renaming and deleting tags, at every limit and in the rare
//! cases that random changes seldom meet. Each change is made on the book and with SQL
//! ([`super::pair`]), which compares the answers and all data, also after an error.

use sqlx::{AssertSqlSafe, PgPool};

use super::{
    super::{
        super::{phases::Phase, templates::SUBTASK_LINE},
        records::{Event, Task},
    },
    NOW,
    forms::{EventValues, PlanValues, TemplateValues, ViewValues},
    operations::{add_tags, add_tasks},
    pair::{Change, New, Pair},
    world::distinct_moments,
};

/// The period of most events here, from the day after [`NOW`].
const DAYS: (&str, &str) = ("2026-11-09", "2026-11-10");

/// Creates a view that shows the tag `t1`.
fn view(name: &str) -> Change {
    Change::CreateView(ViewValues::tagged(name, &["t1"]))
}

/// Creates an event with the tag `t1`.
fn event(name: &str) -> Change {
    Change::CreateEvent(EventValues::new(name, DAYS, &["t1"], &[]), String::new())
}

/// Creates an event over `period` with the tag `t1` that pauses `pauses`.
fn pausing(name: &str, period: (&str, &str), pauses: &[&str]) -> Change {
    let event = EventValues::new(name, period, &["t1"], pauses);
    Change::CreateEvent(event, String::new())
}

/// Creates an event over `period` with `tags` from the event template `plan`.
fn planned(name: &str, period: (&str, &str), tags: &[&str], plan: &str) -> Change {
    let event = EventValues::new(name, period, tags, &[]);
    Change::CreateEvent(event, format!("et:{plan}"))
}

/// Saves a new event template with the tag `t1`.
fn plan(name: &str, lines: &str) -> Change {
    Change::SaveEventTemplate(String::new(), PlanValues::new(name, &["t1"], lines))
}

/// Saves a new task template.
fn template(text: &str, subtasks: &str) -> Change {
    Change::SaveTaskTemplate(String::new(), TemplateValues::new(text, subtasks))
}

/// A task due on `due` that repeats every day, until `until` unless that is empty.
fn daily(title: &str, due: &str, until: &str) -> Change {
    Change::Create(Box::new(New {
        title: title.into(),
        due: due.into(),
        recur: "interval",
        n: "1",
        unit: "day",
        until: until.into(),
        ..New::default()
    }))
}

/// Renames a tag.
fn rename(tag: &str, new: &str) -> Change {
    Change::RenameTag(tag.into(), new.into())
}

/// Deletes a tag, and what is `agreed`.
fn delete_tag(tag: &str, agreed: &[&str]) -> Change {
    let agreed = agreed.iter().map(|name| name.to_string()).collect();
    Change::DeleteTag(tag.into(), agreed)
}

/// Adds `count` rows to a table of views, events or templates, an hour before [`NOW`].
async fn add(pool: &PgPool, table: &str, count: i64) {
    let (columns, values) = match table {
        "views" => ("name, name_key, match_mode", "'v' || g, 'v' || g, 'any'"),
        "events" => (
            "name, name_key, start_date, end_date",
            "'e' || g, 'e' || g, '2026-11-01'::date, '2026-11-02'::date",
        ),
        "task_templates" => ("text", "'old ' || g"),
        _ => ("name, name_key", "'old ' || g, 'old ' || g"),
    };
    let sql = format!(
        "INSERT INTO {table} (created_at, {columns})
         SELECT to_timestamp($1) - interval '1 hour' + g * interval '1 second', {values}
           FROM generate_series(1, $2::bigint) AS g"
    );
    sqlx::query(AssertSqlSafe(sql))
        .bind(NOW as f64)
        .bind(count)
        .execute(pool)
        .await
        .unwrap();
}

/// The two versions with the tag `t1`.
async fn with_tag(pool: &PgPool) -> Pair<'_> {
    distinct_moments(pool).await;
    add_tags(pool, 1, "t", 9000).await;
    Pair::new(pool).await
}

/// The due date of a task as text.
fn due(pair: &Pair<'_>, task: &str) -> String {
    let day = pair.task(task).due;
    day.map_or(String::new(), |day| day.to_string())
}

/// The event called `name`.
fn event_of(pair: &Pair<'_>, name: &str) -> Event {
    let book = pair.book();
    let found = book.events.iter().find(|(_, event)| event.name == name);
    found.unwrap_or_else(|| panic!("no event {name}")).1.clone()
}

/// The phase of a task that is in one event with a phase.
fn phase(task: &Task) -> Option<Phase> {
    assert!(task.phases.len() < 2);
    task.phases.values().next().copied()
}

/// The names of all tags, in the order of the alphabet.
fn tags(pair: &Pair<'_>) -> Vec<String> {
    let book = pair.book();
    let mut names: Vec<String> = book.tags.iter().map(|(_, tag)| tag.name.clone()).collect();
    names.sort();
    names
}

/// At most 20 views and 100 events, each counted on its own. Changing one is still possible.
#[sqlx::test]
async fn views_and_events_have_the_same_limits(pool: PgPool) {
    add(&pool, "views", 19).await;
    add(&pool, "events", 99).await;
    let mut pair = with_tag(&pool).await;
    pair.done(view("a view"), NOW).await;
    assert_eq!(pair.run(&view("late"), NOW + 1).await, Err("view_limit"));
    pair.done(event("an event"), NOW + 2).await;
    assert_eq!(pair.run(&event("late"), NOW + 3).await, Err("event_limit"));
    // The limit comes before the name.
    assert_eq!(pair.run(&view("v1"), NOW + 4).await, Err("view_limit"));
    let change = Change::UpdateView("v1".into(), ViewValues::tagged("late", &["t1"]));
    pair.done(change, NOW + 5).await;
    pair.done(Change::DeleteView("v2".into()), NOW + 6).await;
    pair.done(view("v2"), NOW + 7).await;
    pair.check_dialogs(NOW + 8).await;
}

/// At most 5 new views and events per minute together; after exactly a minute there is room.
#[sqlx::test]
async fn views_and_events_per_minute_have_the_same_limit(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    pair.done(view("one"), NOW).await;
    for change in [event("two"), view("three"), event("four"), view("five")] {
        pair.done(change, NOW + 1).await;
    }
    for later in [1, 59] {
        assert_eq!(pair.run(&view("six"), NOW + later).await, Err("view_rate"));
        assert_eq!(pair.run(&event("six"), NOW + later).await, Err("view_rate"));
    }
    pair.done(event("six"), NOW + 60).await;
    assert_eq!(pair.run(&view("seven"), NOW + 60).await, Err("view_rate"));
}

/// At most 100 task templates and 20 event templates, each counted on its own; also for
/// "Save as template". Changing one is still possible.
#[sqlx::test]
async fn templates_have_the_same_limits(pool: PgPool) {
    add_tasks(&pool, 1, "task", false, 1).await;
    add(&pool, "events", 1).await;
    sqlx::query("INSERT INTO tags (name, name_key, created_at) VALUES ('e', 'e', '2026-01-01')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO event_tags SELECT e.id, t.id FROM events e, tags t")
        .execute(&pool)
        .await
        .unwrap();
    add(&pool, "task_templates", 99).await;
    add(&pool, "event_templates", 19).await;
    let mut pair = with_tag(&pool).await;
    let task = Change::SaveTask("task 1".into());
    pair.done(task.clone(), NOW).await;
    assert_eq!(pair.run(&task, NOW + 1).await, Err("template_limit"));
    let refused = pair.run(&template("x", ""), NOW + 1).await;
    assert_eq!(refused, Err("template_limit"));
    let from_event = Change::SaveEvent("e1".into());
    pair.done(from_event.clone(), NOW + 2).await;
    assert_eq!(pair.run(&from_event, NOW + 3).await, Err("template_limit"));
    let refused = pair.run(&plan("x", ""), NOW + 3).await;
    assert_eq!(refused, Err("template_limit"));

    let new = TemplateValues::new("changed", "a\nb");
    let change = Change::SaveTaskTemplate("tt:old 1".into(), new);
    pair.done(change, NOW + 4).await;
    let new = PlanValues::new("changed", &["t1"], "x");
    let change = Change::SaveEventTemplate("et:old 1".into(), new);
    pair.done(change, NOW + 4).await;
    pair.check_dialogs(NOW + 5).await;
}

/// At most 10 new templates of both kinds per minute; after exactly a minute there is room.
#[sqlx::test]
async fn templates_per_minute_have_the_same_limit(pool: PgPool) {
    add_tasks(&pool, 1, "task", false, 1).await;
    let mut pair = with_tag(&pool).await;
    pair.done(template("first", ""), NOW).await;
    for i in 1..10 {
        let change = match i % 2 {
            0 => template(&format!("t {i}"), ""),
            _ => plan(&format!("p {i}"), ""),
        };
        pair.done(change, NOW + 1).await;
    }
    for later in [1, 59] {
        for change in [
            template("x", ""),
            plan("x", ""),
            Change::SaveTask("task 1".into()),
        ] {
            let refused = pair.run(&change, NOW + later).await;
            assert_eq!(refused, Err("template_rate"), "{change:?}");
        }
    }
    pair.done(plan("last", ""), NOW + 60).await;
    let refused = pair.run(&template("x", ""), NOW + 60).await;
    assert_eq!(refused, Err("template_rate"));
}

/// The limits of tasks and tags hold for the tasks of an event template. Then nothing is
/// saved: no event, no first task and no new tag. The tasks don't count per minute.
#[sqlx::test]
async fn a_limit_in_an_event_template_saves_nothing(pool: PgPool) {
    add_tasks(&pool, 470, "open", false, 3).await;
    add_tags(&pool, 98, "t", 9000).await;
    distinct_moments(&pool).await;
    let mut pair = Pair::new(&pool).await;
    let lines = |count: usize| vec!["1\tline"; count].join("\n");
    pair.done(plan("28", &lines(28)), NOW).await;
    pair.done(plan("2", &lines(2)), NOW).await;
    pair.done(plan("3", &lines(3)), NOW).await;
    pair.done(plan("tags", "1\tx #a\n2\ty #b\n3\tz #c"), NOW)
        .await;

    pair.done(planned("full", DAYS, &["t1"], "28"), NOW + 1)
        .await;
    assert_eq!(pair.book().active_tasks(), 498);
    let refused = pair.run(&planned("x", DAYS, &["t1"], "3"), NOW + 100).await;
    assert_eq!(refused, Err("task_limit"));
    assert_eq!(
        (pair.book().events.len(), pair.book().tasks.len()),
        (1, 498)
    );

    pair.done(Change::Delete("open 1".into()), NOW + 101).await;
    let refused = pair
        .run(&planned("x", DAYS, &["t1"], "tags"), NOW + 102)
        .await;
    assert_eq!(refused, Err("tag_limit"));
    assert_eq!((pair.book().events.len(), pair.book().tags.len()), (1, 98));

    let ten: Vec<String> = (1..=10).map(|i| format!("t{i}")).collect();
    let ten: Vec<&str> = ten.iter().map(String::as_str).collect();
    let refused = pair.run(&planned("x", DAYS, &ten, "tags"), NOW + 103).await;
    assert_eq!(refused, Err("tag_count"));
    pair.done(planned("two", DAYS, &ten, "2"), NOW + 104).await;
    assert_eq!(pair.book().active_tasks(), 499);
}

/// The limit of new tags per minute holds for the tasks of an event template too.
#[sqlx::test]
async fn new_tags_in_an_event_template_count_per_minute(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    let lines: Vec<String> = (0..11).map(|i| format!("1\tx #n{i}/m")).collect();
    pair.done(plan("many", &lines.join("\n")), NOW).await;
    let refused = pair.run(&planned("x", DAYS, &["t1"], "many"), NOW).await;
    assert_eq!(refused, Err("tag_rate"));
    assert_eq!(tags(&pair), ["t1"]);
}

/// Views and events share their names, ignoring case, also outside ASCII. Each can keep its
/// own name in another case. Event templates have names of their own.
#[sqlx::test]
async fn names_are_taken_the_same_way(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    pair.done(view("Öppet hus"), NOW).await;
    pair.done(event("ΟΔΟΣ"), NOW).await;
    pair.done(plan("öppet hus", ""), NOW).await;
    let refused = pair.run(&plan(" ÖPPET HUS", ""), NOW).await;
    assert_eq!(refused, Err("template_name_taken"));
    for name in ["ÖPPET HUS", " öppet hus ", "οδος"] {
        for change in [view(name), event(name)] {
            let refused = pair.run(&change, NOW).await;
            assert_eq!(refused, Err("view_name_taken"), "{change:?}");
        }
    }
    // The small letter at the end of a word is another one than inside it.
    pair.done(view("οδοσ"), NOW).await;
    let to_view = |name: &str| ViewValues::tagged(name, &["t1"]);
    let to_event = |name: &str| EventValues::new(name, DAYS, &["t1"], &[]);
    let change = Change::UpdateView("Öppet hus".into(), to_view("οδος"));
    assert_eq!(pair.run(&change, NOW + 90).await, Err("view_name_taken"));
    let change = Change::UpdateEvent("ΟΔΟΣ".into(), to_event("ÖPPET hus"));
    assert_eq!(pair.run(&change, NOW + 90).await, Err("view_name_taken"));
    let change = Change::UpdateView("Öppet hus".into(), to_view("ÖPPET HUS"));
    pair.done(change, NOW + 91).await;
    let change = Change::UpdateEvent("ΟΔΟΣ".into(), to_event("Οδος"));
    pair.done(change, NOW + 91).await;
    let new = PlanValues::new("Öppet Hus", &["t1"], "");
    let change = Change::SaveEventTemplate("et:öppet hus".into(), new);
    pair.done(change, NOW + 91).await;
    // What is free again can be taken.
    pair.done(Change::DeleteEvent("Οδος".into()), NOW + 92)
        .await;
    pair.done(view("οδος"), NOW + 92).await;
    pair.check_dialogs(NOW + 93).await;
}

/// A handle of another kind of record is not found.
#[sqlx::test]
async fn a_handle_of_another_kind_is_gone(pool: PgPool) {
    add_tasks(&pool, 1, "task", false, 1).await;
    let mut pair = with_tag(&pool).await;
    for change in [view("v"), event("e"), plan("p", ""), template("t", "")] {
        pair.done(change, NOW).await;
    }
    for name in ["task 1", "t1", "v", "e", "et:p", "tt:t", "nothing"] {
        let to_view = ViewValues::tagged("new", &["t1"]);
        let to_event = EventValues::new("new", DAYS, &["t1"], &[]);
        let to_plan = PlanValues::new("new", &["t1"], "");
        let own_name = name.to_owned();
        let changes = [
            ("v", Change::UpdateView(own_name.clone(), to_view)),
            ("v", Change::DeleteView(own_name.clone())),
            ("e", Change::UpdateEvent(own_name.clone(), to_event)),
            ("e", Change::DeleteEvent(own_name.clone())),
            ("e", Change::SaveEvent(own_name.clone())),
            ("et:p", planned("new", DAYS, &["t1"], "")),
            ("et:p", Change::SaveEventTemplate(own_name.clone(), to_plan)),
            ("tt:t", Change::UseTemplate(own_name.clone())),
            (
                "tt:t",
                Change::SaveTaskTemplate(own_name.clone(), TemplateValues::new("new", "")),
            ),
            ("task 1", Change::SaveTask(own_name.clone())),
            ("t1", rename(name, "new")),
            ("t1", delete_tag(name, &[])),
        ];
        for (kind, change) in changes {
            // The right kind is tested elsewhere.
            if kind != name {
                let code = pair.run(&change, NOW + 1).await.unwrap_err();
                assert!(code.ends_with("_gone"), "{code}: {change:?}");
            }
        }
        let change = Change::DeleteTemplate(own_name);
        if !name.contains(':') {
            assert_eq!(pair.run(&change, NOW + 1).await, Err("template_gone"));
        }
    }
}

/// The due dates of an event template's tasks have to be from 2000 to 2100; one that isn't
/// refuses the event.
#[sqlx::test]
async fn template_dates_outside_the_calendar_are_refused(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    for (name, lines) in [
        ("before", "before\t1\tx"),
        ("after", "during\t0\ty\nafter\t0\tx"),
        ("inside", "before\t\ta\nstart_day\t0\tb\nduring\t365\tc"),
        ("far", "before\t365\tx"),
    ] {
        pair.done(plan(name, lines), NOW).await;
    }
    let (first, last) = (("2000-01-01", "2000-01-01"), ("2100-12-31", "2100-12-31"));
    for (period, name) in [(first, "before"), (last, "after"), (first, "far")] {
        let refused = pair.run(&planned("x", period, &["t1"], name), NOW).await;
        assert_eq!(refused, Err("date_range"), "{name}");
        assert!(pair.book().tasks.is_empty() && pair.book().events.is_empty());
    }
    pair.done(planned("last", last, &["t1"], "inside"), NOW)
        .await;
    let days = ["a", "b", "c"].map(|task| due(&pair, task));
    assert_eq!(days, ["", "2100-12-31", "2100-12-31"]);
    pair.done(planned("first", first, &["t1"], "after"), NOW)
        .await;
    assert_eq!(due(&pair, "x"), "2000-01-02");
    let year = ("2000-12-31", "2000-12-31");
    pair.done(planned("a year", year, &["t1"], "far"), NOW)
        .await;
    assert_eq!(due(&pair, "x (2)"), "2000-01-01");
}

/// A day during the event is at most its last one, and a phase is stored with each task but
/// not for "before". Subtask lines belong to the task line before them and have no phase.
#[sqlx::test]
async fn template_lines_become_the_same_tasks(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    let lines = format!(
        "2\tpack #a\n{SUBTASK_LINE}\t\tsocks #a/b\n{SUBTASK_LINE}\t\tshoes\n\
         during\t1\tswim\nduring\t5\tdive\n{SUBTASK_LINE}\t\tmask\nafter\t0\tunpack\n\
         start_day\t0\tgo"
    );
    pair.done(plan("trip", &lines), NOW).await;
    let days = ("2026-11-20", "2026-11-22");
    pair.done(planned("Rome", days, &["t1"], "trip"), NOW).await;
    let book = pair.book();
    let parent = |name: &str| {
        let parent = pair.task(name).parent?;
        Some(book.tasks.get(&parent).unwrap().title.clone())
    };
    for (task, day, in_phase, of) in [
        ("pack", "2026-11-18", None, None),
        ("socks", "", None, Some("pack")),
        ("shoes", "", None, Some("pack")),
        ("swim", "2026-11-21", Some(Phase::During), None),
        ("dive", "2026-11-22", Some(Phase::During), None),
        ("mask", "", None, Some("dive")),
        ("unpack", "2026-11-23", Some(Phase::After), None),
        ("go", "2026-11-20", Some(Phase::StartDay), None),
    ] {
        assert_eq!(due(&pair, task), day, "{task}");
        assert_eq!(phase(&pair.task(task)), in_phase, "{task}");
        assert_eq!(parent(task).as_deref(), of, "{task}");
    }
    assert_eq!(tags(&pair), ["a", "a/b", "t1"]);

    // And back to a template, the newest first, each with its subtasks.
    pair.done(Change::Check("shoes".into(), String::new(), true), NOW + 1)
        .await;
    pair.done(
        Change::Check("swim".into(), "2026-11-21".into(), true),
        NOW + 1,
    )
    .await;
    pair.done(Change::SaveEvent("Rome".into()), NOW + 2).await;
    let book = pair.book();
    let (_, saved) = book
        .event_templates
        .iter()
        .find(|(_, plan)| plan.name == "Rome")
        .unwrap();
    let texts: Vec<&str> = saved.lines.iter().map(|line| line.text.as_str()).collect();
    let expected = [
        "go",
        "unpack",
        "dive",
        "mask",
        "pack #a",
        "socks #a/b",
        "shoes",
    ];
    assert_eq!((texts, saved.length), (expected.to_vec(), Some(3)));
    pair.check("event:Rome", NOW + 2).await;
    pair.check_dialogs(NOW + 2).await;
}

/// "Save as template": more than 50 lines, a text that gets too long with its tags, and an
/// event longer than a template may be are refused; days are at most 365.
#[sqlx::test]
async fn saving_as_a_template_is_refused_the_same_way(pool: PgPool) {
    add_tasks(&pool, 60, "task", false, 1).await;
    add_tags(&pool, 1, "t", 9000).await;
    distinct_moments(&pool).await;
    let mut pair = Pair::new(&pool).await;
    pair.done(event("e"), NOW).await;
    for i in 1..=50 {
        let change = Change::AddTag(format!("task {i}"), "t1".into());
        pair.done(change, NOW).await;
    }
    pair.done(Change::SaveEvent("e".into()), NOW).await;
    let subtask = Change::SetParent("task 51".into(), "task 1".into());
    pair.done(subtask, NOW).await;
    pair.done(Change::DeleteTemplate("et:e".into()), NOW).await;
    let refused = pair.run(&Change::SaveEvent("e".into()), NOW).await;
    assert_eq!(refused, Err("template_tasks"));

    let long = "x".repeat(196);
    let with_tag = |title: &str| {
        Change::Create(Box::new(New {
            title: title.into(),
            tags: vec!["t1".into()],
            ..New::default()
        }))
    };
    pair.done(with_tag(&long), NOW + 90).await;
    pair.done(Change::SaveTask(long.clone()), NOW + 90).await;
    pair.done(with_tag(&format!("{long}y")), NOW + 91).await;
    let change = Change::SaveTask(format!("{long}y"));
    assert_eq!(pair.run(&change, NOW + 91).await, Err("template_text_long"));
    let subtask = Change::SetParent(format!("{long}y"), "task 60".into());
    pair.done(subtask, NOW + 92).await;
    let change = Change::SaveTask("task 60".into());
    assert_eq!(pair.run(&change, NOW + 92).await, Err("template_text_long"));
    // The text of a subtask over the limit can still be chosen, to be shortened.
    pair.check_dialogs(NOW + 92).await;

    for (name, end, expected) in [
        ("a year", "2025-01-01", Ok(())),
        ("too long", "2025-01-02", Err("template_length")),
    ] {
        let event = EventValues::new(name, ("2024-01-02", end), &["t2"], &[]);
        let add = Change::AddTag("task 59".into(), "t2".into());
        pair.done(add, NOW + 200).await;
        pair.done(Change::CreateEvent(event, String::new()), NOW + 200)
            .await;
        let saved = pair.run(&Change::SaveEvent(name.into()), NOW + 200).await;
        assert_eq!(saved.map(|_| ()), expected, "{name}");
    }
}

/// The dates of a task template count from the day it is used, and one after 2100 is refused
/// with everything. The tasks per minute are looked at once for each use, but its subtasks
/// count for the next one.
#[sqlx::test]
async fn using_a_task_template_follows_the_same_rules(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    let mut new = TemplateValues::new("trip #a/b", "one #a\ntwo\nthree #c");
    new.task.due = "3".into();
    new.task.start = "1".into();
    new.task.remind = "08:30";
    new.description = "some text".into();
    pair.done(Change::SaveTaskTemplate(String::new(), new), NOW)
        .await;
    let using = Change::UseTemplate("tt:trip #a/b".into());
    for _ in 0..4 {
        pair.done(using.clone(), NOW + 1).await;
    }
    for title in ["17", "18", "19"] {
        pair.done(New::titled(title), NOW + 1).await;
    }
    // Room for one more, and its subtasks come along.
    pair.done(using.clone(), NOW + 1).await;
    assert_eq!(pair.run(&using, NOW + 2).await, Err("task_rate"));
    assert_eq!(pair.book().tasks.len(), 23);
    assert_eq!(due(&pair, "trip"), "2026-11-11");
    assert_eq!(pair.task("three").parent, pair.task("one").parent);

    // 2100-12-29 12:00 UTC: three days later is outside.
    let end_of_time = 4_133_764_800;
    let refused = pair.run(&using, end_of_time).await;
    assert_eq!(refused, Err("date_range"));
    pair.done(using, end_of_time - 24 * 3600).await;
    assert_eq!(due(&pair, "trip (6)"), "2100-12-31");
}

/// Events that touch move the same task on, one after the other; without them it goes back.
#[sqlx::test]
async fn overlapping_events_move_a_task_out_and_back(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    pair.done(daily("run", "2026-11-09", ""), NOW).await;
    pair.done(pausing("a", DAYS, &["run"]), NOW).await;
    assert_eq!(due(&pair, "run"), "2026-11-11");
    pair.done(pausing("b", ("2026-11-10", "2026-11-13"), &["run"]), NOW)
        .await;
    assert_eq!(due(&pair, "run"), "2026-11-14");
    // The end of one moves; then its pause goes, and it comes back with another period.
    let update = |period, pauses: &[&str]| {
        Change::UpdateEvent("b".into(), EventValues::new("b", period, &["t1"], pauses))
    };
    pair.done(update(("2026-11-11", "2026-11-11"), &["run"]), NOW + 1)
        .await;
    assert_eq!(due(&pair, "run"), "2026-11-12");
    pair.done(update(("2026-11-11", "2026-11-11"), &[]), NOW + 2)
        .await;
    assert_eq!(due(&pair, "run"), "2026-11-11");
    pair.done(update(("2026-11-11", "2026-11-20"), &["run"]), NOW + 3)
        .await;
    assert_eq!(due(&pair, "run"), "2026-11-21");
    // Three days later the day it would have had is over.
    let later = NOW + 3 * 24 * 3600;
    pair.done(Change::DeleteEvent("b".into()), later).await;
    assert_eq!(due(&pair, "run"), "2026-11-11");
    pair.done(Change::DeleteEvent("a".into()), later).await;
    assert_eq!(due(&pair, "run"), "2026-11-11");
}

/// The first and last day belong to the period, the days next to it don't: for a new event and
/// for a changed one. The start date moves along.
#[sqlx::test]
async fn the_first_and_last_day_of_an_event_are_in_it(pool: PgPool) {
    let days = [
        ("before", "2026-11-08", "2026-11-08"),
        ("first", "2026-11-09", "2026-11-11"),
        ("last", "2026-11-10", "2026-11-11"),
        ("after", "2026-11-11", "2026-11-11"),
    ];
    let names = days.map(|(name, ..)| name);
    let mut pair = with_tag(&pool).await;
    // Keeps the tag when the event is deleted.
    pair.done(New::titled("other #t1"), NOW).await;
    for (name, day, _) in days {
        pair.done(daily(name, day, ""), NOW).await;
    }
    let dates = New {
        due: "2026-11-10".into(),
        start: "2026-11-07".into(),
        recur: "interval",
        n: "1",
        unit: "day",
        ..New::default()
    };
    pair.done(Change::Dates("last".into(), Box::new(dates)), NOW)
        .await;
    pair.done(pausing("e", DAYS, &names), NOW).await;
    let moved = |pair: &Pair<'_>| names.map(|name| due(pair, name));
    let expected = days.map(|(.., day)| day.to_owned());
    assert_eq!(moved(&pair), expected);
    let start = pair.task("last").start.map(|day| day.to_string());
    assert_eq!(start.as_deref(), Some("2026-11-08"));

    pair.done(Change::DeleteEvent("e".into()), NOW).await;
    assert_eq!(moved(&pair), days.map(|(_, day, _)| day.to_owned()));
    let far = ("2026-12-01", "2026-12-02");
    pair.done(pausing("e", far, &names), NOW).await;
    let near = EventValues::new("e", DAYS, &["t1"], &names);
    pair.done(Change::UpdateEvent("e".into(), near), NOW).await;
    assert_eq!(moved(&pair), expected);
}

/// A task that has no date after the event stays where it is, and one that the owner put in
/// the period of another event isn't moved by this one.
#[sqlx::test]
async fn an_event_leaves_the_other_tasks_where_they_are(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    pair.done(daily("last", "2100-12-30", ""), NOW).await;
    let end = ("2100-12-30", "2100-12-31");
    pair.done(pausing("end", end, &["last"]), NOW).await;
    assert_eq!(due(&pair, "last"), "2100-12-30");

    pair.done(daily("run", "2026-11-20", ""), NOW).await;
    pair.done(pausing("a", DAYS, &["run"]), NOW).await;
    let into = New {
        due: "2026-11-09".into(),
        recur: "interval",
        n: "1",
        unit: "day",
        ..New::default()
    };
    pair.done(Change::Dates("run".into(), Box::new(into)), NOW)
        .await;
    assert_eq!(due(&pair, "run"), "2026-11-09");
    let other = ("2026-11-15", "2026-11-16");
    pair.done(pausing("b", other, &["run"]), NOW).await;
    pair.done(Change::DeleteEvent("b".into()), NOW).await;
    assert_eq!(due(&pair, "run"), "2026-11-09");
}

/// A paused task that is completed is not in the event's dialog; its pause stays when the
/// event is saved, and is there again after an uncheck.
#[sqlx::test]
async fn a_hidden_pause_survives_a_change_of_the_event(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    pair.done(daily("run", "2026-11-09", "2026-11-09"), NOW)
        .await;
    let days = ("2026-11-20", "2026-11-21");
    pair.done(pausing("e", days, &["run"]), NOW).await;
    let check = Change::Check("run".into(), "2026-11-09".into(), true);
    pair.done(check, NOW + 1).await;
    assert!(pair.task("run").completed_at.is_some());
    // It can't be chosen now.
    let chosen = EventValues::new("e", days, &["t1"], &["run"]);
    let change = Change::UpdateEvent("e".into(), chosen);
    assert_eq!(pair.run(&change, NOW + 2).await, Err("task_gone"));
    let none = EventValues::new("E", DAYS, &["t1"], &[]);
    pair.done(Change::UpdateEvent("e".into(), none), NOW + 2)
        .await;
    pair.check_dialogs(NOW + 2).await;
    assert_eq!(event_of(&pair, "E").paused.len(), 1);
    pair.done(Change::Uncheck("run".into()), NOW + 3).await;
    pair.check_dialogs(NOW + 3).await;
    let none = EventValues::new("E", DAYS, &["t1"], &[]);
    pair.done(Change::UpdateEvent("E".into(), none), NOW + 4)
        .await;
    assert!(event_of(&pair, "E").paused.is_empty());
}

/// Only old events are deleted: not one that is pinned, not over or has an open task. A
/// malformed handle or more than 100 refuse the whole request.
#[sqlx::test]
async fn only_old_events_are_deleted(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    let past = ("2026-11-01", "2026-11-07");
    for (name, period, tag) in [
        ("old", past, "t1"),
        ("pinned", past, "t1"),
        ("today", ("2026-11-01", "2026-11-08"), "t1"),
        ("busy", past, "a"),
    ] {
        if tag == "a" {
            pair.done(New::titled("open #a/b"), NOW).await;
        }
        let event = EventValues::new(name, period, &[tag], &[]);
        pair.done(Change::CreateEvent(event, String::new()), NOW)
            .await;
    }
    pair.done(Change::Pin("event:pinned".into(), true), NOW)
        .await;
    pair.check_dialogs(NOW).await;
    let delete = |names: &[&str]| {
        Change::DeleteOldEvents(names.iter().map(|name| name.to_string()).collect())
    };
    let refused = pair.run(&delete(&["old", "nothing"]), NOW).await;
    assert_eq!(refused, Err("view_gone"));
    let refused = pair.run(&delete(&["old"; 101]), NOW).await;
    assert_eq!(refused, Err("view_gone"));
    let unknown = "00000000-0000-4000-8000-000000000000";
    let all = ["old", "pinned", "today", "busy", "t1", unknown, "old"];
    assert_eq!(pair.done(delete(&all), NOW).await, "1");
    assert_eq!(pair.book().events.len(), 3);
    assert_eq!(pair.done(delete(&["busy"; 100]), NOW).await, "0");
    let check = Change::Check("open".into(), String::new(), true);
    pair.done(check, NOW).await;
    assert_eq!(pair.done(delete(&["busy"]), NOW).await, "1");
}

/// A deleted tag takes both events along that have only it, and the task they pause goes
/// back, past the one that stays; when its day is over, to today.
#[sqlx::test]
async fn a_deleted_tag_empties_two_events_that_pause_the_same_task(pool: PgPool) {
    for (later, expected) in [(0, "2026-11-09"), (4 * 24 * 3600, "2026-11-12")] {
        sqlx::query("TRUNCATE tasks, events, tags CASCADE")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::raw_sql("DROP FUNCTION IF EXISTS distinct_moment CASCADE")
            .execute(&pool)
            .await
            .unwrap();
        let mut pair = with_tag(&pool).await;
        pair.done(daily("run #a #b", "2026-11-09", ""), NOW).await;
        for (name, period, tags) in [
            ("one", DAYS, &["a"][..]),
            ("two", ("2026-11-11", "2026-11-12"), &["a"]),
            ("three", ("2026-11-13", "2026-11-14"), &["a", "b"]),
        ] {
            let event = EventValues::new(name, period, tags, &["run"]);
            pair.done(Change::CreateEvent(event, String::new()), NOW)
                .await;
        }
        assert_eq!(due(&pair, "run"), "2026-11-15");
        for agreed in [&[][..], &["one"], &["two", "three", "run"]] {
            let refused = pair.run(&delete_tag("a", agreed), NOW + later).await;
            assert_eq!(refused, Err("tag_confirm"));
        }
        pair.done(delete_tag("a", &["one", "two"]), NOW + later)
            .await;
        assert_eq!(due(&pair, "run"), expected);
        assert_eq!(pair.book().events.len(), 1);
        assert_eq!(event_of(&pair, "three").tags.len(), 1);
        pair.check_dialogs(NOW + later).await;
    }
}

/// Deleting a tag needs an agreement for each sub tag, view, event and event template that
/// goes; what has another condition stays without it, and an unused parent goes too.
#[sqlx::test]
async fn deleting_a_tag_needs_the_whole_agreement(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    pair.done(New::titled("one #a/b/c #a/b"), NOW).await;
    pair.done(New::titled("two #a/b/d"), NOW).await;
    let mut dated = ViewValues::tagged("dated", &["a/b"]);
    dated.due = ("2026-11-09".into(), String::new());
    pair.done(Change::CreateView(dated), NOW).await;
    let only = ViewValues::tagged("only", &["a/b", "a/b/c"]);
    pair.done(Change::CreateView(only), NOW).await;
    let only = PlanValues::new("only", &["a/b/d"], "go #a/b");
    pair.done(Change::SaveEventTemplate(String::new(), only), NOW)
        .await;
    let both = PlanValues::new("both", &["a/b/d", "t1"], "");
    pair.done(Change::SaveEventTemplate(String::new(), both), NOW)
        .await;
    let all = ["a/b/c", "a/b/d", "only", "et:only"];
    for missing in all {
        let agreed: Vec<&str> = all.into_iter().filter(|name| *name != missing).collect();
        let refused = pair.run(&delete_tag("a/b", &agreed), NOW).await;
        assert_eq!(refused, Err("tag_confirm"), "{missing}");
    }
    pair.done(delete_tag("a/b", &all), NOW).await;
    assert_eq!(tags(&pair), ["t1"]);
    assert_eq!(pair.book().views.len(), 1);
    assert_eq!(pair.book().event_templates.len(), 1);
    assert!(pair.task("one").tags.is_empty());
}

/// A new name may not make the name of a sub tag, or a text of a task template, its subtask,
/// an event template or an action too long, nor give one a wrong tag. Then nothing changes,
/// also not the names and texts before it.
#[sqlx::test]
async fn a_rename_that_makes_something_too_long_changes_nothing(pool: PgPool) {
    let text = format!("{} #a", "x".repeat(196));
    let line =
        |text: &str| Change::SaveEventTemplate(String::new(), PlanValues::new("p", &["a"], text));
    let in_action = |trigger| {
        let action = format!("create_task\t\t{text}");
        Change::Actions("one".into(), trigger, action)
    };
    let mut pair = with_tag(&pool).await;
    pair.done(New::titled("one #a"), NOW).await;
    pair.done(template("first #a", ""), NOW).await;
    let cases = [
        (template(&text, ""), "tt:long"),
        (template("x", &format!("ok #a\n{text}")), "tt:x"),
        (line(&format!("ok #a\n{text}")), "et:p"),
        (line(&format!("ok #a\n{SUBTASK_LINE}\t\t{text}")), "et:p"),
        (in_action("completed"), ""),
        (in_action("timer_ended"), ""),
    ];
    let mut now = NOW;
    for (change, made) in cases {
        now += 100;
        pair.done(change.clone(), now).await;
        let refused = pair.run(&rename("a", "abc"), now).await;
        assert_eq!(refused, Err("tag_template"), "{change:?}");
        assert_eq!(tags(&pair), ["a", "t1"]);
        // As long as it may be.
        pair.done(rename("a", "ab"), now).await;
        pair.done(rename("ab", "A"), now).await;
        pair.done(rename("A", "a"), now).await;
        let undo = match (made, &change) {
            ("", Change::Actions(task, trigger, _)) => {
                Change::Actions(task.clone(), trigger, String::new())
            }
            ("tt:long", _) => Change::DeleteTemplate(format!("tt:{text}")),
            _ => Change::DeleteTemplate(made.into()),
        };
        pair.done(undo, now).await;
    }
    // The name of a sub tag may have 60 characters with its parents.
    let part = "y".repeat(28);
    let sub_tag = Change::AddTag("one".into(), format!("a/{part}/{part}"));
    pair.done(sub_tag, now).await;
    let refused = pair.run(&rename("a", "abc"), now).await;
    assert_eq!(refused, Err("tag_long"));
    pair.done(rename("a", "ab"), now).await;
    pair.done(rename("ab", "b"), now).await;
    for (name, code) in [("c/d", "tag_name"), ("", "tag_name"), ("T1", "tag_taken")] {
        assert_eq!(pair.run(&rename("b", name), now).await, Err(code), "{name}");
    }
}

/// The words of a tag and its sub tags change in every text, with the subtasks of task
/// templates, and similar words don't.
#[sqlx::test]
async fn a_rename_reaches_every_text(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    pair.done(New::titled("one #a/b"), NOW).await;
    pair.done(template("x #A #ab", "y #a/B\nz #b/a a#a\n#c w"), NOW)
        .await;
    pair.done(plan("p", &format!("q #a\n{SUBTASK_LINE}\t\tr #a/b/c")), NOW)
        .await;
    let actions = "create_task\t\ts #a/b".to_owned();
    pair.done(Change::Actions("one".into(), "completed", actions), NOW)
        .await;
    pair.done(rename("a", "New"), NOW).await;
    let book = pair.book();
    let (_, saved) = book.task_templates.iter().next().unwrap();
    assert_eq!(saved.text, "x #New #ab");
    assert_eq!(saved.subtasks, ["y #New/B", "z #b/a a#a", "#c w"]);
    let (_, saved) = book.event_templates.iter().next().unwrap();
    let texts: Vec<&str> = saved.lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(texts, ["q #New", "r #New/b/c"]);
    assert_eq!(pair.task("one").actions[0].text, "s #New/b");
    pair.done(Change::UseTemplate("tt:x #New #ab".into()), NOW)
        .await;
    assert_eq!(tags(&pair), ["New", "New/b", "ab", "b", "b/a", "c", "t1"]);
}

/// A tag that only an event template has stays; it goes with the template or when that loses
/// it, and so does an unused parent. The words in a task template keep no tag.
#[sqlx::test]
async fn a_tag_of_a_template_is_used(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    for name in ["one", "two"] {
        pair.done(New::titled("task #a/b"), NOW).await;
        let new = PlanValues::new(name, &["a/b"], "");
        pair.done(Change::SaveEventTemplate(String::new(), new), NOW)
            .await;
    }
    pair.done(template("words #a/b", ""), NOW).await;
    pair.done(Change::Delete("task".into()), NOW).await;
    pair.done(Change::RemoveTag("task".into(), "a/b".into()), NOW)
        .await;
    assert_eq!(tags(&pair), ["a", "a/b", "t1"]);
    let new = PlanValues::new("one", &["t1"], "");
    pair.done(Change::SaveEventTemplate("et:one".into(), new), NOW)
        .await;
    assert_eq!(tags(&pair), ["a", "a/b", "t1"]);
    pair.done(Change::DeleteTemplate("et:two".into()), NOW)
        .await;
    assert_eq!(tags(&pair), ["t1"]);
}

/// Nothing names what is gone: a task that comes back is only paused by the events that are
/// still there and has no phase in others, whatever was deleted or changed meanwhile.
#[sqlx::test]
async fn undo_after_events_and_templates_changed(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    pair.done(daily("run #a", "2026-11-20", ""), NOW).await;
    for name in ["gone", "stays", "other"] {
        let event = EventValues::new(name, DAYS, &["a", "t1"], &["run"]);
        pair.done(Change::CreateEvent(event, String::new()), NOW)
            .await;
        let phase = Change::Phase("run".into(), name.into(), "after");
        pair.done(phase, NOW).await;
    }
    let mut pausing = PlanValues::new("plan", &["t1"], "");
    pausing.pauses = vec!["run".into()];
    pair.done(Change::SaveEventTemplate(String::new(), pausing), NOW)
        .await;
    pair.done(Change::Delete("run".into()), NOW + 1).await;
    for (_, plan) in pair.book().event_templates.iter() {
        assert!(plan.paused.is_empty());
    }
    pair.done(Change::DeleteEvent("gone".into()), NOW + 2).await;
    let changed = EventValues::new("other", ("2026-11-19", "2026-11-21"), &["t1"], &[]);
    pair.done(Change::UpdateEvent("other".into(), changed), NOW + 2)
        .await;
    pair.done(Change::Undo(0), NOW + 3).await;
    assert_eq!(pair.task("run").phases.len(), 2);
    assert_eq!(event_of(&pair, "stays").paused.len(), 1);
    pair.check_dialogs(NOW + 3).await;

    // Deleting the tag takes the event along while the task is away.
    pair.done(New::titled("two #b"), NOW + 4).await;
    let only = EventValues::new("only", DAYS, &["b"], &["run"]);
    pair.done(Change::CreateEvent(only, String::new()), NOW + 4)
        .await;
    pair.done(Change::Delete("run".into()), NOW + 5).await;
    pair.done(delete_tag("b", &["only"]), NOW + 6).await;
    pair.done(Change::Undo(1), NOW + 7).await;
    assert_eq!(pair.book().events.len(), 2);
}

/// Deleting an event forgets the phases of its tasks, also of one that isn't part of it any
/// more, and no other phases.
#[sqlx::test]
async fn a_deleted_event_leaves_no_phases(pool: PgPool) {
    let mut pair = with_tag(&pool).await;
    pair.done(New::titled("one #t1"), NOW).await;
    pair.done(New::titled("two #t1"), NOW).await;
    for name in ["a", "b"] {
        pair.done(event(name), NOW).await;
        for task in ["one", "two"] {
            let phase = Change::Phase(task.into(), name.into(), "during");
            pair.done(phase, NOW).await;
        }
    }
    pair.done(Change::RemoveTag("two".into(), "t1".into()), NOW)
        .await;
    pair.done(Change::DeleteEvent("a".into()), NOW).await;
    assert_eq!(phase(&pair.task("one")), Some(Phase::During));
    assert_eq!(phase(&pair.task("two")), Some(Phase::During));
    pair.done(Change::DeleteEvent("b".into()), NOW).await;
    assert_eq!(phase(&pair.task("one")), None);
    assert_eq!(phase(&pair.task("two")), None);
}
