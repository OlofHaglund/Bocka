//! Tests for the actions "Change the title" and "Notify my devices" (TK014,
//! `design/timer.md` "Actions"): their settings, and above all which title a task has
//! after timers, checks, unchecks and the owner's own titles in different orders
//! (TK014-A1). Expected values are the validation checks and abuse cases of
//! `user-stories/TK014-More-Actions.md`. "Now" is [`NOW`], Sunday 2026-11-08 12:00 UTC.
//! The notifications themselves are in `reminders/tests/action_notifications.rs`,
//! backups in `backup/tests/more_actions.rs`, the page in `scripts/browser-test.py`.

use super::snapshot;
use super::{
    NOW, UNKNOWN, add,
    app::{
        delete_task, get_detail, save_actions, set_parent, undo_delete_task, update_dates,
        update_title,
    },
    bounded, count, names_on, seed,
    subtasks::{code, recurring, sub},
    timers::{begin, pass, set},
};
use crate::auth::tests::data::{remove_rows, remove_tasks, tasks, world};
use crate::{
    storage::file::Storage,
    tasks::{actions::ActionKind, messages::task_error_message, recurrence::RecurFields},
};

/// The due date of the repeating tasks, a Monday.
const DUE: &str = "2026-11-09";

/// The title of the task and, when one waits to come back, `|` and that title.
async fn look(storage: &Storage, task: &str) -> String {
    let task = snapshot(storage, task).await;
    let title = task.title;
    (task.original_title).map_or(title.clone(), |original| format!("{title}|{original}"))
}

/// The due date of the task, empty for none.
async fn due(storage: &Storage, task: &str) -> String {
    let detail = get_detail(storage, task).await.unwrap();
    detail.due_date.unwrap_or_default()
}

/// Saves the rule "every Monday" with the last day `until`, or no rule for `None`; the
/// due date stays.
async fn repeat(storage: &Storage, task: &str, until: Option<&str>) {
    let rule = RecurFields {
        recur: if until.is_some() { "weekly" } else { "" },
        weekday: if until.is_some() { "1" } else { "" },
        until: until.unwrap_or_default(),
        ..RecurFields::default()
    };
    let due = due(storage, task).await;
    update_dates(storage, task, &due, "", &rule, "")
        .await
        .unwrap();
}

/// Gives the task one `change_title` for `trigger`.
async fn retitle(storage: &Storage, task: &str, trigger: &str, title: &str) {
    let action = format!("change_title\t\t{title}");
    save_actions(storage, task, trigger, &action).await.unwrap();
}

/// The timer of the task runs out and changes its title.
async fn time_up(storage: &Storage, task: &str, title: &str) {
    retitle(storage, task, "timer_ended", title).await;
    begin(storage, task, 1, NOW).await;
    assert_eq!(pass(storage, NOW + 60).await, 1);
}

/// Checks or unchecks the task with the date its row shows; subtasks are confirmed.
async fn flip(storage: &Storage, task: &str, completed: bool) {
    let shown = due(storage, task).await;
    set(storage, task, completed, &shown, NOW).await.unwrap();
}

/// Does each step with the task and compares [`look`] after it. Steps: `timer <title>`
/// (its time is up, the title changes), `check`, `uncheck`, `type <title>` (the owner),
/// `on check <title>` (the action of the check; empty for none), `repeat <last day>`,
/// `no rule`, and `delete and undo`.
async fn play(storage: &Storage, task: &str, steps: &[(&str, &str)]) {
    for (n, (step, want)) in steps.iter().enumerate() {
        match step.split_once(' ').unwrap_or((step, "")) {
            ("timer", title) => time_up(storage, task, title).await,
            ("check", "") => flip(storage, task, true).await,
            ("uncheck", "") => flip(storage, task, false).await,
            ("type", title) => {
                update_title(storage, task, title, Some(NOW)).await.unwrap();
            }
            ("on", "check ") => drop(save_actions(storage, task, "completed", "").await.unwrap()),
            ("on", title) => {
                let title = title.strip_prefix("check ").unwrap();
                retitle(storage, task, "completed", title).await;
            }
            ("repeat", until) => repeat(storage, task, Some(until)).await,
            ("no", "rule") => repeat(storage, task, None).await,
            ("delete", "and undo") => {
                let token = delete_task(storage, task).await.unwrap();
                undo_delete_task(storage, &token, None).await.unwrap();
            }
            _ => panic!("unknown step {step}"),
        }
        let all: Vec<&str> = steps[..=n].iter().map(|(step, _)| *step).collect();
        assert_eq!(look(storage, task).await, *want, "after {all:?}");
    }
}

