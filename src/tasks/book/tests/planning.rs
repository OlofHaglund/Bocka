//! Views, events, templates, and renaming and deleting tags, at every limit and in the rare
//! cases that random changes seldom meet. [`super::pair`] makes the changes.

use std::collections::BTreeSet;

use super::{
    super::{
        super::{
            custom_views::{DateRange, MatchMode},
            phases::Phase,
            templates::SUBTASK_LINE,
            validation::parse_date,
        },
        new_handle,
        records::{CustomView, Event, EventTemplate, Task, TaskTemplate},
    },
    NOW,
    forms::{EventValues, PlanValues, TemplateValues, ViewValues},
    operations::{add_tags, add_tasks},
    pair::{Change, New, Steps},
};
use crate::clock::SECOND;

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

/// The time of creation of the record `number` of some, an hour before [`NOW`].
fn hour_ago(number: usize) -> i64 {
    (NOW - 3600 + number as i64) * SECOND
}

/// Adds `count` views called `v1` and so on.
fn add_views(owner: &mut Steps, count: usize) {
    owner.edit(|book| {
        let tag = book.tag_by_key("t1").unwrap().to_owned();
        for i in 1..=count {
            let view = CustomView {
                name: format!("v{i}"),
                mode: MatchMode::Any,
                start: DateRange::default(),
                due: DateRange::default(),
                window: None,
                tags: vec![tag.clone()],
                created_at: hour_ago(i),
                pinned_at: None,
            };
            book.views.insert(&new_handle("test", "").unwrap(), view);
        }
    });
}

/// Adds `count` events called `e1` and so on.
fn add_events(owner: &mut Steps, count: usize) {
    owner.edit(|book| {
        let tag = book.tag_by_key("t1").unwrap().to_owned();
        for i in 1..=count {
            let event = Event {
                name: format!("e{i}"),
                start: parse_date("2026-11-01").unwrap().unwrap(),
                end: parse_date("2026-11-02").unwrap().unwrap(),
                tags: vec![tag.clone()],
                paused: Vec::new(),
                created_at: hour_ago(i),
                pinned_at: None,
            };
            book.events.insert(&new_handle("test", "").unwrap(), event);
        }
    });
}

/// Adds task and event templates called `old 1` and so on.
fn add_templates(owner: &mut Steps, for_tasks: usize, for_events: usize) {
    owner.edit(|book| {
        for i in 1..=for_tasks {
            let template = TaskTemplate {
                text: format!("old {i}"),
                description: None,
                due: None,
                start: None,
                remind_at: None,
                rule: None,
                subtasks: Vec::new(),
                created_at: hour_ago(i),
            };
            book.task_templates
                .insert(&new_handle("test", "").unwrap(), template);
        }
        for i in 1..=for_events {
            let template = EventTemplate {
                name: format!("old {i}"),
                length: None,
                tags: Vec::new(),
                paused: Vec::new(),
                lines: Vec::new(),
                created_at: hour_ago(i),
            };
            book.event_templates
                .insert(&new_handle("test", "").unwrap(), template);
        }
    });
}

/// An owner with the tag `t1`.
fn with_tag() -> Steps {
    let mut owner = Steps::new();
    add_tags(&mut owner, 1, "t", 9000);
    owner
}

/// The due date of a task as text.
fn due(owner: &Steps, task: &str) -> String {
    let day = owner.task(task).due;
    day.map_or(String::new(), |day| day.to_string())
}

/// The event called `name`.
fn event_of(owner: &Steps, name: &str) -> Event {
    let book = owner.book();
    let found = book.events.iter().find(|(_, event)| event.name == name);
    found.unwrap_or_else(|| panic!("no event {name}")).1.clone()
}

/// The phase of a task that is in one event with a phase.
fn phase(task: &Task) -> Option<Phase> {
    assert!(task.phases.len() < 2);
    task.phases.values().next().copied()
}

/// The names of all tags, in the order of the alphabet.
fn tags(owner: &Steps) -> Vec<String> {
    let book = owner.book();
    let mut names: Vec<String> = book.tags.iter().map(|(_, tag)| tag.name.clone()).collect();
    names.sort();
    names
}

/// At most 20 views and 100 events, each counted on its own. Changing one is still possible.
#[test]
fn views_and_events_have_the_same_limits() {
    let mut owner = with_tag();
    add_views(&mut owner, 19);
    add_events(&mut owner, 99);
    owner.done(view("a view"), NOW);
    assert_eq!(owner.run(&view("late"), NOW + 1), Err("view_limit"));
    owner.done(event("an event"), NOW + 2);
    assert_eq!(owner.run(&event("late"), NOW + 3), Err("event_limit"));
    // The limit comes before the name.
    assert_eq!(owner.run(&view("v1"), NOW + 4), Err("view_limit"));
    let change = Change::UpdateView("v1".into(), ViewValues::tagged("late", &["t1"]));
    owner.done(change, NOW + 5);
    owner.done(Change::DeleteView("v2".into()), NOW + 6);
    owner.done(view("v2"), NOW + 7);
    owner.check_dialogs(NOW + 8);
}

