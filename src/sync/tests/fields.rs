//! Which change wins (`design/sync.md`): each field has the time of its latest change, and a
//! change that sets it to something from before that is left out.

use super::*;

/// Two devices without a connection change different fields of a task: all changes remain.
#[tokio::test]
async fn changes_of_different_fields_all_remain() {
    let (server, mut one, mut two) = two_devices(&[create("Milk"), create("Shop")]).await;
    let milk = task_id(&one.book(), "Milk");
    let shop = task_id(&one.book(), "Shop");
    one.done(retitle(&milk, "Oat milk"), at(10));
    two.done(describe(&milk, "two litres"), at(11));
    one.done(
        json!({"AddTaskTag": {"task": milk, "name": "food"}}),
        at(12),
    );
    two.done(
        json!({"UpdateTaskDates": {"task": milk, "due_date": "2026-11-09", "start_date": ""}}),
        at(13),
    );
    one.done(
        json!({"SetTaskParent": {"task": milk, "parent": shop}}),
        at(14),
    );
    two.done(
        json!({"AddTaskTag": {"task": milk, "name": "town"}}),
        at(15),
    );
    two.done(
        json!({"StartTimer": {"task": milk, "minutes": "5"}}),
        at(16),
    );

    let book = settle(&server, &mut one, &mut two, at(60)).await;
    let task = task(&book, "Oat milk");
    assert_eq!(task.description.as_deref(), Some("two litres"));
    assert_eq!(task.due.unwrap().to_string(), "2026-11-09");
    assert_eq!(task.parent, Some(shop));
    assert_eq!(task.timer.unwrap().minutes, 5);
    assert_eq!(tags_on(&book, "Oat milk"), ["food", "town"]);
    assert!(one.status().refused.is_empty() && two.status().refused.is_empty());
}

/// Two devices change the same field: the later change is on both, whichever arrives first,
/// and the owner is not told about the other one.
#[tokio::test]
async fn the_later_change_of_a_field_remains() {
    for later_arrives_first in [false, true] {
        let (server, mut one, mut two) = two_devices(&[create("Milk")]).await;
        let milk = task_id(&one.book(), "Milk");
        one.done(retitle(&milk, "earlier"), at(10));
        two.done(retitle(&milk, "later"), at(20));
        if later_arrives_first {
            two.sync(&server, at(30)).await;
        }
        let book = settle(&server, &mut one, &mut two, at(60)).await;
        assert_eq!(titles(&book), ["later"], "{later_arrives_first}");
        assert!(one.status().refused.is_empty() && two.status().refused.is_empty());
    }
}

/// An earlier change of one field doesn't take the later ones of the same device with it.
#[tokio::test]
async fn only_the_older_change_is_left_out() {
    let (server, mut one, mut two) = two_devices(&[create("Milk")]).await;
    let milk = task_id(&one.book(), "Milk");
    one.done(retitle(&milk, "one, early"), at(10));
    one.done(describe(&milk, "one"), at(11));
    two.done(retitle(&milk, "two"), at(20));
    two.sync(&server, at(21)).await;
    one.done(create("Bread"), at(22));
    let book = settle(&server, &mut one, &mut two, at(60)).await;
    assert_eq!(titles(&book), ["Bread", "two"]);
    let description = task(&book, "two").description;
    assert_eq!(description.as_deref(), Some("one"));
}

/// A change by the server itself counts too: an action of a timer that ended while the device
/// had no connection gives the task a title, and one typed before that comes too late.
#[tokio::test]
async fn a_change_by_the_server_counts() {
    for (typed_at, expected) in [(50, "Ready"), (150, "typed")] {
        let (server, mut one, mut two) = two_devices(&[create("Cake")]).await;
        let cake = task_id(&one.book(), "Cake");
        one.done(
            json!({"SaveTaskActions": {"task": cake, "trigger": "timer_ended",
                "actions": "change_title\t\tReady"}}),
            at(0),
        );
        one.done(json!({"StartTimer": {"task": cake, "minutes": "1"}}), at(1));
        one.sync(&server, at(2)).await;
        two.sync(&server, at(2)).await;
        two.done(retitle(&cake, "typed"), at(typed_at));
        let ended = server.change(at(100), |book, now| book.end_timers(now));
        assert_eq!(ended.await.unwrap(), 1);
        let book = settle(&server, &mut one, &mut two, at(200)).await;
        assert_eq!(titles(&book), [expected]);
        assert!(task(&book, expected).timer.unwrap().ends_at.is_none());
    }
}

