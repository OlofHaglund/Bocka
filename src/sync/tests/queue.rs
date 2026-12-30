//! Every waiting change is made once and in order, whatever happens to the requests and
//! answers, and none is lost.

use super::*;
use crate::sync::{MAX_OPS, REQUEST_LIMIT_BYTES};

/// A request that arrives twice, or whose answer was lost so that the device sends its changes
/// again, is made once.
#[tokio::test]
async fn a_change_that_is_sent_again_is_made_once() {
    let (server, mut one, mut two) = two_devices(&[]).await;
    one.done(create("Milk #food"), at(1));
    let first = one.ask(at(2));
    server.answer(&first, at(2)).await;
    let after = server.texts().await;
    // The same request again: the network sent it twice.
    let again = server.answer(&first, at(3)).await;
    assert_eq!((again.done, again.refused.len()), (1, 0));
    assert_equal(&server.texts().await, &after, "sent twice");
    // The answer is lost and more has changed: both are sent, one is new.
    one.done(create("Bread"), at(4));
    let second = one.ask(at(5));
    assert_eq!(second.ops.len(), 2);
    server.answer(&second, at(5)).await;
    let book = settle(&server, &mut one, &mut two, at(6)).await;
    assert_eq!(titles(&book), ["Bread", "Milk"]);
    // An old request that arrives late changes nothing, not even a title changed since.
    one.done(retitle(&task_id(&book, "Milk"), "Oat milk"), at(7));
    one.sync(&server, at(8)).await;
    let after = server.texts().await;
    for old in [&first, &second] {
        server.answer(old, at(9)).await;
        assert_equal(&server.texts().await, &after, "an old request");
    }
}

/// Only the device that sent a change counts: two devices have the same numbers.
#[tokio::test]
async fn the_numbers_of_two_devices_are_their_own() {
    let (server, mut one, mut two) = two_devices(&[]).await;
    assert_ne!(one.status().device, two.status().device);
    one.done(create("Milk"), at(1));
    two.done(create("Bread"), at(1));
    assert_eq!(one.waiting()[0].seq, two.waiting()[0].seq);
    let book = settle(&server, &mut one, &mut two, at(2)).await;
    assert_eq!(titles(&book), ["Bread", "Milk"]);
}

/// More than 100 changes go in several requests, in order; none is larger than the server
/// takes.
#[tokio::test]
async fn many_changes_go_in_several_requests() {
    let (server, mut one, mut two) = two_devices(&[create("Milk")]).await;
    let milk = task_id(&one.book(), "Milk");
    for i in 1..=250 {
        one.done(retitle(&milk, &format!("title {i}")), at(i));
    }
    let mut sizes = Vec::new();
    while !one.waiting().is_empty() {
        let request = one.ask(at(300));
        sizes.push(request.ops.len());
        let answer = server.answer(&request, at(300)).await;
        one.take(&request, answer, at(300));
        // What still waits is always on top of what the server has.
        assert_eq!(titles(&one.book()), ["title 250"]);
    }
    assert_eq!(sizes, [MAX_OPS, MAX_OPS, 50]);
    let book = settle(&server, &mut one, &mut two, at(301)).await;
    assert_eq!(titles(&book), ["title 250"]);
}

/// Long texts fill a request before there are 100 changes. Quotes and line breaks are the
/// worst: each becomes several characters.
#[tokio::test]
async fn long_changes_stay_below_the_limit_of_a_request() {
    for text in ["\"".repeat(1996), "\n\\".repeat(998), "🛒".repeat(1996)] {
        let text = format!("x{text}");
        let (server, mut one, mut two) = two_devices(&[create("Milk")]).await;
        let milk = task_id(&one.book(), "Milk");
        for i in 1..=150 {
            one.done(describe(&milk, &format!("{text}{i:03}")), at(i));
        }
        let mut rounds = 0;
        while !one.waiting().is_empty() {
            let request = one.ask(at(200));
            assert!(!request.ops.is_empty());
            let size = serde_json::to_string(&request).unwrap().len();
            assert!(size <= REQUEST_LIMIT_BYTES, "{size} bytes");
            let answer = server.answer(&request, at(200)).await;
            one.take(&request, answer, at(200));
            rounds += 1;
        }
        assert!((2..10).contains(&rounds), "{rounds}");
        let book = settle(&server, &mut one, &mut two, at(201)).await;
        let description = task(&book, "Milk").description.unwrap();
        assert!(description.ends_with("150"));
    }
}