/// At most 5 new views and events per minute together; after exactly a minute there is room.
#[test]
fn views_and_events_per_minute_have_the_same_limit() {
    let mut owner = with_tag();
    owner.done(view("one"), NOW);
    for change in [event("two"), view("three"), event("four"), view("five")] {
        owner.done(change, NOW + 1);
    }
    for later in [1, 59] {
        assert_eq!(owner.run(&view("six"), NOW + later), Err("view_rate"));
        assert_eq!(owner.run(&event("six"), NOW + later), Err("view_rate"));
    }
    owner.done(event("six"), NOW + 60);
    assert_eq!(owner.run(&view("seven"), NOW + 60), Err("view_rate"));
}

/// At most 100 task templates and 20 event templates, each counted on its own; also for
/// "Save as template". Changing one is still possible.
#[test]
fn templates_have_the_same_limits() {
    let mut owner = with_tag();
    add_tasks(&mut owner, 1, "task", false, 1);
    add_events(&mut owner, 1);
    add_templates(&mut owner, 99, 19);
    let task = Change::SaveTask("task 1".into());
    owner.done(task.clone(), NOW);
    assert_eq!(owner.run(&task, NOW + 1), Err("template_limit"));
    let refused = owner.run(&template("x", ""), NOW + 1);
    assert_eq!(refused, Err("template_limit"));
    let from_event = Change::SaveEvent("e1".into());
    owner.done(from_event.clone(), NOW + 2);
    assert_eq!(owner.run(&from_event, NOW + 3), Err("template_limit"));
    let refused = owner.run(&plan("x", ""), NOW + 3);
    assert_eq!(refused, Err("template_limit"));

    let new = TemplateValues::new("changed", "a\nb");
    let change = Change::SaveTaskTemplate("tt:old 1".into(), new);
    owner.done(change, NOW + 4);
    let new = PlanValues::new("changed", &["t1"], "x");
    let change = Change::SaveEventTemplate("et:old 1".into(), new);
    owner.done(change, NOW + 4);
    owner.check_dialogs(NOW + 5);
}

/// At most 10 new templates of both kinds per minute; after exactly a minute there is room.
#[test]
fn templates_per_minute_have_the_same_limit() {
    let mut owner = with_tag();
    add_tasks(&mut owner, 1, "task", false, 1);
    owner.done(template("first", ""), NOW);
    for i in 1..10 {
        let change = match i % 2 {
            0 => template(&format!("t {i}"), ""),
            _ => plan(&format!("p {i}"), ""),
        };
        owner.done(change, NOW + 1);
    }
    for later in [1, 59] {
        for change in [
            template("x", ""),
            plan("x", ""),
            Change::SaveTask("task 1".into()),
        ] {
            let refused = owner.run(&change, NOW + later);
            assert_eq!(refused, Err("template_rate"), "{change:?}");
        }
    }
    owner.done(plan("last", ""), NOW + 60);
    let refused = owner.run(&template("x", ""), NOW + 60);
    assert_eq!(refused, Err("template_rate"));
}

/// The limits of tasks and tags hold for the tasks of an event template. Then nothing is
/// saved: no event, no first task and no new tag. The tasks don't count per minute.
#[test]
fn a_limit_in_an_event_template_saves_nothing() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 470, "open", false, 3);
    add_tags(&mut owner, 98, "t", 9000);
    let lines = |count: usize| vec!["1\tline"; count].join("\n");
    owner.done(plan("28", &lines(28)), NOW);
    owner.done(plan("2", &lines(2)), NOW);
    owner.done(plan("3", &lines(3)), NOW);
    owner.done(plan("tags", "1\tx #a\n2\ty #b\n3\tz #c"), NOW);

    owner.done(planned("full", DAYS, &["t1"], "28"), NOW + 1);
    assert_eq!(owner.book().active_tasks(), 498);
    let refused = owner.run(&planned("x", DAYS, &["t1"], "3"), NOW + 100);
    assert_eq!(refused, Err("task_limit"));
    assert_eq!(
        (owner.book().events.len(), owner.book().tasks.len()),
        (1, 498)
    );

    owner.done(Change::Delete("open 1".into()), NOW + 101);
    let refused = owner.run(&planned("x", DAYS, &["t1"], "tags"), NOW + 102);
    assert_eq!(refused, Err("tag_limit"));
    assert_eq!(
        (owner.book().events.len(), owner.book().tags.len()),
        (1, 98)
    );

    let ten: Vec<String> = (1..=10).map(|i| format!("t{i}")).collect();
    let ten: Vec<&str> = ten.iter().map(String::as_str).collect();
    let refused = owner.run(&planned("x", DAYS, &ten, "tags"), NOW + 103);
    assert_eq!(refused, Err("tag_count"));
    owner.done(planned("two", DAYS, &ten, "2"), NOW + 104);
    assert_eq!(owner.book().active_tasks(), 499);
}