/// Plays every list of steps with a new repeating task "A".
async fn play_repeating(storage: &Storage, cases: &[&[(&str, &str)]]) {
    for steps in cases {
        let task = recurring(storage, "A", DUE).await;
        play(storage, &task, steps).await;
        remove_tasks(storage).await;
    }
}

/// Everything an action could touch, to prove that nothing was written.
async fn everything(storage: &Storage) -> String {
    world(storage).await
}

/// TK014: all types are saved in order for both triggers and come back; a title that
/// looks like markup or has a `#` that makes no tag is kept as it is.
#[tokio::test]
async fn all_types_are_saved() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    let long = "x".repeat(200);
    let raw = format!(
        "notify\t\t\nchange_title\t\t  Hang up  \ncreate_task\t1\tFold #home\nchange_title\t\t{long}\n\
         change_title\t\t<b>C# 1</b>\nnotify\t\t"
    );
    for trigger in ["completed", "timer_ended"] {
        let detail = save_actions(&storage, &task, trigger, &raw).await.unwrap();
        assert_eq!(get_detail(&storage, &task).await.unwrap(), detail);
        let list = if trigger == "completed" {
            detail.actions
        } else {
            detail.timer_actions
        };
        let got: Vec<(&str, &str, Option<i32>)> = list
            .iter()
            .map(|a| (a.kind.as_str(), a.text.as_str(), a.days))
            .collect();
        let want = [
            ("notify", "", None),
            ("change_title", "Hang up", None),
            ("create_task", "Fold #home", Some(1)),
            ("change_title", long.as_str(), None),
            ("change_title", "<b>C# 1</b>", None),
            ("notify", "", None),
        ];
        assert_eq!(got, want, "{trigger}");
    }
    assert_eq!(look(&storage, &task).await, "Wash");
}

/// TK014-A5: each wrong value has its code and changes nothing, also next to a right
/// line.
#[tokio::test]
async fn wrong_settings_are_refused() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    retitle(&storage, &task, "completed", "fine").await;
    let before = everything(&storage).await;
    let long = format!("change_title\t\t{}", "x".repeat(201));
    for (line, want) in [
        ("notify\t\tx", "action_invalid"),
        ("notify\t\t ", "action_invalid"),
        ("notify\t0\t", "action_invalid"),
        ("notify\t \t", "action_invalid"),
        ("notify\t", "action_invalid"),
        ("notify", "action_invalid"),
        ("Notify\t\t", "action_invalid"),
        ("change_title\t1\tx", "action_invalid"),
        ("change_title\t \tx", "action_invalid"),
        ("change_title\tx", "action_invalid"),
        ("change_title\t\tx #tag", "action_tag"),
        ("change_title\t\t#a/b x", "action_tag"),
        ("change_title\t\t#only", "title_empty"),
        ("change_title\t\t", "title_empty"),
        ("change_title\t\t  ", "title_empty"),
        (&long, "title_long"),
        ("change_title\t\ta\tb", "title_chars"),
        ("change_title\t\ta\u{0}b", "title_chars"),
        ("change_title\t\ta\u{202e}b", "title_chars"),
    ] {
        for trigger in ["completed", "timer_ended"] {
            let raw = format!("change_title\t\tok\n{line}");
            let r = save_actions(&storage, &task, trigger, &raw).await;
            assert_eq!(code(&r), want, "{line:.40?}");
        }
    }
    let eleven = ["notify\t\t"; 11].join("\n");
    let r = save_actions(&storage, &task, "completed", &eleven).await;
    assert_eq!(code(&r), "action_limit");
    let r = save_actions(&storage, UNKNOWN, "completed", "notify\t\t").await;
    assert_eq!(code(&r), "task_gone");
    assert_eq!(everything(&storage).await, before);
    let unknown = task_error_message("no such code");
    assert_ne!(task_error_message("action_tag"), unknown);
    for kind in ActionKind::ALL {
        assert_eq!(ActionKind::parse(kind.as_str()), Some(kind));
    }
}