/// Every kind of change with the record and field it sets, on the data of [`world`]: `None`
/// for one that replaces nothing. The names in the first list are those of the records.
fn all_changes(book: &Book) -> Vec<(Value, Option<(String, String)>)> {
    let task = |title: &str| task_id(book, title);
    let id = |name: &str| id_of(book, name);
    let (milk, solo) = (task("Milk"), task("Solo"));
    let (shop, trip, view) = (id("shop"), id("Trip"), id("View"));
    let (template, plan) = (id("Template"), id("Plan"));
    let set = |id: &str, field: &str| Some((id.to_owned(), field.to_owned()));
    // What the owner agreed to: these have no other tag.
    let confirmed = book.tag_usage(&shop).unwrap().deleted;
    let confirmed: Vec<String> = confirmed.into_iter().map(|user| user.id).collect();
    let confirmed = confirmed.join(" ");
    let deleted = book.deleted_tasks.iter().next().unwrap().0.to_owned();
    let mut template_again = create_template("Other text");
    template_again["SaveTaskTemplate"]["id"] = json!(template);
    let mut plan_again = create_plan("Other plan", &shop);
    plan_again["SaveEventTemplate"]["id"] = json!(plan);
    let view_again = {
        let mut call = create_view("Other view", &shop)["CreateView"].take();
        call["view"] = json!(view);
        json!({ "UpdateView": call })
    };
    vec![
        (
            json!({"AddTaskTag": {"task": solo, "name": "SHOP"}}),
            set(&solo, &format!("tag:{shop}")),
        ),
        // A tag that doesn't exist yet can't have been removed.
        (json!({"AddTaskTag": {"task": solo, "name": "new"}}), None),
        (create_event("New event", &shop), None),
        (
            json!({"CreateSubtask": {"parent": milk, "title": "New subtask"}}),
            None,
        ),
        (create("New task"), None),
        (
            json!({"CreateTaskFromTemplate": {"template": template, "view": "all"}}),
            None,
        ),
        (create_view("New view", &shop), None),
        (
            json!({"DelayTask": {"task": milk, "to": "2026-11-20"}}),
            set(&milk, "dates"),
        ),
        (json!({"DeleteEvent": {"event": trip}}), None),
        (json!({"DeleteOldEvents": {"events": id("Old")}}), None),
        (
            json!({"DeleteTag": {"tag": shop, "confirmed": confirmed}}),
            None,
        ),
        (json!({"DeleteTask": {"task": milk}}), None),
        (json!({"DeleteTemplate": {"id": template}}), None),
        (json!({"DeleteView": {"view": view}}), None),
        (
            json!({"MoveTask": {"task": milk, "other": solo, "newer": true}}),
            set(&milk, "place"),
        ),
        (
            json!({"RemoveTaskTag": {"task": milk, "tag": shop}}),
            set(&milk, &format!("tag:{shop}")),
        ),
        (
            json!({"RenameTag": {"tag": shop, "name": "store"}}),
            set(&shop, "all"),
        ),
        (
            json!({"ReopenTask": {"task": task("Done")}}),
            set(&task("Done"), "done"),
        ),
        (json!({"SaveEventAsTemplate": {"event": trip}}), None),
        (create_plan("New plan", &shop), None),
        (plan_again, set(&plan, "all")),
        (
            json!({"SaveTaskActions": {"task": milk, "trigger": "completed",
                "actions": "notify\t\t"}}),
            set(&milk, "actions"),
        ),
        (
            json!({"SaveTaskActions": {"task": milk, "trigger": "timer_ended",
                "actions": "notify\t\t"}}),
            set(&milk, "timer_actions"),
        ),
        (json!({"SaveTaskAsTemplate": {"task": milk}}), None),
        (create_template("New template"), None),
        (template_again, set(&template, "all")),
        (
            json!({"SetKeepCompleted": {"keep": "never"}}),
            set("settings", "keep"),
        ),
        (
            json!({"SetPinned": {"view": format!("tag:{shop}"), "pinned": true}}),
            set(&shop, "pin"),
        ),
        (
            json!({"SetPinned": {"view": format!("custom:{view}"), "pinned": true}}),
            set(&view, "pin"),
        ),
        (
            json!({"SetPinned": {"view": format!("event:{trip}"), "pinned": true}}),
            set(&trip, "pin"),
        ),
        (check(&milk, "2026-11-10", true), set(&milk, "done")),
        (
            json!({"SetTaskEventPhase": {"task": milk, "event": trip, "phase": "after"}}),
            set(&milk, &format!("phase:{trip}")),
        ),
        (
            json!({"SetTaskParent": {"task": solo, "parent": milk}}),
            set(&solo, "parent"),
        ),
        (
            json!({"StartTimer": {"task": solo, "minutes": "5"}}),
            set(&solo, "timer"),
        ),
        (json!({"StopTimer": {"task": milk}}), set(&milk, "timer")),
        (json!({"UndoDeleteTask": {"token": deleted}}), None),
        (
            json!({"UpdateEvent": {"event": trip, "name": "Other trip",
                "start_date": "2026-11-10", "end_date": "2026-11-13", "tags": shop,
                "pauses": ""}}),
            set(&trip, "all"),
        ),
        (
            json!({"UpdateTaskDates": {"task": milk, "due_date": "2026-11-11",
                "start_date": ""}}),
            set(&milk, "dates"),
        ),
        (describe(&milk, "text"), set(&milk, "description")),
        (retitle(&milk, "Oat milk"), set(&milk, "title")),
        (view_again, set(&view, "all")),
    ]
}