/// The longest changes, event templates full of tasks: a hundred of them would be several times
/// the limit, so fewer go at once.
#[tokio::test]
async fn the_longest_changes_stay_below_the_limit_too() {
    let (server, mut one, mut two) = two_devices(&[create("Pack #trip")]).await;
    let tag = id_of(&one.book(), "trip");
    one.done(create_plan("Trip", &tag), at(0));
    let trip = one
        .book()
        .event_templates
        .iter()
        .next()
        .unwrap()
        .0
        .to_owned();
    for i in 1..=100 {
        let line = format!("\t\t{}{i:03}", "🛒".repeat(190));
        let mut op = create_plan("Trip", &tag);
        op["SaveEventTemplate"]["id"] = json!(trip);
        op["SaveEventTemplate"]["tasks"] = json!([line.as_str(); 50].join("\n"));
        one.done(op, at(i));
    }
    let mut sent = Vec::new();
    while !one.waiting().is_empty() {
        let request = one.ask(at(200));
        let size = serde_json::to_string(&request).unwrap().len();
        assert!(size <= REQUEST_LIMIT_BYTES, "{size} bytes");
        sent.push(request.ops.len());
        let answer = server.answer(&request, at(200)).await;
        one.take(&request, answer, at(200));
    }
    assert!(sent.len() > 5 && !sent.contains(&0), "{sent:?}");
    let book = settle(&server, &mut one, &mut two, at(201)).await;
    let (_, trip) = book.event_templates.iter().next().unwrap();
    assert!(trip.lines.len() == 50 && trip.lines[49].text.ends_with("100"));
}

/// Two tabs of one browser share the copy and send the same changes at the same time. The
/// slower answer is dropped, and nothing is made twice or lost.
#[tokio::test]
async fn two_tabs_that_ask_at_the_same_time() {
    let (server, mut one, mut two) = two_devices(&[]).await;
    one.done(create("Milk"), at(1));
    let (tab, other_tab) = (one.ask(at(2)), one.ask(at(2)));
    assert_eq!(tab.cursor, other_tab.cursor);
    let answer = server.answer(&tab, at(2)).await;
    let other_answer = server.answer(&other_tab, at(2)).await;
    assert_eq!(
        one.take(&other_tab, other_answer, at(3)),
        Taken::Copied(false)
    );
    let before = one.saved.clone();
    assert_eq!(one.take(&tab, answer, at(3)), Taken::Outdated);
    assert_equal(&one.saved, &before, "nothing of it is taken");
    let book = settle(&server, &mut one, &mut two, at(4)).await;
    assert_eq!(titles(&book), ["Milk"]);
}

/// An answer to a question that is no longer current is dropped, also when it has less than
/// the copy.
#[tokio::test]
async fn an_answer_to_an_old_question_is_dropped() {
    let (server, mut one, mut two) = two_devices(&[create("Milk")]).await;
    let milk = task_id(&one.book(), "Milk");
    let old = one.ask(at(1));
    let old_answer = server.answer(&old, at(1)).await;
    two.done(retitle(&milk, "Oat milk"), at(2));
    two.sync(&server, at(3)).await;
    one.sync(&server, at(4)).await;
    assert_eq!(one.take(&old, old_answer, at(5)), Taken::Outdated);
    assert_eq!(titles(&one.book()), ["Oat milk"]);
    settle(&server, &mut one, &mut two, at(6)).await;
}

/// Nothing changed on the server: an answer that is older than another one to the same
/// question doesn't bring back changes that the server has handled since.
#[tokio::test]
async fn an_answer_from_before_the_last_change_is_dropped() {
    let (server, mut one, mut two) = two_devices(&[create("Milk")]).await;
    let early = one.ask(at(1));
    let early_answer = server.answer(&early, at(1)).await;
    let gone = "00000000-0000-4000-8000-000000000000";
    one.done(create("Bread"), at(2));
    let mut request = one.ask(at(3));
    // The server refuses it, so the number of its last change stays.
    request.ops[0].op = retitle(gone, "x").to_string();
    let answer = server.answer(&request, at(3)).await;
    assert_eq!(answer.cursor, request.cursor);
    assert_eq!(answer.done, request.ops[0].seq);
    one.take(&request, answer, at(3));
    assert_eq!(titles(&one.book()), ["Milk"]);
    assert_eq!(one.take(&early, early_answer, at(4)), Taken::Outdated);
    assert_eq!(one.waiting(), []);
    settle(&server, &mut one, &mut two, at(5)).await;
}