/// TK014-A1: a task that doesn't repeat. Nothing comes back by itself; unchecking undoes
/// only the title of that check, and only when nobody changed it since.
#[tokio::test]
async fn titles_of_a_plain_task() {
    let storage = Storage::in_memory();
    let cases: [&[(&str, &str)]; 4] = [
        &[
            ("timer T", "T"),
            ("check", "T"),
            ("uncheck", "T"),
            ("on check C", "T"),
            ("check", "C"),
            ("check", "C"), // checked already
            ("uncheck", "T"),
            ("uncheck", "T"),
            ("check", "C"),
            ("uncheck", "T"),
        ],
        &[
            ("on check C", "A"),
            ("check", "C"),
            ("type X", "X"),
            ("uncheck", "X"),
            ("check", "C"),
            ("uncheck", "X"),
            ("on check ", "X"),
            ("check", "X"),
            ("uncheck", "X"),
        ],
        // The title that the check gives is the one it has.
        &[
            ("on check C", "A"),
            ("type C", "C"),
            ("check", "C"),
            ("uncheck", "C"),
        ],
        // What undoes a check is not kept with a deletion, as with created tasks.
        &[
            ("on check C", "A"),
            ("check", "C"),
            ("delete and undo", "C"),
            ("uncheck", "C"),
        ],
    ];
    for steps in cases {
        let task = add(&storage, "A", None, None).await;
        play(&storage, &task, steps).await;
    }
}

/// TK014-A1: the titles that a timer gave a repeating task. The first one comes back at
/// the next occurrence; a title the owner types, also with a `#tag`, wins.
#[tokio::test]
async fn titles_of_a_repeating_task_with_a_timer() {
    let storage = Storage::in_memory();
    play_repeating(
        &storage,
        &[
            &[
                ("timer T", "T|A"),
                ("check", "A"),
                ("uncheck", "T|A"),
                ("uncheck", "T|A"),
                ("check", "A"),
                ("check", "A"),
                ("uncheck", "A"),
                ("timer T", "T|A"),
                ("check", "A"),
            ],
            &[
                ("timer T", "T|A"),
                ("timer U", "U|A"),
                ("timer U", "U|A"),
                ("check", "A"),
                ("uncheck", "U|A"),
                ("check", "A"),
            ],
            &[
                ("timer T", "T|A"),
                ("type X", "X"),
                ("check", "X"),
                ("uncheck", "X"),
                ("timer T", "T|X"),
                ("check", "X"),
            ],
            &[
                ("timer T", "T|A"),
                ("type X #new", "X"),
                ("timer U", "U|X"),
                ("check", "X"),
                ("type Y #new", "Y"),
                ("uncheck", "Y"),
                ("check", "Y"),
            ],
            // The timer changes the title between a check and its uncheck.
            &[
                ("timer T", "T|A"),
                ("check", "A"),
                ("timer U", "U|A"),
                ("uncheck", "U|A"),
                ("check", "A"),
            ],
            // The action gives the first title itself.
            &[("timer T", "T|A"), ("timer A", "A|A"), ("check", "A")],
            &[("timer A", "A"), ("check", "A"), ("uncheck", "A")],
        ],
    )
    .await;
}

