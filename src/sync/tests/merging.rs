//! Two devices without a connection change things that belong together: what comes of it is
//! the same everywhere, nothing is lost that could be kept, and the rules hold.

use super::*;
use crate::backup::{self, check, format};

/// Both devices make the same new tag: there is one tag, on both tasks. What the second device
/// changed after that names its own handle of the tag, and still works: whether it goes in
/// the same request, in a later one, or after an answer that was lost.
#[tokio::test]
async fn the_same_new_tag_on_two_devices_is_one() {
    for way in ["same request", "later request", "lost answer", "waits"] {
        let (server, mut one, mut two) = two_devices(&[create("Old")]).await;
        one.done(create("Milk #food"), at(1));
        two.done(create("Bread #Food"), at(2));
        one.sync(&server, at(3)).await;
        let own = id_of(&two.book(), "Food");
        let old = task_id(&two.book(), "Old");
        if way == "later request" {
            let request = two.ask(at(4));
            let answer = server.answer(&request, at(4)).await;
            // These two are made while the first one is on its way.
            two.done(
                json!({"SetPinned": {"view": format!("tag:{own}"), "pinned": true}}),
                at(5),
            );
            two.done(create_view("Eat", &own), at(5));
            two.take(&request, answer, at(6));
        } else {
            if way == "lost answer" {
                let request = two.ask(at(4));
                server.answer(&request, at(4)).await;
            }
            two.done(
                json!({"SetPinned": {"view": format!("tag:{own}"), "pinned": true}}),
                at(5),
            );
            two.done(create_view("Eat", &own), at(5));
            if way == "waits" {
                // An answer to a request without the changes brings the other tag first.
                let mut request = two.ask(at(6));
                let ops = std::mem::take(&mut request.ops);
                let answer = server.answer(&request, at(6)).await;
                request.ops = ops;
                two.take(&request, answer, at(6));
                assert_eq!(tags_on(&two.book(), "Bread"), ["food"]);
            }
        }
        // The page names the tag as the device has it now.
        let now = task(&two.book(), "Bread").tags[0].clone();
        two.done(create_with("Tea", json!({"tags": now})), at(7));
        two.done(json!({"AddTaskTag": {"task": old, "name": "FOOD"}}), at(8));
        let book = settle(&server, &mut one, &mut two, at(10)).await;
        assert_eq!(book.tags.len(), 1, "{way}");
        let food = id_of(&book, "food");
        for title in ["Milk", "Bread", "Tea", "Old"] {
            assert_eq!(
                task(&book, title).tags,
                std::slice::from_ref(&food),
                "{way}: {title}"
            );
        }
        assert!(book.tags.get(&food).unwrap().pinned_at.is_some(), "{way}");
        let view = book.views.get(&id_of(&book, "Eat")).unwrap();
        assert_eq!(view.tags, std::slice::from_ref(&food), "{way}");
        assert_eq!(two.status().refused, [""; 0], "{way}");
    }
}

/// The same with sub tags, where both the tag and the one above it exist already.
#[tokio::test]
async fn the_same_new_sub_tag_on_two_devices_is_one() {
    let (server, mut one, mut two) = two_devices(&[]).await;
    one.done(create("Rake #home/garden"), at(1));
    two.done(create("Mow #Home #Home/Garden/lawn"), at(2));
    one.sync(&server, at(3)).await;
    let book = two.book();
    let (home, lawn) = (id_of(&book, "Home"), id_of(&book, "Home/Garden/lawn"));
    let request = two.ask(at(4));
    server.answer(&request, at(4)).await;
    let garden = id_of(&book, "Home/Garden");
    two.done(json!({"RenameTag": {"tag": garden, "name": "yard"}}), at(5));
    two.done(create_event("Open house", &home), at(6));
    two.done(json!({"RenameTag": {"tag": lawn, "name": "grass"}}), at(7));
    let book = settle(&server, &mut one, &mut two, at(8)).await;
    let mut names: Vec<&str> = book.tags.iter().map(|(_, t)| t.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["home", "home/yard", "home/yard/grass"]);
    assert_eq!(tags_on(&book, "Rake"), ["home/yard"]);
    assert_eq!(tags_on(&book, "Mow"), ["home", "home/yard/grass"]);
    let event = book.events.get(&id_of(&book, "Open house")).unwrap();
    assert_eq!(event.tags, [id_of(&book, "home")]);
    assert_eq!(two.status().refused, [""; 0]);
}