/// A server and a device with a record of every kind for [`all_changes`].
async fn world() -> (Texts, Book) {
    let (server, mut one, _) = two_devices(&[
        create_with("Milk #shop", json!({"due_date": "2026-11-10"})),
        create("Solo"),
        create("Done"),
        create("Deleted"),
        create_template("Template"),
    ])
    .await;
    let book = one.book();
    let (milk, shop) = (task_id(&book, "Milk"), id_of(&book, "shop"));
    let mut old = create_event("Old", &shop);
    old["CreateEvent"]["start_date"] = json!("2026-10-01");
    old["CreateEvent"]["end_date"] = json!("2026-10-02");
    for op in [
        create_view("View", &shop),
        create_event("Trip", &shop),
        old,
        create_plan("Plan", &shop),
        json!({"StartTimer": {"task": milk, "minutes": "60"}}),
        check(&task_id(&book, "Done"), "", true),
        json!({"DeleteTask": {"task": task_id(&book, "Deleted")}}),
    ] {
        // Shortly before the change that is tested, so that the delete can be undone.
        one.done(op, at(95));
    }
    one.sync(&server, at(95)).await;
    let texts = server.texts().await;
    assert_equal(&one.texts(), &texts, "the world");
    (texts, server.book().await)
}

/// A server with the data of [`world`], and a device that has synced with it.
async fn copy_of(world: &Texts) -> (Server, Device) {
    let server = Server::with(world).await;
    let mut device = Device::new();
    device.sync(&server, at(96)).await;
    (server, device)
}

