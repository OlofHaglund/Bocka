//! The text of what waits on a device, and changes that the server can't read or doesn't
//! accept: none of them holds up the others.

use super::*;
use crate::sync::replay;

/// Waiting changes as the version after 0.5 stores them, one per line and all of one device:
/// every kind of change with every argument, in the order they were made. The lines never
/// change: a device may keep them for a long time over updates. A new kind of change gets a
/// line at the end.
const WAITING: &str = include_str!("stored/waiting.jsonl");

/// The changes of [`WAITING`].
fn stored_queue() -> Vec<Waiting> {
    let read = |line: &str| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}"));
    WAITING.lines().map(read).collect()
}

/// A request of a device that has the server's data.
async fn request_with(server: &Server, ops: Vec<Waiting>) -> Request {
    let mut device = Device::new();
    device.sync(server, at(-60)).await;
    let mut request = device.ask(at(0));
    request.zone = Some("UTC".into());
    request.ops = ops;
    request
}

/// A waiting change with the text `op`.
fn waiting(seq: u64, op: impl Into<String>) -> Waiting {
    Waiting {
        seq,
        at: at(-30),
        zone: "UTC".into(),
        seed: format!("seed {seq}"),
        made: Vec::new(),
        op: op.into(),
    }
}

/// The stored text is read and written the same again: no argument was renamed or left out.
#[test]
fn a_stored_queue_stays_readable() {
    let mut names = Vec::new();
    for (line, waiting) in WAITING.lines().zip(stored_queue()) {
        assert_eq!(serde_json::to_string(&waiting).unwrap(), line);
        let op = replay::read(&waiting, &Vec::new()).unwrap_or_else(|| panic!("{line}"));
        assert_eq!(serde_json::to_string(&op).unwrap(), waiting.op);
        let value: Value = serde_json::from_str(&waiting.op).unwrap();
        let (name, arguments) = value.as_object().unwrap().iter().next().unwrap();
        names.push(name.clone());
        // Every argument is there: a renamed one would silently become `None`.
        let has_null = arguments.as_object().unwrap().values().any(Value::is_null);
        assert!(!has_null, "{line}");
    }
    names.sort();
    names.dedup();
    assert_eq!(names, super::fields::names_of_all());
}

/// The server still makes every one of them.
#[tokio::test]
async fn a_stored_queue_is_still_made() {
    let server = Server::new();
    let queue = stored_queue();
    let last = queue.len() as u64;
    let answer = server
        .answer(&request_with(&server, queue).await, at(3600))
        .await;
    assert_eq!(answer.refused, []);
    assert_eq!(answer.done, last);
    let book = server.book().await;
    let task = task(&book, "Oat milk");
    assert_eq!(task.description.as_deref(), Some("two *litres*"));
    assert_eq!(task.due.unwrap().to_string(), "2026-11-20");
    assert_eq!(tags_on(&book, "Oat milk"), ["store"]);
    assert_eq!((task.actions.len(), task.timer_actions.len()), (1, 1));
    let events: Vec<&str> = book.events.iter().map(|(_, e)| e.name.as_str()).collect();
    assert_eq!(events, ["Other trip"]);
    let plans = book.event_templates.iter();
    let mut plans: Vec<&str> = plans.map(|(_, plan)| plan.name.as_str()).collect();
    plans.sort_unstable();
    assert_eq!(plans, ["Holiday", "Other trip"]);
    assert_eq!((book.task_templates.len(), book.views.len()), (1, 0));
    let expected = [
        "Bag", "Oat milk", "Old one", "Pack", "Shopping", "shoes", "socks",
    ];
    assert_eq!(titles(&book), expected);
    assert!(book.settings().keep_completed);
}

/// What can't be read, isn't known, or breaks a rule is refused by itself, with its number and
/// a code. The changes before and after it are made.
#[tokio::test]
async fn a_change_that_cannot_be_read_stops_nothing() {
    let server = Server::new();
    let gone = "00000000-0000-4000-8000-000000000000";
    let ops = [
        create("first").to_string(),
        "not JSON".into(),
        String::new(),
        "null".into(),
        "[]".into(),
        r#"{"WipeEverything":{"sure":true}}"#.into(),
        r#"{"UpdateTaskTitle":{"task":"x"}}"#.into(),
        r#"{"UpdateTaskTitle":{"task":7,"title":[]}}"#.into(),
        format!("{}{}", "[".repeat(5000), "]".repeat(5000)),
        retitle(gone, "title").to_string(),
        create("").to_string(),
        create("bad\u{202e}title").to_string(),
        create_view("View", gone).to_string(),
        check("not a handle", "", true).to_string(),
        create("last").to_string(),
    ];
    let count = ops.len() as u64;
    let ops = (1..).zip(ops).map(|(seq, op)| waiting(seq, op)).collect();
    let answer = server
        .answer(&request_with(&server, ops).await, at(0))
        .await;
    assert_eq!(answer.done, count);
    let refused: Vec<(u64, &str)> = answer
        .refused
        .iter()
        .map(|refused| (refused.seq, refused.code.as_str()))
        .collect();
    let unreadable = (2..=9).map(|seq| (seq, "sync_unreadable"));
    let others = [
        (10, "task_gone"),
        (11, "title_empty"),
        (12, "title_chars"),
        (13, "tag_gone"),
        (14, "task_gone"),
    ];
    assert_eq!(refused, unreadable.chain(others).collect::<Vec<_>>());
    assert_eq!(titles(&server.book().await), ["first", "last"]);
}

/// The device shows refused changes until the owner has seen them, and at most 20 of them.
#[tokio::test]
async fn refused_changes_are_shown_until_they_were_seen() {
    let (server, mut one, mut two) = two_devices(&[create("Milk"), create("Bread")]).await;
    let milk = task_id(&one.book(), "Milk");
    one.done(json!({"DeleteTask": {"task": milk}}), at(1));
    one.sync(&server, at(2)).await;
    for i in 0..30 {
        two.done(retitle(&milk, &format!("title {i}")), at(3 + i));
    }
    two.sync(&server, at(60)).await;
    assert_eq!(two.status().refused, vec!["task_gone"; 20]);
    // The next answer doesn't clear them.
    two.sync(&server, at(61)).await;
    assert_eq!(two.status().refused.len(), 20);
    two.work(|tx| Ok(copy::forget_refused(tx)?)).unwrap();
    assert_eq!(two.status().refused, [""; 0]);
    settle(&server, &mut one, &mut two, at(62)).await;
}