/// The server remembers a device's handles of tags only until the device knows the others.
#[tokio::test]
async fn known_handles_of_tags_are_forgotten() {
    let (server, mut one, mut two) = two_devices(&[]).await;
    one.done(create("Milk #food"), at(1));
    one.sync(&server, at(2)).await;
    two.done(create("Bread #food"), at(3));
    let id = two.status().device.unwrap();
    let request = two.ask(at(4));
    let answer = server.answer(&request, at(4)).await;
    assert_eq!(answer.aliases.len(), 1);
    let has_aliases = async || {
        let device = server.table("devices").await[&id].clone();
        !device.contains("\"aliases\":[]")
    };
    assert!(has_aliases().await);
    two.take(&request, answer, at(4));
    two.sync(&server, at(5)).await;
    assert!(!has_aliases().await);
}

/// The name of something of which each device can make only one more, how it is made (with the
/// number of the device), and the error when there are too many.
type Limit = (&'static str, fn(&Book, usize) -> Value, &'static str);

/// Below each limit by one, both devices add one. All is kept, on both; one more is refused on
/// a device; and a backup of it can be restored.
#[tokio::test]
async fn limits_that_are_passed_together_keep_everything() {
    let limits: [Limit; 8] = [
        (
            "open tasks",
            |_, n| create(&format!("new {n}")),
            "task_limit",
        ),
        (
            "tags",
            |b, n| json!({"AddTaskTag": {"task": task_id(b, "Milk"), "name": format!("new{n}")}}),
            "tag_limit",
        ),
        (
            "tags of a task",
            |b, n| json!({"AddTaskTag": {"task": task_id(b, "Milk"), "name": format!("spare{n}")}}),
            "tag_count",
        ),
        (
            "subtasks",
            |b, n| json!({"CreateSubtask": {"parent": task_id(b, "Milk"), "title": format!("new {n}")}}),
            "subtask_limit",
        ),
        (
            "views",
            |b, n| create_view(&format!("new {n}"), &id_of(b, "t0")),
            "view_limit",
        ),
        (
            "events",
            |b, n| create_event(&format!("new {n}"), &id_of(b, "t0")),
            "event_limit",
        ),
        (
            "templates",
            |_, n| create_template(&format!("new {n}")),
            "template_limit",
        ),
        (
            "plans",
            |b, n| create_plan(&format!("new {n}"), &id_of(b, "t0")),
            "template_limit",
        ),
    ];
    for (what, op, code) in limits {
        let (server, mut one, mut two) = two_devices(&[create("Milk #t0")]).await;
        let fill = move |book: &mut Book, now: Moment<'_>| {
            fill_up(book, what, now);
            Ok(())
        };
        server.change(at(-3600), fill).await.unwrap();
        one.sync(&server, at(0)).await;
        two.sync(&server, at(0)).await;
        let before = count(&server.book().await, what);
        one.done(op(&one.book(), 1), at(1));
        two.done(op(&two.book(), 2), at(2));
        // One device alone can't pass the limit.
        assert_eq!(one.refused(op(&one.book(), 3), at(3)), code, "{what}");
        let book = settle(&server, &mut one, &mut two, at(4)).await;
        assert_eq!(count(&book, what), before + 2, "{what}");
        assert_eq!(two.status().refused, [""; 0], "{what}");
        for device in [&mut one, &mut two] {
            assert_eq!(device.refused(op(&book, 3), at(200)), code, "{what}");
            // Everything else still works.
            device.done(describe(&task_id(&book, "Milk"), "text"), at(201));
        }

        let zone = Zone::named("UTC").unwrap();
        let now = Moment {
            at: at(300),
            calendar: &zone,
        };
        let file = backup::book::export(&book, now).unwrap().json;
        let checked = check::check(&format::parse(&file).unwrap(), at(300) / SECOND);
        let checked = checked.unwrap_or_else(|e| panic!("{what}: {e:?}"));
        let mut restored = Memory::default();
        backup::book::restore(&mut restored, &checked, now).unwrap();
        let restored = Book::load(&restored).unwrap();
        assert_eq!(count(&restored, what), before + 2, "{what}");
    }
}

