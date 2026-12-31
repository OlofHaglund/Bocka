//! Long random sequences on several devices and the server (`design/sync.md`): any change,
//! wrong clocks, times without a connection, and requests and answers that are lost, late or
//! sent twice. In the end every copy must be the same.

use std::collections::{BTreeMap, VecDeque};

use serde_json::{Value, json};

use super::{
    super::{super::error::TaskError, Book, Moment, zone::Zone},
    operations::{Changes, tidy},
    pair::{Change, Names, New, assert_valid_within},
    world::{Random, When, fill},
};
use crate::{
    clock::SECOND,
    sync::{
        Request,
        copy::Taken,
        op::Op,
        tests::{Device, Server, Texts, assert_equal},
    },
};

/// The values of the repeat rule and the reminder of `new`, as the browser sends them.
fn with_rule(mut call: Value, new: &New) -> Value {
    for (key, value) in [
        ("recur", new.recur),
        ("recur_n", new.n),
        ("recur_unit", new.unit),
        ("recur_weekday", new.weekday),
        ("remind_at", new.remind),
    ] {
        call[key] = json!(value);
    }
    call
}

/// The handles of what is called `called`, as the browser sends them.
fn ids(names: &Names, called: &[String]) -> String {
    let ids: Vec<String> = called.iter().map(|name| names.id(name)).collect();
    ids.join(" ")
}