/// The limit of new tags per minute holds for the tasks of an event template too.
#[test]
fn new_tags_in_an_event_template_count_per_minute() {
    let mut owner = with_tag();
    let lines: Vec<String> = (0..11).map(|i| format!("1\tx #n{i}/m")).collect();
    owner.done(plan("many", &lines.join("\n")), NOW);
    let refused = owner.run(&planned("x", DAYS, &["t1"], "many"), NOW);
    assert_eq!(refused, Err("tag_rate"));
    assert_eq!(tags(&owner), ["t1"]);
}

/// Views and events share their names, ignoring case, also outside ASCII. Each can keep its
/// own name in another case. Event templates have names of their own.
#[test]
fn names_are_taken_the_same_way() {
    let mut owner = with_tag();
    owner.done(view("Öppet hus"), NOW);
    owner.done(event("ΟΔΟΣ"), NOW);
    owner.done(plan("öppet hus", ""), NOW);
    let refused = owner.run(&plan(" ÖPPET HUS", ""), NOW);
    assert_eq!(refused, Err("template_name_taken"));
    for name in ["ÖPPET HUS", " öppet hus ", "οδος"] {
        for change in [view(name), event(name)] {
            let refused = owner.run(&change, NOW);
            assert_eq!(refused, Err("view_name_taken"), "{change:?}");
        }
    }
    // The small letter at the end of a word is another one than inside it.
    owner.done(view("οδοσ"), NOW);
    let to_view = |name: &str| ViewValues::tagged(name, &["t1"]);
    let to_event = |name: &str| EventValues::new(name, DAYS, &["t1"], &[]);
    let change = Change::UpdateView("Öppet hus".into(), to_view("οδος"));
    assert_eq!(owner.run(&change, NOW + 90), Err("view_name_taken"));
    let change = Change::UpdateEvent("ΟΔΟΣ".into(), to_event("ÖPPET hus"));
    assert_eq!(owner.run(&change, NOW + 90), Err("view_name_taken"));
    let change = Change::UpdateView("Öppet hus".into(), to_view("ÖPPET HUS"));
    owner.done(change, NOW + 91);
    let change = Change::UpdateEvent("ΟΔΟΣ".into(), to_event("Οδος"));
    owner.done(change, NOW + 91);
    let new = PlanValues::new("Öppet Hus", &["t1"], "");
    let change = Change::SaveEventTemplate("et:öppet hus".into(), new);
    owner.done(change, NOW + 91);
    // What is free again can be taken.
    owner.done(Change::DeleteEvent("Οδος".into()), NOW + 92);
    owner.done(view("οδος"), NOW + 92);
    owner.check_dialogs(NOW + 93);
}

/// A handle of another kind of record is not found.
#[test]
fn a_handle_of_another_kind_is_gone() {
    let mut owner = with_tag();
    add_tasks(&mut owner, 1, "task", false, 1);
    for change in [view("v"), event("e"), plan("p", ""), template("t", "")] {
        owner.done(change, NOW);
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
                let code = owner.run(&change, NOW + 1).unwrap_err();
                assert!(code.ends_with("_gone"), "{code}: {change:?}");
            }
        }
        let change = Change::DeleteTemplate(own_name);
        if !name.contains(':') {
            assert_eq!(owner.run(&change, NOW + 1), Err("template_gone"));
        }
    }
}

/// The due dates of an event template's tasks have to be from 2000 to 2100; one that isn't
/// refuses the event.
#[test]
fn template_dates_outside_the_calendar_are_refused() {
    let mut owner = with_tag();
    for (name, lines) in [
        ("before", "before\t1\tx"),
        ("after", "during\t0\ty\nafter\t0\tx"),
        ("inside", "before\t\ta\nstart_day\t0\tb\nduring\t365\tc"),
        ("far", "before\t365\tx"),
    ] {
        owner.done(plan(name, lines), NOW);
    }
    let (first, last) = (("2000-01-01", "2000-01-01"), ("2100-12-31", "2100-12-31"));
    for (period, name) in [(first, "before"), (last, "after"), (first, "far")] {
        let refused = owner.run(&planned("x", period, &["t1"], name), NOW);
        assert_eq!(refused, Err("date_range"), "{name}");
        assert!(owner.book().tasks.is_empty() && owner.book().events.is_empty());
    }
    owner.done(planned("last", last, &["t1"], "inside"), NOW);
    let days = ["a", "b", "c"].map(|task| due(&owner, task));
    assert_eq!(days, ["", "2100-12-31", "2100-12-31"]);
    owner.done(planned("first", first, &["t1"], "after"), NOW);
    assert_eq!(due(&owner, "x"), "2000-01-02");
    let year = ("2000-12-31", "2000-12-31");
    owner.done(planned("a year", year, &["t1"], "far"), NOW);
    assert_eq!(due(&owner, "x (2)"), "2000-01-01");
}