/// How many there are of what [`fill_up`] adds.
fn count(book: &Book, what: &str) -> usize {
    let milk = task_id(book, "Milk");
    match what {
        "open tasks" => book.active_tasks(),
        "tags" => book.tags.len(),
        "tags of a task" => book.tasks.get(&milk).unwrap().tags.len(),
        "subtasks" => book.subtasks_of(&milk).len(),
        "views" => book.views.len(),
        "events" => book.events.len(),
        "templates" => book.task_templates.len(),
        "plans" => book.event_templates.len(),
        _ => unreachable!("{what}"),
    }
}

/// Adds records until there is room for one more.
fn fill_up(book: &mut Book, what: &str, now: Moment<'_>) {
    let most = match what {
        "open tasks" => 500,
        "tags" | "events" | "templates" => 100,
        "tags of a task" => 10,
        "subtasks" => 50,
        _ => 20,
    };
    let (milk, tag) = (task_id(book, "Milk"), id_of(book, "t0"));
    // Without the limits per minute.
    book.is_merging = true;
    for i in count(book, what)..most - 1 {
        let op = match what {
            "open tasks" => create(&format!("task {i}")),
            // The last one would be too many tags for the task.
            "tags" => create(&format!("done {i} #t{i}")),
            "tags of a task" => {
                json!({"AddTaskTag": {"task": milk, "name": format!("more{i}")}})
            }
            "subtasks" => json!({"CreateSubtask": {"parent": milk, "title": format!("sub {i}")}}),
            "views" => create_view(&format!("view {i}"), &tag),
            "events" => create_event(&format!("event {i}"), &tag),
            "templates" => create_template(&format!("template {i}")),
            _ => create_plan(&format!("plan {i}"), &tag),
        };
        let op: Op = serde_json::from_value(op).unwrap();
        op.run(book, now).unwrap();
    }
    book.is_merging = false;
}

/// The change that makes `task` a subtask of `parent`.
fn connect(task: &str, parent: &str) -> Value {
    json!({"SetTaskParent": {"task": task, "parent": parent}})
}

/// Moving a task next to another one, to the side of the newer ones or not.
fn place(task: &str, other: &str, newer: bool) -> Value {
    json!({"MoveTask": {"task": task, "other": other, "newer": newer}})
}

/// The titles of all tasks as All shows them, from the top.
fn in_order(book: &Book) -> Vec<String> {
    let mut tasks: Vec<&Task> = book.tasks.iter().map(|(_, task)| task).collect();
    tasks.sort_by_key(|task| std::cmp::Reverse(task.order()));
    tasks.into_iter().map(|task| task.title.clone()).collect()
}

/// Two devices move the same task: the later move wins, whichever arrives first. Moves of
/// different tasks both remain, and so do other changes of a moved task (TK017).
#[tokio::test]
async fn the_later_move_of_a_task_wins() {
    for later_arrives_first in [false, true] {
        let made = ["D", "C", "B", "A"].map(create);
        let (server, mut one, mut two) = two_devices(&made).await;
        let [a, b, c, d] = ["A", "B", "C", "D"].map(|title| task_id(&one.book(), title));
        one.done(place(&d, &a, true), at(10));
        one.done(place(&c, &a, false), at(11));
        assert_eq!(in_order(&one.book()), ["D", "A", "C", "B"]);
        two.done(place(&d, &b, true), at(20));
        two.done(retitle(&c, "C2"), at(21));
        assert_eq!(in_order(&two.book()), ["A", "D", "B", "C2"]);
        if later_arrives_first {
            two.sync(&server, at(30)).await;
        }
        let book = settle(&server, &mut one, &mut two, at(40)).await;
        assert_eq!(in_order(&book), ["A", "C2", "D", "B"]);
        assert_eq!(one.status().refused, [""; 0]);
        assert_eq!(two.status().refused, [""; 0]);
    }
}

