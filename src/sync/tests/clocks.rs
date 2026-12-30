//! Devices whose clock is wrong: what counts is the true order of the changes.

use super::*;
use crate::clock::DAY;

/// The true order decides, also when a clock is hours or years ahead or behind.
#[tokio::test]
async fn a_wrong_clock_does_not_change_which_change_is_later() {
    let year = 365 * 24 * 3600;
    for ahead in [3 * 3600, -3 * 3600, 60, -60, 20 * year, -20 * year] {
        for is_wrong_one_later in [false, true] {
            let (server, _, mut two) = two_devices(&[create("Milk")]).await;
            let mut one = Device::ahead(ahead);
            one.sync(&server, at(-1)).await;
            let milk = task_id(&two.book(), "Milk");
            let (wrong_at, right_at) = match is_wrong_one_later {
                true => (at(200), at(100)),
                false => (at(100), at(200)),
            };
            one.done(retitle(&milk, "wrong clock"), wrong_at);
            two.done(retitle(&milk, "right clock"), right_at);
            two.sync(&server, at(300)).await;
            let book = settle(&server, &mut one, &mut two, at(300)).await;
            let expected = match is_wrong_one_later {
                true => "wrong clock",
                false => "right clock",
            };
            assert_eq!(titles(&book), [expected], "{ahead} s ahead");
        }
    }
}

/// The times that are stored are those of the server's clock, on the device too once it has
/// synced.
#[tokio::test]
async fn times_are_corrected_to_the_clock_of_the_server() {
    for ahead in [7200, -7200, 6] {
        let (server, _, mut two) = two_devices(&[]).await;
        let mut one = Device::ahead(ahead);
        one.sync(&server, at(0)).await;
        one.done(create("Milk"), at(10));
        assert_eq!(task(&one.book(), "Milk").created_at, at(10 + ahead));
        let book = settle(&server, &mut one, &mut two, at(40)).await;
        assert_eq!(task(&book, "Milk").created_at, at(10), "{ahead}");
    }
}

/// A difference of up to 5 seconds is left alone: then the server makes what the device has
/// already.
#[tokio::test]
async fn a_small_difference_is_not_corrected() {
    for ahead in [-5, -1, 1, 5] {
        let (server, _, mut two) = two_devices(&[]).await;
        let mut one = Device::ahead(ahead);
        one.sync(&server, at(0)).await;
        one.done(create("Milk"), at(10));
        let request = one.ask(at(40));
        let answer = server.answer(&request, at(40)).await;
        assert_eq!(one.take(&request, answer, at(40)), Taken::Copied(false));
        let book = settle(&server, &mut one, &mut two, at(40)).await;
        assert_eq!(task(&book, "Milk").created_at, at(10 + ahead), "{ahead}");
    }
}

/// No change is from the future, also when its time and that of the request don't fit
/// together, and one is at most a year old.
#[tokio::test]
async fn a_change_is_never_from_the_future_or_very_old() {
    for (made_at, expected) in [
        (at(500), at(100)),
        (i64::MAX, at(100)),
        (at(0) + 1000 * DAY, at(100)),
        (at(0) - 1000 * DAY, at(100) - 365 * DAY),
        (i64::MIN, at(100) - 365 * DAY),
    ] {
        let (server, mut one, _) = two_devices(&[]).await;
        one.done(create("Milk"), at(1));
        let mut request = one.ask(at(100));
        request.ops[0].at = made_at;
        let answer = server.answer(&request, at(100)).await;
        assert_eq!(answer.refused, [], "{made_at}");
        let book = server.book().await;
        assert_eq!(task(&book, "Milk").created_at, expected, "{made_at}");
    }
    // The clock of the request at its ends.
    for now in [i64::MIN, i64::MAX, 0] {
        let (server, mut one, _) = two_devices(&[]).await;
        one.done(create("Milk"), at(1));
        let mut request = one.ask(at(100));
        request.now = now;
        assert_eq!(server.answer(&request, at(100)).await.done, 1, "{now}");
        let created_at = task(&server.book().await, "Milk").created_at;
        let year = at(100) - 365 * DAY..=at(100);
        assert!(year.contains(&created_at), "{now}: {created_at}");
    }
}

/// The clock of a device is set back between two changes, within a request and between two:
/// the second one still counts as later.
#[tokio::test]
async fn a_clock_that_is_set_back_keeps_the_order() {
    for is_sent_between in [false, true] {
        let (server, _, mut two) = two_devices(&[create("Milk")]).await;
        let mut one = Device::ahead(3600);
        one.sync(&server, at(0)).await;
        let milk = task_id(&two.book(), "Milk");
        one.done(retitle(&milk, "first"), at(10));
        if is_sent_between {
            one.sync(&server, at(11)).await;
        }
        one.ahead = 0;
        one.done(retitle(&milk, "second"), at(20));
        let book = settle(&server, &mut one, &mut two, at(30)).await;
        assert_eq!(titles(&book), ["second"], "{is_sent_between}");
    }
}

/// "Today" is that of the device's own zone when a change is made, not that of the owner's
/// other device, and the server remembers the zone of the page that was opened last.
#[tokio::test]
async fn a_change_is_made_in_the_zone_of_its_device() {
    let (server, mut one, _) = two_devices(&[create("Milk")]).await;
    let milk = task_id(&one.book(), "Milk");
    // 12:00 UTC is 02:00 on the next day there.
    let mut two = Device::new().in_zone("Pacific/Kiritimati");
    two.sync(&server, at(0)).await;
    one.done(create("Bread"), at(1));
    one.sync(&server, at(2)).await;
    two.done(
        json!({"DelayTask": {"task": milk, "to": "tomorrow"}}),
        at(3),
    );
    let shown = task(&two.book(), "Milk").due;
    let book = settle(&server, &mut one, &mut two, at(4)).await;
    assert_eq!(task(&book, "Milk").due, shown);
    assert_eq!(shown.unwrap().to_string(), "2026-11-10");
    let zone = book.settings().time_zone;
    assert_eq!(zone.as_deref(), Some("Pacific/Kiritimati"));
}