/// A change made while a request is on its way survives the answer and is sent next; so does
/// one of the same field as a change that the answer brings.
#[tokio::test]
async fn a_change_made_during_a_request_survives() {
    let (server, mut one, mut two) = two_devices(&[create("Milk"), create("Bread")]).await;
    let milk = task_id(&one.book(), "Milk");
    two.done(retitle(&milk, "from two"), at(1));
    two.sync(&server, at(2)).await;
    one.done(create("Eggs"), at(3));
    let request = one.ask(at(4));
    let answer = server.answer(&request, at(4)).await;
    one.done(retitle(&milk, "from one"), at(5));
    one.done(create("Tea"), at(5));
    // The other device's title is behind this one's, so nothing looks different.
    assert_eq!(one.take(&request, answer, at(6)), Taken::Copied(false));
    assert_eq!(titles(&one.book()), ["Bread", "Eggs", "Tea", "from one"]);
    assert_eq!(one.waiting().len(), 2);
    // The copy of the server's records is the server's, not the device's.
    assert_equal(&one.originals(), &server.texts().await, "the originals");
    let book = settle(&server, &mut one, &mut two, at(7)).await;
    assert_eq!(titles(&book), ["Bread", "Eggs", "Tea", "from one"]);
}

/// A waiting change that can't be made on the new copy stays in the queue: only the server
/// decides. The device doesn't show it any more, and says so once it was refused.
#[tokio::test]
async fn a_waiting_change_that_no_longer_fits_is_decided_by_the_server() {
    let (server, mut one, mut two) = two_devices(&[create("Milk")]).await;
    let milk = task_id(&one.book(), "Milk");
    two.done(json!({"DeleteTask": {"task": milk}}), at(1));
    two.sync(&server, at(2)).await;
    let request = one.ask(at(3));
    let answer = server.answer(&request, at(3)).await;
    one.done(retitle(&milk, "Oat milk"), at(4));
    one.done(create("Bread"), at(5));
    one.take(&request, answer, at(6));
    assert_eq!(titles(&one.book()), ["Bread"]);
    assert_eq!((one.waiting().len(), one.status().refused.len()), (2, 0));
    let book = settle(&server, &mut one, &mut two, at(7)).await;
    assert_eq!(titles(&book), ["Bread"]);
    assert_eq!(one.status().refused, ["task_gone"]);
}

/// A change that fails on the device, or changes nothing, is neither made nor sent.
#[tokio::test]
async fn a_change_that_fails_or_does_nothing_is_not_queued() {
    let (_, mut one, _) = two_devices(&[create("Milk")]).await;
    let before = one.saved.clone();
    assert_eq!(one.refused(create(""), at(1)), "title_empty");
    assert_eq!(one.refused(retitle("x", "title"), at(1)), "task_gone");
    assert_equal(&one.saved, &before, "failed changes");
    assert_eq!(one.ask(at(2)).ops, []);
    let (_, last) = one
        .saved
        .iter()
        .find(|((t, _), _)| *t == "sync_state")
        .unwrap();
    assert!(last.contains("\"last_seq\":1"), "only the task: {last}");
}

/// The answer says whether the copy looks different, so that the page is only drawn again when
/// it is: not for the changes this device made itself.
#[tokio::test]
async fn the_answer_says_whether_anything_changed() {
    let (server, mut one, mut two) = two_devices(&[create("Milk")]).await;
    let milk = task_id(&one.book(), "Milk");
    let exchange = async |device: &mut Device, now| {
        let request = device.ask(now);
        let answer = server.answer(&request, now).await;
        device.take(&request, answer, now)
    };
    one.done(retitle(&milk, "Oat milk"), at(1));
    assert_eq!(exchange(&mut one, at(2)).await, Taken::Copied(false));
    assert_eq!(exchange(&mut one, at(3)).await, Taken::Copied(false));
    assert_eq!(exchange(&mut two, at(3)).await, Taken::Copied(true));
    assert_eq!(exchange(&mut two, at(4)).await, Taken::Copied(false));
}

/// Asking when nothing is new writes nothing on the server, except the time of the last
/// contact, and that only every ten minutes.
#[tokio::test]
async fn asking_for_nothing_new_writes_nothing() {
    let (server, mut one, _) = two_devices(&[create("Milk")]).await;
    one.sync(&server, at(0)).await;
    let before = server.table("devices").await;
    one.sync(&server, at(300)).await;
    assert_eq!(server.table("devices").await, before);
    one.sync(&server, at(700)).await;
    assert_ne!(server.table("devices").await, before);
}