/// A move next to a task that the other device has deleted meanwhile is dropped without a
/// message, and the task stays where it was; a move of a deleted task is refused as every
/// change of one (TK017).
#[tokio::test]
async fn a_move_next_to_a_deleted_task_is_dropped() {
    let made = ["C", "B", "A"].map(create);
    let (server, mut one, mut two) = two_devices(&made).await;
    let [a, b, c] = ["A", "B", "C"].map(|title| task_id(&one.book(), title));
    one.done(json!({"DeleteTask": {"task": a}}), at(10));
    two.done(place(&c, &a, true), at(20));
    two.done(retitle(&b, "B2"), at(21));
    let book = settle(&server, &mut one, &mut two, at(30)).await;
    assert_eq!(in_order(&book), ["B2", "C"]);
    assert_eq!(task(&book, "C").position, None);
    assert_eq!(two.status().refused, [""; 0]);

    one.done(json!({"DeleteTask": {"task": b}}), at(40));
    two.done(place(&b, &c, false), at(50));
    let book = settle(&server, &mut one, &mut two, at(60)).await;
    assert_eq!(in_order(&book), ["C"]);
    assert_eq!(two.status().refused, ["task_gone"]);
    // On the device itself a deleted task is an error, and so is a malformed handle anywhere.
    for other in [a.as_str(), "1", ""] {
        assert_eq!(two.refused(place(&c, other, true), at(70)), "task_gone");
    }
    let move_next_to_nothing = Waiting {
        seq: 1000,
        at: at(80),
        zone: "UTC".into(),
        seed: "seed".into(),
        made: Vec::new(),
        op: place(&c, "1", true).to_string(),
    };
    let mut request = two.ask(at(80));
    request.ops = vec![move_next_to_nothing];
    let answer = server.answer(&request, at(80)).await;
    let codes: Vec<&str> = answer.refused.iter().map(|r| r.code.as_str()).collect();
    assert_eq!(codes, ["task_gone"]);
}

/// A becomes a subtask of B on one device, and B of A on the other: the later one is undone,
/// whichever arrives first.
#[tokio::test]
async fn of_two_opposite_connections_the_later_one_is_undone() {
    for later_arrives_first in [false, true] {
        let (server, mut one, mut two) = two_devices(&[create("A"), create("B")]).await;
        let (a, b) = (task_id(&one.book(), "A"), task_id(&one.book(), "B"));
        one.done(connect(&a, &b), at(10));
        two.done(connect(&b, &a), at(20));
        if later_arrives_first {
            two.sync(&server, at(30)).await;
        }
        let book = settle(&server, &mut one, &mut two, at(40)).await;
        assert_eq!(task(&book, "A").parent, Some(b), "{later_arrives_first}");
        assert_eq!(task(&book, "B").parent, None, "{later_arrives_first}");
    }
}

/// The later connection stays when the opposite one, for which it would be undone, doesn't fit
/// for another reason; also when another change follows in the same request.
#[tokio::test]
async fn a_refused_connection_undoes_nothing() {
    let (server, mut one, mut two) = two_devices(&[create("A"), create("B")]).await;
    let (a, b) = (task_id(&one.book(), "A"), task_id(&one.book(), "B"));
    one.done(connect(&a, &b), at(10));
    one.done(create("Follows"), at(11));
    two.done(connect(&b, &a), at(20));
    two.done(
        json!({"CreateSubtask": {"parent": a, "title": "Under A"}}),
        at(21),
    );
    two.sync(&server, at(30)).await;
    let book = settle(&server, &mut one, &mut two, at(40)).await;
    assert_eq!(one.status().refused, ["subtask_depth"]);
    assert_eq!(task(&book, "A").parent, None);
    assert_eq!(task(&book, "B").parent.as_ref(), Some(&a));
    assert_eq!(task(&book, "Under A").parent, Some(a));
    task(&book, "Follows");
}