/// The call of `change` on `book`, or `None` for the server's own work.
fn call(change: &Change, book: &Book, unknown: &str) -> Option<Op> {
    let names = Names::of(book);
    let id = |name: &str| names.id(name);
    let or_new = |name: &str| match name {
        "" => String::new(),
        name => names.id(name),
    };
    let view = |view: &str| match view.split_once(':') {
        Some((kind, name)) => format!("{kind}:{}", names.id(name)),
        None => view.to_owned(),
    };
    let call = match change {
        Change::Create(new) => {
            let call = json!({"title": new.title, "due_date": new.due, "start_date": new.start,
                "tags": ids(&names, &new.tags), "view": "all", "recur_until": new.until,
                "event": id(&new.event), "phase": new.phase});
            json!({"CreateTask": with_rule(call, new)})
        }
        Change::AddTag(task, tag) => json!({"AddTaskTag": {"task": id(task), "name": tag}}),
        Change::RemoveTag(task, tag) => {
            json!({"RemoveTaskTag": {"task": id(task), "tag": id(tag)}})
        }
        Change::Subtask(parent, title) => {
            json!({"CreateSubtask": {"parent": id(parent), "title": title}})
        }
        Change::SetParent(task, parent) => {
            json!({"SetTaskParent": {"task": id(task), "parent": or_new(parent)}})
        }
        Change::Move(task, other, newer) => {
            json!({"MoveTask": {"task": id(task), "other": id(other), "newer": newer}})
        }
        Change::Pin(name, pinned) => {
            json!({"SetPinned": {"view": view(name), "pinned": pinned}})
        }
        Change::Check(task, due, subtasks) => json!({"SetTaskCompleted": {"task": id(task),
            "completed": true, "view": "all", "due_date": due, "complete_subtasks": subtasks}}),
        Change::Uncheck(task) => json!({"SetTaskCompleted": {"task": id(task),
            "completed": false, "view": "all"}}),
        Change::Title(task, title) => {
            json!({"UpdateTaskTitle": {"task": id(task), "title": title}})
        }
        Change::Description(task, text) => {
            json!({"UpdateTaskDescription": {"task": id(task), "description": text}})
        }
        Change::Dates(task, new) => {
            let call = json!({"task": id(task), "due_date": new.due, "start_date": new.start,
                "recur_until": new.until});
            json!({"UpdateTaskDates": with_rule(call, new)})
        }
        Change::Actions(task, trigger, actions) => json!({"SaveTaskActions": {"task": id(task),
            "trigger": trigger, "actions": actions}}),
        Change::Phase(task, event, phase) => json!({"SetTaskEventPhase": {"task": id(task),
            "event": id(event), "phase": phase}}),
        Change::Delay(task, to) => json!({"DelayTask": {"task": id(task), "to": to}}),
        Change::StartTimer(task, minutes) => {
            json!({"StartTimer": {"task": id(task), "minutes": minutes}})
        }
        Change::StopTimer(task) => json!({"StopTimer": {"task": id(task)}}),
        Change::Delete(task) => json!({"DeleteTask": {"task": id(task)}}),
        Change::Undo(_) => {
            // The latest one, as the banner of the page has it.
            let deleted = book.deleted_tasks.iter();
            let latest = deleted.max_by_key(|(_, deleted)| deleted.deleted_at);
            let token = latest.map_or(unknown, |(token, _)| token);
            json!({"UndoDeleteTask": {"token": token}})
        }
        Change::Keep(keep) => json!({"SetKeepCompleted": {"keep": keep}}),
        Change::CreateView(new) | Change::UpdateView(_, new) => {
            let mut call = json!({"name": new.name, "match_mode": new.mode,
                "tags": ids(&names, &new.tags), "start_from": new.start.0,
                "start_to": new.start.1, "due_from": new.due.0, "due_to": new.due.1,
                "window_basis": new.basis, "window_days": new.days});
            match change {
                Change::UpdateView(view, _) => {
                    call["view"] = json!(id(view));
                    json!({"UpdateView": call})
                }
                _ => json!({"CreateView": call}),
            }
        }
        Change::DeleteView(view) => json!({"DeleteView": {"view": id(view)}}),
        Change::CreateEvent(new, _) | Change::UpdateEvent(_, new) => {
            let mut call = json!({"name": new.name, "start_date": new.start,
                "end_date": new.end, "tags": ids(&names, &new.tags),
                "pauses": ids(&names, &new.pauses)});
            match change {
                Change::UpdateEvent(event, _) => {
                    call["event"] = json!(id(event));
                    json!({"UpdateEvent": call})
                }
                Change::CreateEvent(_, template) => {
                    call["template"] = json!(or_new(template));
                    json!({"CreateEvent": call})
                }
                _ => unreachable!(),
            }
        }
        Change::DeleteEvent(event) => json!({"DeleteEvent": {"event": id(event)}}),
        Change::DeleteOldEvents(events) => {
            json!({"DeleteOldEvents": {"events": ids(&names, events)}})
        }
        Change::SaveTaskTemplate(template, new) => {
            let call = json!({"id": or_new(template), "text": new.task.title,
                "description": new.description, "due_offset": new.task.due,
                "start_offset": new.task.start, "subtasks": new.subtasks});
            json!({"SaveTaskTemplate": with_rule(call, &new.task)})
        }
        Change::SaveEventTemplate(template, new) => json!({"SaveEventTemplate": {
            "id": or_new(template), "name": new.name, "length_days": new.length,
            "tags": ids(&names, &new.tags), "pauses": ids(&names, &new.pauses),
            "tasks": new.lines}}),
        Change::DeleteTemplate(template) => json!({"DeleteTemplate": {"id": id(template)}}),
        Change::UseTemplate(template) => {
            json!({"CreateTaskFromTemplate": {"template": id(template), "view": "all"}})
        }
        Change::SaveTask(task) => json!({"SaveTaskAsTemplate": {"task": id(task)}}),
        Change::SaveEvent(event) => json!({"SaveEventAsTemplate": {"event": id(event)}}),
        Change::RenameTag(tag, name) => json!({"RenameTag": {"tag": id(tag), "name": name}}),
        Change::DeleteTag(tag, confirmed) => json!({"DeleteTag": {"tag": id(tag),
            "confirmed": ids(&names, confirmed)}}),
        Change::EndTimers | Change::Purge | Change::RemoveOld | Change::Remind | Change::Notify => {
            return None;
        }
    };
    Some(serde_json::from_value(call).unwrap_or_else(|e| panic!("{e}: {change:?}")))
}