/// The names of all changes that there are, from the message for one that doesn't exist.
pub(super) fn names_of_all() -> Vec<String> {
    let error = serde_json::from_str::<Op>(r#"{"Nothing": {}}"#).unwrap_err();
    let error = error.to_string();
    let quoted = error.split('`').skip(1).step_by(2);
    let mut names: Vec<String> = quoted.skip(1).map(str::to_owned).collect();
    names.sort();
    names
}

/// The table is complete: a new kind of change must be added to it.
#[tokio::test]
async fn every_change_is_in_the_table() {
    let (_, book) = world().await;
    let changes = all_changes(&book).into_iter();
    let name = |op: Value| op.as_object().unwrap().keys().next().unwrap().clone();
    let mut names: Vec<String> = changes.map(|(op, _)| name(op)).collect();
    names.sort();
    names.dedup();
    assert_eq!(names, names_of_all());
    assert_eq!(names.len(), 35);
}

/// For every kind of change: it says which field it sets, that field gets its time, and it is
/// left out when the field has a later change, but not when that was earlier. One without a
/// field is always made. And what the server makes of it is exactly what the device has: the
/// same handles, times and texts.
#[tokio::test]
async fn every_change_has_its_field_and_the_same_result_on_the_server() {
    let (world, book) = world().await;
    for (op, field) in all_changes(&book) {
        let what = op.to_string();
        let parsed: Op = serde_json::from_value(op.clone()).unwrap();
        assert_eq!(parsed.field(&book), field, "{what}");

        let (server, mut device) = copy_of(&world).await;
        device.done(op.clone(), at(100));
        let request = device.ask(at(101));
        assert_eq!(request.ops.len(), 1, "{what}");
        let answer = server.answer(&request, at(101)).await;
        assert!(answer.refused.is_empty(), "{what}: {:?}", answer.refused);
        let mut on_server = server.texts().await;
        // Only the server learns the zone this way.
        let settings = ("settings", "settings".to_owned());
        let mut on_device = device.texts();
        if !what.contains("SetKeepCompleted") {
            on_server.remove(&settings);
            on_device.remove(&settings);
        }
        assert_equal(&on_device, &on_server, &what);
        assert_eq!(answer.done, 1, "{what}");
        device.take(&request, answer, at(101));
        assert_equal(&device.texts(), &server.texts().await, &what);

        let Some((id, name)) = field else {
            continue;
        };
        let look = {
            let (id, name) = (id.clone(), name.clone());
            move |tx: &_| Ok::<_, TaskError>(times::changed_at(tx, &id, &name)?)
        };
        let noted = server.storage.read(look).await.unwrap();
        assert_eq!(noted, Some(at(100)), "{what}");

        for (changed_at, is_made) in [(at(101), false), (at(99), true)] {
            let (server, mut device) = copy_of(&world).await;
            let times = json!({ name.as_str(): changed_at }).to_string();
            let id = id.clone();
            let put = move |tx: &mut _| {
                Ok::<_, TaskError>(WriteText::put_text(tx, "field_times", &id, &times)?)
            };
            server.storage.write(put).await.unwrap();
            let before = server.texts().await;
            device.done(op.clone(), at(100));
            let request = device.ask(at(102));
            let answer = server.answer(&request, at(102)).await;
            assert_eq!((answer.done, answer.refused.len()), (1, 0), "{what}");
            let after = server.texts().await;
            assert_eq!(after != before, is_made, "{what}");
            // Also then the device ends with what the server has.
            device.take(&request, answer, at(102));
            assert_equal(&device.texts(), &after, &what);
        }
    }
}

/// Every field of a task that two states differ in gets its time, and no other: here all of
/// them together by a change of the server.
#[tokio::test]
async fn a_change_of_many_fields_notes_each() {
    let (server, one, _) = two_devices(&[create("Milk #a #b")]).await;
    let book = one.book();
    let (milk, a) = (task_id(&book, "Milk"), id_of(&book, "a"));
    let (id, tag) = (milk.clone(), a.clone());
    let work = move |book: &mut Book, now: Moment<'_>| {
        let task = book.tasks.get_mut(&id).unwrap();
        task.title = "Oat milk".into();
        task.completed_at = Some(now.at);
        task.tags.retain(|other| *other != tag);
        Ok(())
    };
    server.change(at(5), work).await.unwrap();
    let expected = json!({"title": at(5), "done": at(5), format!("tag:{a}"): at(5)});
    let times = server.table("field_times").await;
    let times: Value = serde_json::from_str(&times[&milk]).unwrap();
    assert_eq!(times, expected);
}

/// The times of a record go with it.
#[tokio::test]
async fn the_times_of_a_removed_record_are_removed() {
    let (server, mut one, _) = two_devices(&[create("Milk")]).await;
    let milk = task_id(&one.book(), "Milk");
    one.done(retitle(&milk, "Oat milk"), at(1));
    one.sync(&server, at(2)).await;
    assert!(server.table("field_times").await.contains_key(&milk));
    one.done(json!({"DeleteTask": {"task": milk}}), at(3));
    one.sync(&server, at(4)).await;
    assert!(!server.table("field_times").await.contains_key(&milk));
    let look = |tx: &_| Ok::<_, TaskError>(crate::storage::Read::all(tx, &FIELD_TIMES)?.len());
    assert_eq!(server.storage.read(look).await.unwrap(), 0);
}

/// See `sync::times`. Written out here because it is stored data.
const FIELD_TIMES: crate::storage::Table<BTreeMap<String, i64>> =
    crate::storage::Table::new("field_times");