/// TK014-A1: the check itself changes the title, over several occurrences and with
/// unchecks between them. The first title is never lost and the actions work from it.
#[tokio::test]
async fn titles_when_the_check_changes_them() {
    let storage = Storage::in_memory();
    play_repeating(
        &storage,
        &[
            &[
                ("on check C", "A"),
                ("check", "C|A"),
                ("uncheck", "A"),
                ("check", "C|A"),
                ("check", "C|A"),
                ("uncheck", "C|A"),
                ("check", "C|A"),
                ("check", "C|A"),
                ("uncheck", "C|A"),
                ("uncheck", "C|A"),
                ("on check ", "C|A"),
                ("check", "A"),
                ("uncheck", "C|A"),
                ("check", "A"),
            ],
            &[
                ("on check C", "A"),
                ("timer T", "T|A"),
                ("check", "C|A"),
                ("uncheck", "T|A"),
                ("check", "C|A"),
                ("timer T", "T|A"),
                ("uncheck", "T|A"),
                ("check", "C|A"),
                ("check", "C|A"),
            ],
            &[
                ("on check C", "A"),
                ("check", "C|A"),
                ("type X", "X"),
                ("uncheck", "X"),
                ("check", "C|X"),
                ("check", "C|X"),
                ("uncheck", "C|X"),
                ("on check D", "C|X"),
                ("check", "D|X"),
                ("uncheck", "C|X"),
            ],
        ],
    )
    .await;
}

/// TK014-A1: at the last occurrence the title stays, and unchecking puts back what that
/// check changed. After that, with a later last day, the first title comes back.
#[tokio::test]
async fn titles_at_the_last_occurrence() {
    let storage = Storage::in_memory();
    play_repeating(
        &storage,
        &[
            &[
                ("timer T", "T|A"),
                ("repeat 2026-11-09", "T|A"),
                ("check", "T|A"),
                ("uncheck", "T|A"),
                ("repeat 2026-11-30", "T|A"),
                ("check", "A"),
            ],
            &[
                ("repeat 2026-11-09", "A"),
                ("on check C", "A"),
                ("check", "C"),
                ("uncheck", "A"),
                ("timer T", "T|A"),
                ("check", "C|A"),
                ("uncheck", "T|A"),
                ("repeat 2026-11-16", "T|A"),
                ("check", "C|A"),
                ("check", "C|A"),
                ("uncheck", "C|A"),
            ],
            &[
                ("timer T", "T|A"),
                ("repeat 2026-11-09", "T|A"),
                ("check", "T|A"),
                ("type X", "X"),
                ("uncheck", "X"),
                ("repeat 2026-11-30", "X"),
                ("check", "X"),
            ],
        ],
    )
    .await;
}

/// TK014-A1: removing the rule keeps the title of now for good, also when the task
/// repeats again later; changing the rule doesn't.
#[tokio::test]
async fn titles_when_the_rule_goes() {
    let storage = Storage::in_memory();
    play_repeating(
        &storage,
        &[
            &[
                ("timer T", "T|A"),
                ("no rule", "T"),
                ("check", "T"),
                ("uncheck", "T"),
                ("repeat ", "T"),
                ("check", "T"),
            ],
            // The last check can't be undone any more: the dates are the owner's.
            &[
                ("timer T", "T|A"),
                ("check", "A"),
                ("no rule", "A"),
                ("uncheck", "A"),
                ("repeat ", "A"),
                ("check", "A"),
            ],
            &[
                ("timer T", "T|A"),
                ("repeat 2026-12-28", "T|A"),
                ("check", "A"),
            ],
        ],
    )
    .await;
}

/// TK014-A1: a deletion and Undo keep the title that comes back.
#[tokio::test]
async fn titles_after_undoing_a_deletion() {
    let storage = Storage::in_memory();
    play_repeating(
        &storage,
        &[
            &[
                ("timer T", "T|A"),
                ("delete and undo", "T|A"),
                ("check", "A"),
            ],
            &[
                ("on check C", "A"),
                ("check", "C|A"),
                ("delete and undo", "C|A"),
                ("check", "C|A"),
                ("on check ", "C|A"),
                ("check", "A"),
            ],
        ],
    )
    .await;
    // With its parent.
    let parent = recurring(&storage, "P", DUE).await;
    let child = sub(&storage, &parent, "s", 1).await;
    time_up(&storage, &child, "T").await;
    let token = delete_task(&storage, &parent).await.unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(look(&storage, &child).await, "T|s");
    flip(&storage, &parent, true).await;
    assert_eq!(look(&storage, &child).await, "s");
}