/// What the server does by itself.
fn own_work(change: &Change, book: &mut Book, now: Moment<'_>) -> Result<(), TaskError> {
    match change {
        Change::EndTimers => drop(book.end_timers(now)?),
        Change::Purge => drop(book.purge_deleted(now.at)),
        Change::RemoveOld => drop(book.remove_old_completed(now.at)),
        Change::Remind => drop(book.take_due_reminders(now)),
        _ => drop(book.take_notifications(now.at)),
    }
    Ok(())
}

/// An answer on its way: the request, the answer, and what the server had then.
type Travelling = (Request, crate::sync::Answer, Texts);

/// A device, and what is on its way to it.
struct Traveller {
    device: Device,
    /// Changes it still makes without a connection.
    offline: i64,
    /// Answers that come late.
    late: VecDeque<Travelling>,
    /// Requests that arrived, to be sent again by the network.
    sent: Vec<Request>,
}

/// Takes an answer over, and checks that the copy without the device's own changes is then
/// exactly what the server had, and that the copy keeps to the rules.
fn take(device: &mut Device, (request, answer, on_server): Travelling, now: i64) -> Taken {
    let taken = device.take(&request, answer, now);
    if taken != Taken::Outdated {
        assert_equal(&device.originals(), &on_server, "the server's records");
    }
    assert_valid_within(&device.book(), 2);
    taken
}

/// One request of a device, with what can happen to it.
async fn exchange(random: &mut Random, traveller: &mut Traveller, server: &Server, now: i64) {
    let request = traveller.device.ask(now);
    if random.chance(10) {
        return; // It never arrives.
    }
    let answer = server.answer(&request, now).await;
    let on_server = server.texts().await;
    traveller.sent.push(request.clone());
    let travelling = (request, answer, on_server);
    match random.between(0, 9) {
        0..=1 => {} // The answer is lost.
        2..=3 => traveller.late.push_back(travelling),
        _ => drop(take(&mut traveller.device, travelling, now)),
    }
}