/// A day during the event is at most its last one, and a phase is stored with each task but
/// not for "before". Subtask lines belong to the task line before them and have no phase.
#[test]
fn template_lines_become_the_same_tasks() {
    let mut owner = with_tag();
    let lines = format!(
        "2\tpack #a\n{SUBTASK_LINE}\t\tsocks #a/b\n{SUBTASK_LINE}\t\tshoes\n\
         during\t1\tswim\nduring\t5\tdive\n{SUBTASK_LINE}\t\tmask\nafter\t0\tunpack\n\
         start_day\t0\tgo"
    );
    owner.done(plan("trip", &lines), NOW);
    let days = ("2026-11-20", "2026-11-22");
    owner.done(planned("Rome", days, &["t1"], "trip"), NOW);
    let book = owner.book();
    let parent = |name: &str| {
        let parent = owner.task(name).parent?;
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
        assert_eq!(due(&owner, task), day, "{task}");
        assert_eq!(phase(&owner.task(task)), in_phase, "{task}");
        assert_eq!(parent(task).as_deref(), of, "{task}");
    }
    assert_eq!(tags(&owner), ["a", "a/b", "t1"]);

    // And back to a template, the newest first, each with its subtasks.
    owner.done(Change::Check("shoes".into(), String::new(), true), NOW + 1);
    owner.done(
        Change::Check("swim".into(), "2026-11-21".into(), true),
        NOW + 1,
    );
    owner.done(Change::SaveEvent("Rome".into()), NOW + 2);
    let book = owner.book();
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
    let rows = owner.list("event:Rome", NOW + 2);
    // The checked ones are not among the open tasks.
    let expected = ["pack", "socks", "go", "dive", "mask", "unpack"];
    assert_eq!(
        BTreeSet::from_iter(&rows),
        BTreeSet::from_iter(&expected.map(String::from))
    );
    owner.check_dialogs(NOW + 2);
}

/// "Save as template": more than 50 lines, a text that gets too long with its tags, and an
/// event longer than a template may be are refused; days are at most 365.
#[test]
fn saving_as_a_template_is_refused_the_same_way() {
    let mut owner = Steps::new();
    add_tasks(&mut owner, 60, "task", false, 1);
    add_tags(&mut owner, 1, "t", 9000);
    owner.done(event("e"), NOW);
    for i in 1..=50 {
        let change = Change::AddTag(format!("task {i}"), "t1".into());
        owner.done(change, NOW);
    }
    owner.done(Change::SaveEvent("e".into()), NOW);
    let subtask = Change::SetParent("task 51".into(), "task 1".into());
    owner.done(subtask, NOW);
    owner.done(Change::DeleteTemplate("et:e".into()), NOW);
    let refused = owner.run(&Change::SaveEvent("e".into()), NOW);
    assert_eq!(refused, Err("template_tasks"));

    let long = "x".repeat(196);
    let with_tag = |title: &str| {
        Change::Create(Box::new(New {
            title: title.into(),
            tags: vec!["t1".into()],
            ..New::default()
        }))
    };
    owner.done(with_tag(&long), NOW + 90);
    owner.done(Change::SaveTask(long.clone()), NOW + 90);
    owner.done(with_tag(&format!("{long}y")), NOW + 91);
    let change = Change::SaveTask(format!("{long}y"));
    assert_eq!(owner.run(&change, NOW + 91), Err("template_text_long"));
    let subtask = Change::SetParent(format!("{long}y"), "task 60".into());
    owner.done(subtask, NOW + 92);
    let change = Change::SaveTask("task 60".into());
    assert_eq!(owner.run(&change, NOW + 92), Err("template_text_long"));
    // The text of a subtask over the limit can still be chosen, to be shortened.
    owner.check_dialogs(NOW + 92);

    for (name, end, expected) in [
        ("a year", "2025-01-01", Ok(())),
        ("too long", "2025-01-02", Err("template_length")),
    ] {
        let event = EventValues::new(name, ("2024-01-02", end), &["t2"], &[]);
        let add = Change::AddTag("task 59".into(), "t2".into());
        owner.done(add, NOW + 200);
        owner.done(Change::CreateEvent(event, String::new()), NOW + 200);
        let saved = owner.run(&Change::SaveEvent(name.into()), NOW + 200);
        assert_eq!(saved.map(|_| ()), expected, "{name}");
    }
}