/// Other connections that don't fit together: a task can't be under one that has just become a
/// subtask itself. What arrives last is refused; there is never a second level.
#[tokio::test]
async fn connections_never_make_a_second_level() {
    let (server, mut one, mut two) = two_devices(&[create("A"), create("B"), create("C")]).await;
    let id = |title| task_id(&one.book(), title);
    let (a, b, c) = (id("A"), id("B"), id("C"));
    one.done(connect(&a, &b), at(10));
    two.done(connect(&b, &c), at(20));
    let book = settle(&server, &mut one, &mut two, at(30)).await;
    assert_eq!(task(&book, "A").parent, Some(b));
    assert_eq!(task(&book, "B").parent, None);
    assert_eq!(two.status().refused, ["subtask_depth"]);
}

/// Both devices check the same repeating task on the same date: it counts once, its actions
/// run once, and what they create is there once, also when both devices made it already. What
/// the second device did to its own one of these is not lost in silence.
#[tokio::test]
async fn a_repeating_task_checked_on_two_devices_counts_once() {
    let daily = json!({"due_date": "2026-11-08", "recur": "interval", "recur_n": "1",
        "recur_unit": "day"});
    let (server, mut one, mut two) = two_devices(&[create_with("Water", daily)]).await;
    let water = task_id(&one.book(), "Water");
    one.done(
        json!({"SaveTaskActions": {"task": water, "trigger": "completed",
            "actions": "create_task\t0\tFertilize #garden\nnotify\t\t"}}),
        at(0),
    );
    one.sync(&server, at(1)).await;
    two.sync(&server, at(1)).await;

    one.done(check(&water, "2026-11-08", true), at(10));
    two.done(check(&water, "2026-11-08", true), at(20));
    let made = task_id(&two.book(), "Fertilize");
    two.done(retitle(&made, "Compost"), at(21));
    let book = settle(&server, &mut one, &mut two, at(30)).await;
    assert_eq!(task(&book, "Water").due.unwrap().to_string(), "2026-11-09");
    assert_eq!(titles(&book), ["Fertilize", "Water"]);
    assert_eq!(server.table("notifications").await.len(), 1);
    assert_eq!(two.status().refused, ["task_gone"]);

    // The next date is another check.
    two.done(check(&water, "2026-11-09", true), at(40));
    let book = settle(&server, &mut one, &mut two, at(50)).await;
    assert_eq!(task(&book, "Water").due.unwrap().to_string(), "2026-11-10");
    assert_eq!(book.tasks.len(), 3);
}

/// The same for a task that doesn't repeat.
#[tokio::test]
async fn a_task_checked_on_two_devices_is_checked_once() {
    let (server, mut one, mut two) = two_devices(&[create("Milk")]).await;
    let milk = task_id(&one.book(), "Milk");
    one.done(
        json!({"SaveTaskActions": {"task": milk, "trigger": "completed",
            "actions": "create_task\t\tBread"}}),
        at(0),
    );
    one.sync(&server, at(1)).await;
    two.sync(&server, at(1)).await;
    one.done(check(&milk, "", true), at(10));
    two.done(check(&milk, "", true), at(20));
    let book = settle(&server, &mut one, &mut two, at(30)).await;
    assert_eq!(titles(&book), ["Bread", "Milk"]);
    assert!(task(&book, "Milk").completed_at.is_some());
}

/// Views and events with the same name are both kept: the one that arrives last gets " (2)",
/// also when the names differ in case, and when one is renamed to what the other has.
#[tokio::test]
async fn the_same_name_gets_a_number() {
    let (server, mut one, mut two) = two_devices(&[create("Milk #shop")]).await;
    let shop = id_of(&one.book(), "shop");
    one.done(create_view("Trip", &shop), at(1));
    one.done(create_plan("Plan", &shop), at(2));
    two.done(create_event("TRIP", &shop), at(3));
    two.done(create_plan("plan", &shop), at(4));
    two.done(create_event("Other", &shop), at(5));
    let trip = id_of(&two.book(), "TRIP");
    let book = settle(&server, &mut one, &mut two, at(10)).await;
    assert_eq!(id_of(&book, "TRIP (2)"), trip);
    for name in ["Trip", "Plan", "plan (2)", "Other"] {
        id_of(&book, name);
    }
    // Renamed to the same.
    let other = id_of(&book, "Other");
    let rename = json!({"UpdateEvent": {"event": other, "name": "New", "start_date":
        "2026-11-10", "end_date": "2026-11-12", "tags": shop, "pauses": ""}});
    one.done(rename, at(11));
    two.done(create_view("New", &shop), at(12));
    let book = settle(&server, &mut one, &mut two, at(13)).await;
    assert_eq!(id_of(&book, "New"), other);
    id_of(&book, "New (2)");
    assert_eq!(two.status().refused, [""; 0]);
}