/// TK014-A1: adding a tag by typing it in the title field doesn't change the title, so
/// the first one still comes back; otherwise it is lost without the owner touching it.
#[tokio::test]
async fn a_tag_typed_in_the_title_keeps_the_first_title() {
    let storage = Storage::in_memory();
    let task = recurring(&storage, "Wash", DUE).await;
    time_up(&storage, &task, "Hang up").await;
    let typed = "Hang up #home";
    update_title(&storage, &task, typed, Some(NOW))
        .await
        .unwrap();
    assert_eq!(names_on(&storage, &task).await, ["home"]);
    flip(&storage, &task, true).await;
    assert_eq!(look(&storage, &task).await, "Wash");
}

/// TK014-A1: the subtasks of a repeating parent get their first titles back when the
/// parent moves on, and unchecking the parent undoes that. With the parent or before it.
#[tokio::test]
async fn titles_of_subtasks_of_a_repeating_parent() {
    let storage = Storage::in_memory();
    let parent = recurring(&storage, "P", DUE).await;
    let a = sub(&storage, &parent, "a", 1).await;
    let b = sub(&storage, &parent, "b", 2).await;
    let now = async |step: &str, want: [&str; 3]| {
        let mut got = Vec::new();
        for task in [&parent, &a, &b] {
            got.push(look(&storage, task).await);
        }
        assert_eq!(got, want, "{step}");
    };
    // Timers; a is checked alone before the parent, b together with it.
    time_up(&storage, &parent, "PT").await;
    time_up(&storage, &a, "aT").await;
    now("timers", ["PT|P", "aT|a", "b"]).await;
    flip(&storage, &a, true).await;
    now("a alone", ["PT|P", "aT|a", "b"]).await;
    flip(&storage, &parent, true).await;
    now("all", ["P", "a", "b"]).await;
    flip(&storage, &parent, false).await;
    now("undone", ["PT|P", "aT|a", "b"]).await;
    flip(&storage, &parent, true).await;
    now("again", ["P", "a", "b"]).await;

    // Their checks change titles, too.
    for (task, title) in [(&parent, "PC"), (&a, "aC"), (&b, "bC")] {
        retitle(&storage, task, "completed", title).await;
    }
    flip(&storage, &a, true).await;
    now("a alone", ["P", "aC|a", "b"]).await;
    flip(&storage, &a, false).await;
    now("a alone undone", ["P", "a", "b"]).await;
    flip(&storage, &a, true).await;
    flip(&storage, &parent, true).await;
    // a was checked before: its first title is back. b's check changed it just now.
    now("all", ["PC|P", "a", "bC|b"]).await;
    flip(&storage, &parent, false).await;
    now("undone", ["P", "aC|a", "b"]).await;
    flip(&storage, &parent, true).await;
    now("again", ["PC|P", "aC|a", "bC|b"]).await;
    // The owner's title of a subtask stays, whatever happens to the parent.
    update_title(&storage, &a, "mine", Some(NOW)).await.unwrap();
    flip(&storage, &parent, false).await;
    now("undone", ["P", "mine", "b"]).await;
    flip(&storage, &parent, true).await;
    flip(&storage, &parent, true).await;
    now("two more", ["PC|P", "aC|mine", "bC|b"]).await;
}

/// TK014-A1: the subtasks of a plain parent, and those completed with the last
/// occurrence, keep the titles of their check; each uncheck undoes its own task.
#[tokio::test]
async fn titles_of_subtasks_that_stay_checked() {
    let storage = Storage::in_memory();
    let plain = add(&storage, "P", None, None).await;
    let last = recurring(&storage, "P", DUE).await;
    repeat(&storage, &last, Some(DUE)).await;
    for (id, parent) in [(&plain, &plain), (&last, &last)] {
        let child = sub(&storage, id, "s", 1).await;
        retitle(&storage, parent, "completed", "PC").await;
        retitle(&storage, &child, "completed", "sC").await;
        flip(&storage, parent, true).await;
        assert_eq!(look(&storage, parent).await, "PC");
        assert_eq!(look(&storage, &child).await, "sC");
        flip(&storage, parent, false).await;
        assert_eq!(look(&storage, parent).await, "P");
        assert_eq!(look(&storage, &child).await, "sC");
        flip(&storage, &child, false).await;
        assert_eq!(look(&storage, &child).await, "s");
    }
}