/// The dates of a task template count from the day it is used, and one after 2100 is refused
/// with everything. The tasks per minute are looked at once for each use, but its subtasks
/// count for the next one.
#[test]
fn using_a_task_template_follows_the_same_rules() {
    let mut owner = with_tag();
    let mut new = TemplateValues::new("trip #a/b", "one #a\ntwo\nthree #c");
    new.task.due = "3".into();
    new.task.start = "1".into();
    new.task.remind = "08:30";
    new.description = "some text".into();
    owner.done(Change::SaveTaskTemplate(String::new(), new), NOW);
    let using = Change::UseTemplate("tt:trip #a/b".into());
    for _ in 0..4 {
        owner.done(using.clone(), NOW + 1);
    }
    for title in ["17", "18", "19"] {
        owner.done(New::titled(title), NOW + 1);
    }
    // Room for one more, and its subtasks come along.
    owner.done(using.clone(), NOW + 1);
    assert_eq!(owner.run(&using, NOW + 2), Err("task_rate"));
    assert_eq!(owner.book().tasks.len(), 23);
    assert_eq!(due(&owner, "trip"), "2026-11-11");
    assert_eq!(owner.task("three").parent, owner.task("one").parent);

    // 2100-12-29 12:00 UTC: three days later is outside.
    let end_of_time = 4_133_764_800;
    let refused = owner.run(&using, end_of_time);
    assert_eq!(refused, Err("date_range"));
    owner.done(using, end_of_time - 24 * 3600);
    assert_eq!(due(&owner, "trip (6)"), "2100-12-31");
}

/// Events that touch move the same task on, one after the other; without them it goes back.
#[test]
fn overlapping_events_move_a_task_out_and_back() {
    let mut owner = with_tag();
    owner.done(daily("run", "2026-11-09", ""), NOW);
    owner.done(pausing("a", DAYS, &["run"]), NOW);
    assert_eq!(due(&owner, "run"), "2026-11-11");
    owner.done(pausing("b", ("2026-11-10", "2026-11-13"), &["run"]), NOW);
    assert_eq!(due(&owner, "run"), "2026-11-14");
    // The end of one moves; then its pause goes, and it comes back with another period.
    let update = |period, pauses: &[&str]| {
        Change::UpdateEvent("b".into(), EventValues::new("b", period, &["t1"], pauses))
    };
    owner.done(update(("2026-11-11", "2026-11-11"), &["run"]), NOW + 1);
    assert_eq!(due(&owner, "run"), "2026-11-12");
    owner.done(update(("2026-11-11", "2026-11-11"), &[]), NOW + 2);
    assert_eq!(due(&owner, "run"), "2026-11-11");
    owner.done(update(("2026-11-11", "2026-11-20"), &["run"]), NOW + 3);
    assert_eq!(due(&owner, "run"), "2026-11-21");
    // Three days later the day it would have had is over.
    let later = NOW + 3 * 24 * 3600;
    owner.done(Change::DeleteEvent("b".into()), later);
    assert_eq!(due(&owner, "run"), "2026-11-11");
    owner.done(Change::DeleteEvent("a".into()), later);
    assert_eq!(due(&owner, "run"), "2026-11-11");
}

/// The first and last day belong to the period, the days next to it don't: for a new event and
/// for a changed one. The start date moves along.
#[test]
fn the_first_and_last_day_of_an_event_are_in_it() {
    let mut owner = with_tag();
    let days = [
        ("before", "2026-11-08", "2026-11-08"),
        ("first", "2026-11-09", "2026-11-11"),
        ("last", "2026-11-10", "2026-11-11"),
        ("after", "2026-11-11", "2026-11-11"),
    ];
    let names = days.map(|(name, ..)| name);
    // Keeps the tag when the event is deleted.
    owner.done(New::titled("other #t1"), NOW);
    for (name, day, _) in days {
        owner.done(daily(name, day, ""), NOW);
    }
    let dates = New {
        due: "2026-11-10".into(),
        start: "2026-11-07".into(),
        recur: "interval",
        n: "1",
        unit: "day",
        ..New::default()
    };
    owner.done(Change::Dates("last".into(), Box::new(dates)), NOW);
    owner.done(pausing("e", DAYS, &names), NOW);
    let moved = |owner: &Steps| names.map(|name| due(owner, name));
    let expected = days.map(|(.., day)| day.to_owned());
    assert_eq!(moved(&owner), expected);
    let start = owner.task("last").start.map(|day| day.to_string());
    assert_eq!(start.as_deref(), Some("2026-11-08"));

    owner.done(Change::DeleteEvent("e".into()), NOW);
    assert_eq!(moved(&owner), days.map(|(_, day, _)| day.to_owned()));
    let far = ("2026-12-01", "2026-12-02");
    owner.done(pausing("e", far, &names), NOW);
    let near = EventValues::new("e", DAYS, &["t1"], &names);
    owner.done(Change::UpdateEvent("e".into(), near), NOW);
    assert_eq!(moved(&owner), expected);
}