/// One random sequence with devices whose clocks are ahead by `clocks` seconds. Counts how the
/// changes ended.
async fn run_sequence(
    seed: u64,
    (zone, local): (&'static str, &str),
    clocks: &[i64],
    counts: &mut BTreeMap<String, usize>,
) {
    let mut random = Random::new(seed);
    let when = When::at(zone, local);
    // With few tasks the devices change the same ones more often.
    let tasks = random.between(3, 20) as usize;
    let mut book = fill(&mut random, &when, tasks);
    tidy(&mut book);
    let server = Server::new();
    let save = move |tx: &mut _| Ok::<_, TaskError>(book.save(tx)?);
    server.storage.write(save).await.unwrap();
    let calendar = Zone::named(zone).unwrap();
    let mut now = when.now * SECOND;
    let mut travellers = Vec::new();
    for ahead in clocks {
        let mut device = Device::ahead(*ahead).in_zone(zone);
        device.sync(&server, now).await;
        travellers.push(Traveller {
            device,
            offline: 0,
            late: VecDeque::new(),
            sent: Vec::new(),
        });
    }
    let mut was_delete = vec![false; clocks.len()];
    for number in 0..240 {
        now += SECOND
            * match random.between(0, 99) {
                0..=89 => random.between(1, 9),
                90..=97 => random.between(20, 400),
                _ => random.between(6, 60) * 3600,
            };
        let which = random.between(0, clocks.len() as i64 - 1) as usize;
        let traveller = &mut travellers[which];
        let book = traveller.device.book();
        let moment = Moment {
            at: now + traveller.device.ahead * SECOND,
            calendar: &calendar,
        };
        let deletes = (
            usize::from(!book.deleted_tasks.is_empty()),
            was_delete[which],
        );
        let deletes = (deletes.0.max(1), deletes.1);
        let mut changes = Changes::new(&mut random, book.clone(), moment, number, deletes);
        let change = match number {
            0..20 => changes.of_details(),
            20..35 => changes.of_templates(),
            _ => changes.next(),
        };
        let unknown = random.handle();
        match call(&change, &book, &unknown) {
            Some(op) => {
                let what = serde_json::to_value(&op).unwrap();
                let kind = what.as_object().unwrap().keys().next().unwrap().clone();
                let result = traveller.device.run(op, now);
                was_delete[which] = kind == "DeleteTask" && result.is_ok();
                assert_valid_within(&traveller.device.book(), 2);
                *counts
                    .entry(format!("{kind} {}", result.err().unwrap_or("done")))
                    .or_default() += 1;
            }
            None => {
                let work = move |book: &mut Book, now: Moment<'_>| own_work(&change, book, now);
                server.change(now, work).await.unwrap();
            }
        }
        // Connections come and go.
        if traveller.offline > 0 {
            traveller.offline -= 1;
        } else if random.chance(4) {
            traveller.offline = random.between(3, 25);
        } else if random.chance(60) {
            exchange(&mut random, traveller, &server, now).await;
        }
        if random.chance(30)
            && let Some(late) = traveller.late.pop_front()
        {
            take(&mut traveller.device, late, now);
        }
        // The network brings an old request once more: nothing changes.
        if random.chance(5) && !traveller.sent.is_empty() {
            let before = server.texts().await;
            let old = random.pick(&traveller.sent).clone();
            server.answer(&old, now).await;
            assert_equal(&server.texts().await, &before, "an old request");
        }
        assert_valid_within(&server.book().await, 2);
    }
    // Everyone gets a connection. The first ones don't have the changes of the last yet.
    for _ in 0..2 {
        now += SECOND;
        for traveller in &mut travellers {
            traveller.device.sync(&server, now).await;
        }
    }
    let expected = server.texts().await;
    for traveller in &travellers {
        assert_equal(&traveller.device.texts(), &expected, "in the end");
        assert_equal(&traveller.device.originals(), &expected, "nothing waits");
        for code in traveller.device.status().refused {
            *counts.entry(format!("refused {code}")).or_default() += 1;
        }
    }
    assert_valid_within(&server.book().await, 2);
}

/// Runs a sequence for each seed; the last one that is printed is the one that failed.
async fn run_sequences(seeds: std::ops::Range<u64>, start: (&'static str, &str), clocks: &[i64]) {
    let mut counts = BTreeMap::new();
    for seed in seeds {
        println!("seed {seed}");
        run_sequence(seed, start, clocks, &mut counts).await;
    }
    println!("{counts:#?}");
    // Not only errors, and conflicts were part of it. A panic would be `server`.
    for kind in [
        "CreateTask",
        "SetTaskCompleted",
        "DeleteTask",
        "UpdateTaskDates",
        "MoveTask",
    ] {
        assert!(counts.contains_key(&format!("{kind} done")), "never {kind}");
    }
    assert!(counts.keys().any(|key| key.starts_with("refused ")));
    for never in ["refused server", "refused sync_unreadable"] {
        assert!(!counts.contains_key(never), "{never}");
    }
}

/// Two devices with the right time.
#[tokio::test]
async fn two_devices_end_with_the_same() {
    run_sequences(1..5, ("UTC", "2026-06-15 12:00:00"), &[0, 0]).await;
}

/// Three devices, one of them hours ahead and one behind.
#[tokio::test]
async fn devices_with_wrong_clocks_end_with_the_same() {
    let start = ("Europe/Stockholm", "2026-11-08 13:00:00");
    run_sequences(100..104, start, &[0, 7200, -90]).await;
}

/// Three devices over the end of summer time, with small differences.
#[tokio::test]
async fn devices_end_with_the_same_when_clocks_change() {
    let start = ("America/St_Johns", "2026-10-31 22:00:00");
    run_sequences(200..204, start, &[3, -4, 0]).await;
}