/// TK014-A1: a task whose title changed before it became a subtask keeps it. One that is
/// dragged out and back (Undo) still gets its first title back, and one that was dragged
/// out between the check and the uncheck of the parent does, too.
#[tokio::test]
async fn titles_when_a_task_moves_between_parents() {
    let storage = Storage::in_memory();
    let parent = recurring(&storage, "P", DUE).await;
    let task = add(&storage, "s", None, None).await;
    time_up(&storage, &task, "T").await;
    set_parent(&storage, &task, &parent).await.unwrap();
    flip(&storage, &parent, true).await;
    assert_eq!(look(&storage, &task).await, "T");

    time_up(&storage, &task, "U").await;
    assert_eq!(look(&storage, &task).await, "U|T");
    set_parent(&storage, &task, "").await.unwrap();
    set_parent(&storage, &task, &parent).await.unwrap();
    flip(&storage, &parent, true).await;
    assert_eq!(look(&storage, &task).await, "T");

    retitle(&storage, &task, "completed", "C").await;
    flip(&storage, &parent, true).await;
    assert_eq!(look(&storage, &task).await, "C|T");
    set_parent(&storage, &task, "").await.unwrap();
    flip(&storage, &parent, false).await;
    assert_eq!(look(&storage, &task).await, "T");
    flip(&storage, &parent, true).await;
    assert_eq!(look(&storage, &task).await, "T");
}

/// TK014-A1: "The same when the repeat rule is removed" holds for the subtasks, too.
#[tokio::test]
async fn removing_the_rule_of_a_parent_keeps_its_subtasks_titles() {
    let storage = Storage::in_memory();
    let parent = recurring(&storage, "P", DUE).await;
    let child = sub(&storage, &parent, "s", 1).await;
    time_up(&storage, &child, "T").await;
    repeat(&storage, &parent, None).await;
    repeat(&storage, &parent, Some("")).await;
    flip(&storage, &parent, true).await;
    assert_eq!(look(&storage, &child).await, "T");
}

/// TK014-A1: two checks of a repeating task at once, and a timer that ends at the moment
/// of a check: in both orders and at the same time. One check counts, and the first title is not lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn titles_when_two_things_happen_at_once() {
    for rival in ["check", "timer"] {
        for (round, rival_first) in [Some(true), Some(false)]
            .into_iter()
            .chain([None; 10])
            .enumerate()
        {
            let storage = Storage::in_memory();
            let task = recurring(&storage, "A", DUE).await;
            time_up(&storage, &task, "T").await;
            retitle(&storage, &task, "timer_ended", "U").await;
            begin(&storage, &task, 1, NOW).await;
            let check = || {
                let (storage, task) = (storage.clone(), task.clone());
                async move { set(&storage, &task, true, DUE, NOW + 60).await.unwrap() }
            };
            let the_check = check();
            let the_rival = {
                let (storage, second) = (storage.clone(), check());
                async move {
                    if rival == "check" {
                        second.await;
                    } else {
                        pass(&storage, NOW + 60).await;
                    }
                }
            };
            match rival_first {
                Some(true) => {
                    the_rival.await;
                    the_check.await;
                }
                Some(false) => {
                    the_check.await;
                    the_rival.await;
                }
                None => {
                    let both = async {
                        let (a, b) = (tokio::spawn(the_check), tokio::spawn(the_rival));
                        a.await.unwrap();
                        b.await.unwrap();
                    };
                    bounded(both).await;
                }
            }
            let case = format!("{rival} {round}, first: {rival_first:?}");
            assert_eq!(look(&storage, &task).await, "A", "{case}");
            assert_eq!(due(&storage, &task).await, "2026-11-16", "{case}");
            flip(&storage, &task, false).await;
            let after = look(&storage, &task).await;
            match (rival, rival_first) {
                ("timer", Some(true)) => assert_eq!(after, "U|A", "{case}"),
                ("timer", None) => assert!(["U|A", "T|A"].contains(&&*after), "{case}: {after}"),
                _ => assert_eq!(after, "T|A", "{case}"),
            }
        }
    }
}