/// A task that has no date after the event stays where it is, and one that the owner put in
/// the period of another event isn't moved by this one.
#[test]
fn an_event_leaves_the_other_tasks_where_they_are() {
    let mut owner = with_tag();
    owner.done(daily("last", "2100-12-30", ""), NOW);
    let end = ("2100-12-30", "2100-12-31");
    owner.done(pausing("end", end, &["last"]), NOW);
    assert_eq!(due(&owner, "last"), "2100-12-30");

    owner.done(daily("run", "2026-11-20", ""), NOW);
    owner.done(pausing("a", DAYS, &["run"]), NOW);
    let into = New {
        due: "2026-11-09".into(),
        recur: "interval",
        n: "1",
        unit: "day",
        ..New::default()
    };
    owner.done(Change::Dates("run".into(), Box::new(into)), NOW);
    assert_eq!(due(&owner, "run"), "2026-11-09");
    let other = ("2026-11-15", "2026-11-16");
    owner.done(pausing("b", other, &["run"]), NOW);
    owner.done(Change::DeleteEvent("b".into()), NOW);
    assert_eq!(due(&owner, "run"), "2026-11-09");
}

/// A paused task that is completed is not in the event's dialog; its pause stays when the
/// event is saved, and is there again after an uncheck.
#[test]
fn a_hidden_pause_survives_a_change_of_the_event() {
    let mut owner = with_tag();
    owner.done(daily("run", "2026-11-09", "2026-11-09"), NOW);
    let days = ("2026-11-20", "2026-11-21");
    owner.done(pausing("e", days, &["run"]), NOW);
    let check = Change::Check("run".into(), "2026-11-09".into(), true);
    owner.done(check, NOW + 1);
    assert!(owner.task("run").completed_at.is_some());
    // It can't be chosen now.
    let chosen = EventValues::new("e", days, &["t1"], &["run"]);
    let change = Change::UpdateEvent("e".into(), chosen);
    assert_eq!(owner.run(&change, NOW + 2), Err("task_gone"));
    let none = EventValues::new("E", DAYS, &["t1"], &[]);
    owner.done(Change::UpdateEvent("e".into(), none), NOW + 2);
    owner.check_dialogs(NOW + 2);
    assert_eq!(event_of(&owner, "E").paused.len(), 1);
    owner.done(Change::Uncheck("run".into()), NOW + 3);
    owner.check_dialogs(NOW + 3);
    let none = EventValues::new("E", DAYS, &["t1"], &[]);
    owner.done(Change::UpdateEvent("E".into(), none), NOW + 4);
    assert!(event_of(&owner, "E").paused.is_empty());
}

/// Only old events are deleted: not one that is pinned, not over or has an open task. A
/// malformed handle or more than 100 refuse the whole request.
#[test]
fn only_old_events_are_deleted() {
    let mut owner = with_tag();
    let past = ("2026-11-01", "2026-11-07");
    for (name, period, tag) in [
        ("old", past, "t1"),
        ("pinned", past, "t1"),
        ("today", ("2026-11-01", "2026-11-08"), "t1"),
        ("busy", past, "a"),
    ] {
        if tag == "a" {
            owner.done(New::titled("open #a/b"), NOW);
        }
        let event = EventValues::new(name, period, &[tag], &[]);
        owner.done(Change::CreateEvent(event, String::new()), NOW);
    }
    owner.done(Change::Pin("event:pinned".into(), true), NOW);
    owner.check_dialogs(NOW);
    let delete = |names: &[&str]| {
        Change::DeleteOldEvents(names.iter().map(|name| name.to_string()).collect())
    };
    let refused = owner.run(&delete(&["old", "nothing"]), NOW);
    assert_eq!(refused, Err("view_gone"));
    let refused = owner.run(&delete(&["old"; 101]), NOW);
    assert_eq!(refused, Err("view_gone"));
    let unknown = "00000000-0000-4000-8000-000000000000";
    let all = ["old", "pinned", "today", "busy", "t1", unknown, "old"];
    assert_eq!(owner.done(delete(&all), NOW), "1");
    assert_eq!(owner.book().events.len(), 3);
    assert_eq!(owner.done(delete(&["busy"; 100]), NOW), "0");
    let check = Change::Check("open".into(), String::new(), true);
    owner.done(check, NOW);
    assert_eq!(owner.done(delete(&["busy"]), NOW), "1");
}

/// A deleted tag takes both events along that have only it, and the task they pause goes
/// back, past the one that stays; when its day is over, to today.
#[test]
fn a_deleted_tag_empties_two_events_that_pause_the_same_task() {
    for (later, expected) in [(0, "2026-11-09"), (4 * 24 * 3600, "2026-11-12")] {
        let mut owner = with_tag();
        owner.done(daily("run #a #b", "2026-11-09", ""), NOW);
        for (name, period, tags) in [
            ("one", DAYS, &["a"][..]),
            ("two", ("2026-11-11", "2026-11-12"), &["a"]),
            ("three", ("2026-11-13", "2026-11-14"), &["a", "b"]),
        ] {
            let event = EventValues::new(name, period, tags, &["run"]);
            owner.done(Change::CreateEvent(event, String::new()), NOW);
        }
        assert_eq!(due(&owner, "run"), "2026-11-15");
        for agreed in [&[][..], &["one"], &["two", "three", "run"]] {
            let refused = owner.run(&delete_tag("a", agreed), NOW + later);
            assert_eq!(refused, Err("tag_confirm"));
        }
        owner.done(delete_tag("a", &["one", "two"]), NOW + later);
        assert_eq!(due(&owner, "run"), expected);
        assert_eq!(owner.book().events.len(), 1);
        assert_eq!(event_of(&owner, "three").tags.len(), 1);
        owner.check_dialogs(NOW + later);
    }
}