/// The same name for two tags by renaming can't be kept: it is refused, and both tags stay.
#[tokio::test]
async fn two_tags_never_get_the_same_name() {
    let (server, mut one, mut two) = two_devices(&[create("Milk #shop #food")]).await;
    let (shop, food) = (id_of(&one.book(), "shop"), id_of(&one.book(), "food"));
    one.done(json!({"RenameTag": {"tag": shop, "name": "town"}}), at(1));
    two.done(json!({"RenameTag": {"tag": food, "name": "Town"}}), at(2));
    let book = settle(&server, &mut one, &mut two, at(3)).await;
    assert_eq!(tags_on(&book, "Milk"), ["food", "town"]);
    assert_eq!(two.status().refused, ["tag_taken"]);
}

/// Deleting wins over every change of what was deleted, whichever was later or arrives first,
/// and the owner is told.
#[tokio::test]
async fn deleting_wins() {
    for delete_arrives_first in [true, false] {
        let made = [create("Milk #shop"), create("Bread")];
        let (server, mut one, mut two) = two_devices(&made).await;
        let shop = id_of(&one.book(), "shop");
        one.done(create_view("View", &shop), at(0));
        one.done(create_event("Event", &shop), at(0));
        one.done(create_template("Template"), at(0));
        one.sync(&server, at(0)).await;
        two.sync(&server, at(0)).await;
        let book = one.book();
        let milk = task_id(&book, "Milk");
        let (view, event) = (id_of(&book, "View"), id_of(&book, "Event"));
        let template = id_of(&book, "Template");
        for op in [
            json!({"DeleteTask": {"task": milk}}),
            json!({"DeleteView": {"view": view}}),
            json!({"DeleteEvent": {"event": event}}),
            json!({"DeleteTemplate": {"id": template}}),
        ] {
            one.done(op, at(10));
        }
        for op in [
            retitle(&milk, "Oat milk"),
            check(&milk, "", true),
            json!({"SetPinned": {"view": format!("custom:{view}"), "pinned": true}}),
            json!({"SetPinned": {"view": format!("event:{event}"), "pinned": true}}),
            json!({"SaveTaskTemplate": {"id": template, "text": "Other", "description": "",
                "due_offset": "", "start_offset": ""}}),
            connect(&task_id(&book, "Bread"), &milk),
        ] {
            two.done(op, at(20));
        }
        if !delete_arrives_first {
            two.sync(&server, at(30)).await;
        }
        let book = settle(&server, &mut one, &mut two, at(40)).await;
        assert_eq!(book.views.len() + book.events.len(), 0);
        assert_eq!(book.task_templates.len(), 0);
        let refused = two.status().refused.len();
        if delete_arrives_first {
            assert_eq!(titles(&book), ["Bread"]);
            assert_eq!(refused, 6);
        } else {
            // Deleting a task takes its subtasks along, here the one connected meanwhile.
            assert_eq!(titles(&book), [""; 0]);
            assert_eq!(refused, 0);
        }
    }
}