/// TK014-A1: the owner saves a title at the moment an action changes it: after it, before
/// it and at the same time. The owner's title is never lost: it stays, or it is the one
/// that comes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_title_typed_while_an_action_runs_stays() {
    for (round, typed_last) in [Some(true), Some(false)]
        .into_iter()
        .chain([None; 10])
        .enumerate()
    {
        let storage = Storage::in_memory();
        let task = recurring(&storage, "A", DUE).await;
        retitle(&storage, &task, "timer_ended", "T").await;
        begin(&storage, &task, 1, NOW).await;
        let action = {
            let storage = storage.clone();
            async move { pass(&storage, NOW + 60).await }
        };
        let typing = {
            let (storage, task) = (storage.clone(), task.clone());
            async move { update_title(&storage, &task, "X", Some(NOW)).await.unwrap() }
        };
        match typed_last {
            Some(true) => {
                action.await;
                typing.await;
            }
            Some(false) => {
                typing.await;
                action.await;
            }
            None => {
                let both = async {
                    let (a, b) = (tokio::spawn(action), tokio::spawn(typing));
                    a.await.unwrap();
                    b.await.unwrap();
                };
                bounded(both).await;
            }
        }
        let after = look(&storage, &task).await;
        match typed_last {
            Some(true) => assert_eq!(after, "X", "{round}"),
            Some(false) => assert_eq!(after, "T|X", "{round}"),
            None => assert!(["X", "T|X"].contains(&&*after), "{round}: {after}"),
        }
        flip(&storage, &task, true).await;
        assert_eq!(look(&storage, &task).await, "X", "{round}");
    }
}

/// TK014 with TK012: the types together, in the order of the list. The new title has no
/// effect on the created task; unchecking removes that and puts the title back.
#[tokio::test]
async fn the_types_work_together() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    let raw = "change_title\t\tFirst\ncreate_task\t1\tDry\nnotify\t\t\nchange_title\t\tSecond";
    save_actions(&storage, &task, "completed", raw)
        .await
        .unwrap();
    let titles = async || -> Vec<String> {
        let all = tasks(&storage).await.into_iter();
        let (own, made): (Vec<_>, Vec<_>) = all.partition(|(id, _)| *id == task);
        let both = own.into_iter().chain(made);
        both.map(|(_, task)| task.title).collect()
    };
    for _ in 0..2 {
        flip(&storage, &task, true).await;
        assert_eq!(titles().await, ["Second", "Dry"]);
        flip(&storage, &task, false).await;
        assert_eq!(titles().await, ["Wash"]);
    }
}

/// TK014-A4: a check that a limit refuses changes no title and queues no notification,
/// also when those came before the refused action; a replay of an old check neither.
#[tokio::test]
async fn a_refused_check_changes_nothing() {
    let storage = Storage::in_memory();
    let task = recurring(&storage, "A", DUE).await;
    time_up(&storage, &task, "T").await;
    let raw = "change_title\t\tC\nnotify\t\t\ncreate_task\t1\tDry";
    save_actions(&storage, &task, "completed", raw)
        .await
        .unwrap();
    seed(&storage, 499, "x").await;
    let before = everything(&storage).await;
    let r = set(&storage, &task, true, DUE, NOW).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(everything(&storage).await, before);
    set(&storage, &task, true, "2026-11-02", NOW).await.unwrap();
    assert_eq!(everything(&storage).await, before);
    remove_rows(
        &storage,
        |book| &mut book.tasks,
        |task| task.title.starts_with('x'),
    )
    .await;
    flip(&storage, &task, true).await;
    assert_eq!(look(&storage, &task).await, "C|A");
    assert_eq!(count(&storage).await, 2);
}