/// Deleting a tag needs an agreement for each sub tag, view, event and event template that
/// goes; what has another condition stays without it, and an unused parent goes too.
#[test]
fn deleting_a_tag_needs_the_whole_agreement() {
    let mut owner = with_tag();
    owner.done(New::titled("one #a/b/c #a/b"), NOW);
    owner.done(New::titled("two #a/b/d"), NOW);
    let mut dated = ViewValues::tagged("dated", &["a/b"]);
    dated.due = ("2026-11-09".into(), String::new());
    owner.done(Change::CreateView(dated), NOW);
    let only = ViewValues::tagged("only", &["a/b", "a/b/c"]);
    owner.done(Change::CreateView(only), NOW);
    let only = PlanValues::new("only", &["a/b/d"], "go #a/b");
    owner.done(Change::SaveEventTemplate(String::new(), only), NOW);
    let both = PlanValues::new("both", &["a/b/d", "t1"], "");
    owner.done(Change::SaveEventTemplate(String::new(), both), NOW);
    let all = ["a/b/c", "a/b/d", "only", "et:only"];
    for missing in all {
        let agreed: Vec<&str> = all.into_iter().filter(|name| *name != missing).collect();
        let refused = owner.run(&delete_tag("a/b", &agreed), NOW);
        assert_eq!(refused, Err("tag_confirm"), "{missing}");
    }
    owner.done(delete_tag("a/b", &all), NOW);
    assert_eq!(tags(&owner), ["t1"]);
    assert_eq!(owner.book().views.len(), 1);
    assert_eq!(owner.book().event_templates.len(), 1);
    assert!(owner.task("one").tags.is_empty());
}

/// A new name may not make the name of a sub tag, or a text of a task template, its subtask,
/// an event template or an action too long, nor give one a wrong tag. Then nothing changes,
/// also not the names and texts before it.
#[test]
fn a_rename_that_makes_something_too_long_changes_nothing() {
    let mut owner = with_tag();
    let text = format!("{} #a", "x".repeat(196));
    let line =
        |text: &str| Change::SaveEventTemplate(String::new(), PlanValues::new("p", &["a"], text));
    let in_action = |trigger| {
        let action = format!("create_task\t\t{text}");
        Change::Actions("one".into(), trigger, action)
    };
    owner.done(New::titled("one #a"), NOW);
    owner.done(template("first #a", ""), NOW);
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
        owner.done(change.clone(), now);
        let refused = owner.run(&rename("a", "abc"), now);
        assert_eq!(refused, Err("tag_template"), "{change:?}");
        assert_eq!(tags(&owner), ["a", "t1"]);
        // As long as it may be.
        owner.done(rename("a", "ab"), now);
        owner.done(rename("ab", "A"), now);
        owner.done(rename("A", "a"), now);
        let undo = match (made, &change) {
            ("", Change::Actions(task, trigger, _)) => {
                Change::Actions(task.clone(), trigger, String::new())
            }
            ("tt:long", _) => Change::DeleteTemplate(format!("tt:{text}")),
            _ => Change::DeleteTemplate(made.into()),
        };
        owner.done(undo, now);
    }
    // The name of a sub tag may have 60 characters with its parents.
    let part = "y".repeat(28);
    let sub_tag = Change::AddTag("one".into(), format!("a/{part}/{part}"));
    owner.done(sub_tag, now);
    let refused = owner.run(&rename("a", "abc"), now);
    assert_eq!(refused, Err("tag_long"));
    owner.done(rename("a", "ab"), now);
    owner.done(rename("ab", "b"), now);
    for (name, code) in [("c/d", "tag_name"), ("", "tag_name"), ("T1", "tag_taken")] {
        assert_eq!(owner.run(&rename("b", name), now), Err(code), "{name}");
    }
}

/// The words of a tag and its sub tags change in every text, with the subtasks of task
/// templates, and similar words don't.
#[test]
fn a_rename_reaches_every_text() {
    let mut owner = with_tag();
    owner.done(New::titled("one #a/b"), NOW);
    owner.done(template("x #A #ab", "y #a/B\nz #b/a a#a\n#c w"), NOW);
    owner.done(plan("p", &format!("q #a\n{SUBTASK_LINE}\t\tr #a/b/c")), NOW);
    let actions = "create_task\t\ts #a/b".to_owned();
    owner.done(Change::Actions("one".into(), "completed", actions), NOW);
    owner.done(rename("a", "New"), NOW);
    let book = owner.book();
    let (_, saved) = book.task_templates.iter().next().unwrap();
    assert_eq!(saved.text, "x #New #ab");
    assert_eq!(saved.subtasks, ["y #New/B", "z #b/a a#a", "#c w"]);
    let (_, saved) = book.event_templates.iter().next().unwrap();
    let texts: Vec<&str> = saved.lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(texts, ["q #New", "r #New/b/c"]);
    assert_eq!(owner.task("one").actions[0].text, "s #New/b");
    owner.done(Change::UseTemplate("tt:x #New #ab".into()), NOW);
    assert_eq!(tags(&owner), ["New", "New/b", "ab", "b", "b/a", "c", "t1"]);
}