/// A tag is deleted while the other device makes a task with it, in the view of the tag or
/// typed: the task is there, without the tag or with a new one.
#[tokio::test]
async fn a_deleted_tag_does_not_lose_a_new_task() {
    let made = [create("Milk #shop #food")];
    let (server, mut one, mut two) = two_devices(&made).await;
    let (shop, food) = (id_of(&one.book(), "shop"), id_of(&one.book(), "food"));
    let subtask = json!({"CreateSubtask": {"parent": task_id(&one.book(), "Milk"),
        "title": "Two litres #shop"}});
    one.done(json!({"DeleteTag": {"tag": shop, "confirmed": ""}}), at(1));
    let tags = format!("{shop} {food}");
    two.done(create_with("Bread", json!({"tags": shop})), at(2));
    two.done(create_with("Eggs", json!({"tags": tags})), at(3));
    two.done(create("Tea #shop"), at(4));
    two.done(subtask, at(5));
    let book = settle(&server, &mut one, &mut two, at(10)).await;
    assert_eq!(
        titles(&book),
        ["Bread", "Eggs", "Milk", "Tea", "Two litres"]
    );
    assert_eq!(tags_on(&book, "Bread"), [""; 0]);
    assert_eq!(tags_on(&book, "Eggs"), ["food"]);
    assert_eq!(tags_on(&book, "Tea"), ["shop"]);
    assert_eq!(two.status().refused, [""; 0]);
}

/// An event is deleted while the other device makes a task in one of its phases: the task is
/// there, only without the phase.
#[tokio::test]
async fn a_deleted_event_does_not_lose_a_new_task() {
    let (server, mut one, mut two) = two_devices(&[create("Milk #shop")]).await;
    let shop = id_of(&one.book(), "shop");
    one.done(create_event("Trip", &shop), at(0));
    one.sync(&server, at(0)).await;
    two.sync(&server, at(0)).await;
    let trip = id_of(&one.book(), "Trip");
    one.done(json!({"DeleteEvent": {"event": trip}}), at(1));
    let phase = json!({"tags": shop, "event": trip, "phase": "after"});
    two.done(create_with("Unpack", phase), at(2));
    let book = settle(&server, &mut one, &mut two, at(10)).await;
    assert_eq!(titles(&book), ["Milk", "Unpack"]);
    assert_eq!(tags_on(&book, "Unpack"), ["shop"]);
    assert!(task(&book, "Unpack").phases.is_empty());
}

/// A delete and its undo on a device without a connection arrive together, and the other
/// device's change made in between is on the task.
#[tokio::test]
async fn an_undone_delete_arrives_as_nothing() {
    let (server, mut one, mut two) = two_devices(&[create("Milk #shop")]).await;
    let milk = task_id(&one.book(), "Milk");
    one.done(json!({"DeleteTask": {"task": milk}}), at(10));
    let token = one.book().deleted_tasks.iter().next().unwrap().0.to_owned();
    one.done(json!({"UndoDeleteTask": {"token": token}}), at(12));
    two.done(retitle(&milk, "Oat milk"), at(11));
    two.sync(&server, at(20)).await;
    let book = settle(&server, &mut one, &mut two, at(30)).await;
    assert_eq!(titles(&book), ["Oat milk"]);
    assert_eq!(tags_on(&book, "Oat milk"), ["shop"]);
    assert_eq!(one.status().refused, [""; 0]);
}

/// A timer started on a device without a connection has ended by the time it arrives: the
/// server ends it, and its actions run once.
#[tokio::test]
async fn a_timer_that_ended_without_a_connection_ends_once() {
    let (server, mut one, mut two) = two_devices(&[create("Tea")]).await;
    let tea = task_id(&one.book(), "Tea");
    one.done(
        json!({"SaveTaskActions": {"task": tea, "trigger": "timer_ended",
            "actions": "create_task\t\tDrink"}}),
        at(0),
    );
    one.done(json!({"StartTimer": {"task": tea, "minutes": "1"}}), at(1));
    one.sync(&server, at(100)).await;
    // The device ends no timer: it waits for the server.
    assert_eq!(titles(&one.book()), ["Tea"]);
    for expected in [1, 0] {
        let ended = server.change(at(101), |book, now| book.end_timers(now));
        assert_eq!(ended.await.unwrap(), expected);
    }
    let book = settle(&server, &mut one, &mut two, at(102)).await;
    assert_eq!(titles(&book), ["Drink", "Tea"]);
}