/// A tag that only an event template has stays; it goes with the template or when that loses
/// it, and so does an unused parent. The words in a task template keep no tag.
#[test]
fn a_tag_of_a_template_is_used() {
    let mut owner = with_tag();
    for name in ["one", "two"] {
        owner.done(New::titled("task #a/b"), NOW);
        let new = PlanValues::new(name, &["a/b"], "");
        owner.done(Change::SaveEventTemplate(String::new(), new), NOW);
    }
    owner.done(template("words #a/b", ""), NOW);
    owner.done(Change::Delete("task".into()), NOW);
    owner.done(Change::RemoveTag("task".into(), "a/b".into()), NOW);
    assert_eq!(tags(&owner), ["a", "a/b", "t1"]);
    let new = PlanValues::new("one", &["t1"], "");
    owner.done(Change::SaveEventTemplate("et:one".into(), new), NOW);
    assert_eq!(tags(&owner), ["a", "a/b", "t1"]);
    owner.done(Change::DeleteTemplate("et:two".into()), NOW);
    assert_eq!(tags(&owner), ["t1"]);
}

/// Nothing names what is gone: a task that comes back is only paused by the events that are
/// still there and has no phase in others, whatever was deleted or changed meanwhile.
#[test]
fn undo_after_events_and_templates_changed() {
    let mut owner = with_tag();
    owner.done(daily("run #a", "2026-11-20", ""), NOW);
    for name in ["gone", "stays", "other"] {
        let event = EventValues::new(name, DAYS, &["a", "t1"], &["run"]);
        owner.done(Change::CreateEvent(event, String::new()), NOW);
        let phase = Change::Phase("run".into(), name.into(), "after");
        owner.done(phase, NOW);
    }
    let mut pausing = PlanValues::new("plan", &["t1"], "");
    pausing.pauses = vec!["run".into()];
    owner.done(Change::SaveEventTemplate(String::new(), pausing), NOW);
    owner.done(Change::Delete("run".into()), NOW + 1);
    for (_, plan) in owner.book().event_templates.iter() {
        assert!(plan.paused.is_empty());
    }
    owner.done(Change::DeleteEvent("gone".into()), NOW + 2);
    let changed = EventValues::new("other", ("2026-11-19", "2026-11-21"), &["t1"], &[]);
    owner.done(Change::UpdateEvent("other".into(), changed), NOW + 2);
    owner.done(Change::Undo(0), NOW + 3);
    assert_eq!(owner.task("run").phases.len(), 2);
    assert_eq!(event_of(&owner, "stays").paused.len(), 1);
    for (_, plan) in owner.book().event_templates.iter() {
        assert_eq!(plan.paused.len(), 1, "the template pauses it again");
    }
    owner.check_dialogs(NOW + 3);

    // Deleting the tag takes the event along while the task is away.
    owner.done(New::titled("two #b"), NOW + 4);
    let only = EventValues::new("only", DAYS, &["b"], &["run"]);
    owner.done(Change::CreateEvent(only, String::new()), NOW + 4);
    owner.done(Change::Delete("run".into()), NOW + 5);
    owner.done(delete_tag("b", &["only"]), NOW + 6);
    owner.done(Change::Undo(1), NOW + 7);
    assert_eq!(owner.book().events.len(), 2);
}

/// Deleting an event forgets the phases of its tasks, also of one that isn't part of it any
/// more, and no other phases.
#[test]
fn a_deleted_event_leaves_no_phases() {
    let mut owner = with_tag();
    owner.done(New::titled("one #t1"), NOW);
    owner.done(New::titled("two #t1"), NOW);
    for name in ["a", "b"] {
        owner.done(event(name), NOW);
        for task in ["one", "two"] {
            let phase = Change::Phase(task.into(), name.into(), "during");
            owner.done(phase, NOW);
        }
    }
    owner.done(Change::RemoveTag("two".into(), "t1".into()), NOW);
    owner.done(Change::DeleteEvent("a".into()), NOW);
    assert_eq!(phase(&owner.task("one")), Some(Phase::During));
    assert_eq!(phase(&owner.task("two")), Some(Phase::During));
    owner.done(Change::DeleteEvent("b".into()), NOW);
    assert_eq!(phase(&owner.task("one")), None);
    assert_eq!(phase(&owner.task("two")), None);
}
