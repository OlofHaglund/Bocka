//! Tests for task actions (TK012, `design/actions.md`): saving them, running them
//! with a check and undoing them with an uncheck. Expected values are the validation checks and abuse
//! cases of `user-stories/TK012-Task-Actions.md`. "Now" is [`NOW`], Sunday 2026-11-08
//! 12:00 UTC, the zone UTC. HTTP checks are in `http/actions.rs`, backups in
//! `backup/tests/actions.rs`, the section in the dialog in `scripts/browser-test.py`.

use super::{
    NOW, UNKNOWN, active_count, add,
    app::{
        Check, add_task_tag, create, create_event, create_subtask, delete_tag, delete_task,
        get_detail, remove_task_tag, rename_tag, save_actions, set_completed_with, set_parent,
        set_phase, undo_delete_task, update_dates, update_description, update_title,
    },
    bounded, complete_at, count, create_tagged, insert_tag, link, names_on, seed, seed_completed,
    subtasks::{code, parent_id_of, recurring, sub},
    tag_count, tag_names,
};
use crate::auth::tests::data::{
    edit_tasks, remove_rows, remove_tasks, task_titles, tasks, time, world,
};
use crate::tasks::book::records::Task;
use crate::{
    storage::file::Storage,
    tasks::{book::create::NewTask, error::TaskError, events::EventForm, recurrence::RecurFields},
};

/// One day in seconds.
const DAY: i64 = 86_400;

/// The `actions` field for `(days, title)` pairs.
fn field(actions: &[(&str, &str)]) -> String {
    let lines: Vec<String> = actions
        .iter()
        .map(|(days, title)| format!("create_task\t{days}\t{title}"))
        .collect();
    lines.join("\n")
}

/// Gives the task these actions; they must be accepted.
async fn act(storage: &Storage, task: &str, actions: &[(&str, &str)]) {
    save_actions(storage, task, "completed", &field(actions))
        .await
        .unwrap();
}

/// The stored actions of the task as (days, title), in order.
async fn stored(storage: &Storage, task: &str) -> Vec<(Option<i32>, String)> {
    let actions = get_detail(storage, task).await.unwrap().actions;
    assert!(actions.iter().all(|a| a.kind == "create_task"));
    actions.into_iter().map(|a| (a.days, a.text)).collect()
}

/// Checks or unchecks a task at `now`, its open subtasks confirmed; `shown` is the due
/// date of its row.
async fn set(
    storage: &Storage,
    task: &str,
    completed: bool,
    shown: &str,
    now: i64,
) -> Result<(), TaskError> {
    let check = Check {
        completed,
        complete_subtasks: true,
        shown_due: shown,
        zone: "UTC",
    };
    set_completed_with(storage, task, &check, Some(now)).await
}

/// [`set`] at [`NOW`] without a shown date; it must succeed.
async fn flip(storage: &Storage, task: &str, completed: bool) {
    set(storage, task, completed, "", NOW).await.unwrap();
}

/// The titles of all tasks, sorted and joined with spaces.
async fn titles(storage: &Storage) -> String {
    task_titles(storage).await.join(" ")
}

/// The handle of the newest task with this title.
async fn named(storage: &Storage, title: &str) -> String {
    let mut found = tasks(storage).await;
    found.retain(|(_, task)| task.title == title);
    found.pop().expect("a task with this title").0
}

/// The due date of the newest task with this title.
async fn due(storage: &Storage, title: &str) -> Option<String> {
    let task = named(storage, title).await;
    get_detail(storage, &task).await.unwrap().due_date
}

/// Everything an action could touch, to prove that nothing was written.
async fn everything(storage: &Storage) -> String {
    world(storage).await
}

/// A weekly rule for Mondays with the last day `until` (empty: none).
fn mondays(until: &str) -> RecurFields<'_> {
    RecurFields {
        recur: "weekly",
        weekday: "1",
        until,
        ..RecurFields::default()
    }
}

/// An event from 2026-12-01 to 2026-12-05 with the tags `tags`; returns its handle.
async fn event(storage: &Storage, name: &str, tags: &str, now: i64) -> String {
    let form = EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags,
        pauses: "",
    };
    create_event(storage, &form, Some(now)).await.unwrap().id
}

/// TK012: the whole list is saved, changed, reordered and emptied, and comes back in
/// order with trimmed titles; the same action twice is allowed, and so are 10 of them.
#[tokio::test]
async fn actions_are_saved_in_order() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    let other = add(&storage, "Other", None, None).await;
    act(&storage, &other, &[("3", "stays")]).await;
    let longest = "x".repeat(200);
    let lists: [&[(&str, &str)]; 5] = [
        &[("1", "Dry"), ("", "Fold #home"), ("0", "Dry")],
        &[("", "Fold #home"), ("365", "Iron"), ("1", "Dry")],
        &[("1", longest.as_str()); 10],
        &[("7", "Only")],
        &[],
    ];
    for list in lists {
        act(&storage, &task, list).await;
        let want: Vec<(Option<i32>, String)> = list
            .iter()
            .map(|(days, title)| (days.parse().ok(), (*title).to_owned()))
            .collect();
        assert_eq!(stored(&storage, &task).await, want);
    }
    let detail = save_actions(&storage, &task, "completed", "create_task\t 2 \t  Dry  ")
        .await
        .unwrap();
    assert_eq!(
        (detail.actions[0].days, detail.actions[0].text.as_str()),
        (Some(2), "Dry")
    );
    assert_eq!(stored(&storage, &other).await, [(Some(3), "stays".into())]);
    // Saving creates no task and no tag.
    assert_eq!((count(&storage).await, tag_count(&storage).await), (2, 0));
}

/// TK012-A5: each wrong value has its code and changes nothing, also when the other
/// lines are right.
#[tokio::test]
async fn wrong_actions_are_refused() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    act(&storage, &task, &[("1", "Dry")]).await;
    let before = everything(&storage).await;
    let one = |days: &str, title: &str| field(&[("1", "fine"), (days, title)]);
    let tags: String = (0..11).map(|i| format!(" #t{i}")).collect();
    let cases = [
        (field(&[("1", "x"); 11]), "action_limit"),
        (field(&[("1", "x"); 5000]), "action_limit"),
        ("notify\t\tx".into(), "action_invalid"),
        ("CREATE_TASK\t1\tx".into(), "action_invalid"),
        ("\t1\tx".into(), "action_invalid"),
        ("create_task\t1".into(), "action_invalid"),
        ("create_task".into(), "action_invalid"),
        (format!("{}\n", one("1", "x")), "action_invalid"),
        (one("-1", "x"), "action_days"),
        (one("366", "x"), "action_days"),
        (one("10000", "x"), "action_days"),
        (one("1.5", "x"), "action_days"),
        (one("+1", "x"), "action_days"),
        (one("1e2", "x"), "action_days"),
        (one("١", "x"), "action_days"),
        (one("99999999999999999999", "x"), "action_days"),
        (one("1", ""), "title_empty"),
        (one("1", "#only"), "title_empty"),
        (one("1", &"x".repeat(201)), "title_long"),
        (one("1", "a\tb"), "title_chars"),
        (one("1", "a\u{0}b"), "title_chars"),
        (one("1", "a\u{202e}b"), "title_chars"),
        (one("1", &format!("x #{}", "y".repeat(31))), "tag_long"),
        (one("1", "x #a/b/c/d"), "tag_depth"),
        (one("1", &format!("x{tags}")), "tag_count"),
    ];
    for (raw, want) in cases {
        let r = save_actions(&storage, &task, "completed", &raw).await;
        assert_eq!(code(&r), want, "{raw:.80?}");
    }
    for trigger in ["", "created", "COMPLETED", "completed "] {
        let r = save_actions(&storage, &task, trigger, &one("1", "x")).await;
        assert_eq!(code(&r), "action_invalid", "{trigger:?}");
    }
    for handle in [UNKNOWN, "", "1", "x' OR 1=1 --"] {
        let r = save_actions(&storage, handle, "completed", &one("1", "x")).await;
        assert_eq!(code(&r), "task_gone", "{handle:?}");
    }
    assert_eq!(everything(&storage).await, before);
}

/// TK012: one task per action, with the title, the due date and the tags, and nothing
/// else of the checked task. A check of a checked task creates nothing.
#[tokio::test]
async fn a_check_creates_one_task_per_action() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "Wash #home",
        due: "2026-11-20",
        start: "2026-11-10",
        tags: "",
        recur: RecurFields::default(),
        remind: "07:00",
    };
    let id = create(&storage, &new, Some(NOW)).await.unwrap();
    let task = id;
    update_description(&storage, &task, "how to wash")
        .await
        .unwrap();
    let parent = add(&storage, "Parent", None, None).await;
    set_parent(&storage, &task, &parent).await.unwrap();
    let actions = [
        ("1", "Dry"),
        ("", "Fold #Linen"),
        ("0", "Iron"),
        ("365", "Dry"),
    ];
    act(&storage, &task, &actions).await;
    flip(&storage, &task, true).await;
    flip(&storage, &task, true).await;
    let mut made = tasks(&storage).await;
    made.retain(|(_, task)| !["Wash", "Parent"].contains(&&*task.title));
    let got: Vec<(&str, Option<String>)> = made
        .iter()
        .map(|(_, task)| (task.title.as_str(), task.due.map(|day| day.to_string())))
        .collect();
    assert_eq!(
        got,
        [
            ("Dry", Some("2026-11-09".into())),
            ("Fold", None),
            ("Iron", Some("2026-11-08".into())),
            ("Dry", Some("2027-11-08".into())),
        ]
    );
    for (handle, Task { title, .. }) in &made {
        let d = get_detail(&storage, handle).await.unwrap();
        assert_eq!(
            (d.description, d.start_date, d.remind_at, d.completed),
            (None, None, None, false),
            "{title}"
        );
        assert!(d.recurrence.is_none() && d.parent.is_none());
        assert!(d.subtasks.is_empty() && d.actions.is_empty());
    }
    assert_eq!(names_on(&storage, &made[0].0).await, ["home"]);
    assert_eq!(names_on(&storage, &made[1].0).await, ["Linen", "home"]);
    // A created task has no actions, so checking it starts no chain (TK012-A3).
    let before = count(&storage).await;
    flip(&storage, &made[0].0, true).await;
    assert_eq!(count(&storage).await, before);
}

/// TK012: the days count from today in the owner's zone, not from the task's due date.
#[tokio::test]
async fn the_days_count_from_the_owners_today() {
    let storage = Storage::in_memory();
    // At 12:00 UTC it is the 9th in Kiritimati and still the 8th in Pago Pago.
    for (zone, want) in [
        ("Pacific/Kiritimati", "2026-11-10"),
        ("Pacific/Pago_Pago", "2026-11-09"),
    ] {
        let task = add(&storage, "Wash", Some("2026-10-01"), None).await;
        act(&storage, &task, &[("1", zone)]).await;
        let check = Check {
            completed: true,
            complete_subtasks: false,
            shown_due: "2026-10-01",
            zone,
        };
        set_completed_with(&storage, &task, &check, Some(NOW))
            .await
            .unwrap();
        assert_eq!(due(&storage, zone).await.as_deref(), Some(want));
    }
}

/// TK012: the tags of the text come first, then those of the task as far as there is
/// room for 10; a tag that is in both, in other case too, counts once.
#[tokio::test]
async fn the_tags_are_capped_at_ten() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    for i in 0..10 {
        let tag = insert_tag(&storage, &format!("t{i}")).await;
        link(&storage, &task, tag).await;
    }
    act(&storage, &task, &[("", "mixed #zz #T3"), ("", "same #T3")]).await;
    flip(&storage, &task, true).await;
    let mixed = names_on(&storage, &named(&storage, "mixed").await).await;
    assert_eq!(
        mixed,
        ["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8", "zz"]
    );
    let same = names_on(&storage, &named(&storage, "same").await).await;
    assert_eq!(same, names_on(&storage, &task).await);
    // Ten tags of its own leave no room for another.
    let full = add(&storage, "Full", None, None).await;
    let tag = insert_tag(&storage, "left-out").await;
    link(&storage, &full, &tag).await;
    let own: String = (0..10).map(|i| format!(" #t{i}")).collect();
    act(&storage, &full, &[("", &format!("ten{own}"))]).await;
    flip(&storage, &full, true).await;
    let ten = names_on(&storage, &named(&storage, "ten").await).await;
    assert!(ten.len() == 10 && !ten.contains(&"left-out".to_owned()));
}

/// TK012: a tag of the text that does not exist (any more) is created; unchecking
/// removes it with the task when nothing else uses it.
#[tokio::test]
async fn a_missing_tag_is_created_and_cleaned_up() {
    let storage = Storage::in_memory();
    let id = create_tagged(&storage, "Wash #keep", "", Some(NOW))
        .await
        .unwrap();
    let task = id;
    act(&storage, &task, &[("1", "Dry #house/linen")]).await;
    for round in 0..2 {
        assert_eq!(tag_names(&storage).await, ["keep"], "{round}");
        flip(&storage, &task, true).await;
        assert_eq!(tag_names(&storage).await, ["house", "house/linen", "keep"]);
        flip(&storage, &task, false).await;
        assert_eq!(titles(&storage).await, "Wash");
    }
    flip(&storage, &task, true).await;
    let house = super::tag_handle(&storage, "house").await;
    let linen = super::tag_handle(&storage, "house/linen").await;
    delete_tag(&storage, &house, &linen).await.unwrap();
    let second = add(&storage, "Second", None, None).await;
    act(&storage, &second, &[("1", "Iron #house/linen")]).await;
    flip(&storage, &second, true).await;
    let iron = named(&storage, "Iron").await;
    assert_eq!(names_on(&storage, &iron).await, ["house/linen"]);
}

/// TK012 and TA004: after a rename of a tag the actions use the new name, as templates
/// do (`design/tags.md`: "otherwise using the template would bring the old tag back").
#[tokio::test]
async fn a_renamed_tag_is_renamed_in_actions() {
    let storage = Storage::in_memory();
    let id = create_tagged(&storage, "Wash #house", "", Some(NOW))
        .await
        .unwrap();
    let task = id;
    act(&storage, &task, &[("1", "Dry #house")]).await;
    let tag = super::tag_handle(&storage, "house").await;
    rename_tag(&storage, &tag, "home").await.unwrap();
    flip(&storage, &task, true).await;
    assert_eq!(tag_names(&storage).await, ["home"]);
}

/// TK012: the created task lands in the same section of the events as the checked one.
#[tokio::test]
async fn the_phases_are_copied() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    let handle = insert_tag(&storage, "trip").await;
    link(&storage, &task, &handle).await;
    let one = event(&storage, "One", &handle, NOW - 1000).await;
    let two = event(&storage, "Two", &handle, NOW - 900).await;
    set_phase(&storage, &task, &one, "after").await.unwrap();
    act(&storage, &task, &[("1", "Dry")]).await;
    flip(&storage, &task, true).await;
    let dry = get_detail(&storage, &named(&storage, "Dry").await)
        .await
        .unwrap();
    let mut phases: Vec<(String, String)> =
        dry.events.into_iter().map(|e| (e.id, e.phase)).collect();
    phases.sort();
    let mut want = vec![(one, "after".to_owned()), (two, "before".to_owned())];
    want.sort();
    assert_eq!(phases, want);
    flip(&storage, &task, false).await;
    assert_eq!(titles(&storage).await, "Wash");
}

/// One change the owner makes to a created task.
#[derive(Debug, Clone, Copy)]
enum Change {
    Nothing,
    TagRenamed,
    CheckedAndUnchecked,
    TitleAndBack,
    Title,
    Description,
    Due,
    Start,
    Reminder,
    Repeat,
    TagAdded,
    TagRemoved,
    Phase,
    Action,
    SubtaskAdded,
    MadeSubtask,
    Checked,
}

/// Makes the change to the task `made` (titled "Dry", due tomorrow, with the &handle `&handle`).
async fn change(storage: &Storage, change: Change, made: &str, tag: &str, event: &str) {
    let no = RecurFields::default();
    let tomorrow = "2026-11-09";
    let dates = |due: &'static str, start: &'static str, rule, remind: &'static str| async move {
        update_dates(storage, made, due, start, &rule, remind)
            .await
            .unwrap();
    };
    match change {
        Change::Nothing => {}
        Change::TagRenamed => rename_tag(storage, tag, "renamed").await.unwrap(),
        Change::CheckedAndUnchecked => {
            set(storage, made, true, tomorrow, NOW + 60).await.unwrap();
            set(storage, made, false, tomorrow, NOW + 70).await.unwrap();
        }
        Change::TitleAndBack => {
            for title in ["Other", "Dry"] {
                update_title(storage, made, title, None).await.unwrap();
            }
        }
        Change::Title => drop(update_title(storage, made, "dry", None).await.unwrap()),
        Change::Description => drop(update_description(storage, made, "x").await.unwrap()),
        Change::Due => dates("2026-11-10", "", no, "").await,
        Change::Start => dates(tomorrow, tomorrow, no, "").await,
        Change::Reminder => dates(tomorrow, "", no, "07:00").await,
        Change::Repeat => dates(tomorrow, "", mondays(""), "").await,
        Change::TagAdded => drop(
            add_task_tag(storage, made, "extra", Some(NOW + 100))
                .await
                .unwrap(),
        ),
        Change::TagRemoved => drop(remove_task_tag(storage, made, tag).await.unwrap()),
        Change::Phase => drop(set_phase(storage, made, event, "after").await.unwrap()),
        Change::Action => act(storage, made, &[("", "more")]).await,
        Change::SubtaskAdded => drop(
            create_subtask(storage, made, "child", Some(NOW + 100))
                .await
                .unwrap(),
        ),
        Change::MadeSubtask => {
            let parent = add(storage, "Parent", None, None).await;
            set_parent(storage, made, &parent).await.unwrap();
        }
        Change::Checked => set(storage, made, true, tomorrow, NOW + 60).await.unwrap(),
    }
}

/// TK012-A1: unchecking, a month later, keeps a created task that the owner changed in
/// any way, with the change, and removes only one that looks as it was created.
#[tokio::test]
async fn unchecking_keeps_every_changed_task() {
    let storage = Storage::in_memory();
    use Change::*;
    let kept = [
        Title,
        Description,
        Due,
        Start,
        Reminder,
        Repeat,
        TagAdded,
        TagRemoved,
        Phase,
        Action,
        SubtaskAdded,
        MadeSubtask,
        Checked,
    ];
    let removed = [Nothing, TagRenamed, CheckedAndUnchecked, TitleAndBack];
    let all = kept
        .map(|c| (c, true))
        .into_iter()
        .chain(removed.map(|c| (c, false)));
    for (n, (case, stays)) in all.enumerate() {
        let task = add(&storage, "Wash", None, None).await;
        let tag = insert_tag(&storage, &format!("tag{n}")).await;
        link(&storage, &task, &tag).await;
        let event = event(&storage, &format!("E{n}"), &tag, NOW - 9000 + 61 * n as i64).await;
        act(&storage, &task, &[("1", "Dry"), ("", "Untouched")]).await;
        flip(&storage, &task, true).await;
        let made = named(&storage, "Dry").await;
        change(&storage, case, &made, &tag, &event).await;
        let before = get_detail(&storage, &made).await.unwrap();
        set(&storage, &task, false, "", NOW + 30 * DAY)
            .await
            .unwrap();
        match get_detail(&storage, &made).await {
            Ok(after) => assert!(
                stays && after == before,
                "{case:?} was not removed: {after:?}"
            ),
            Err(_) => assert!(!stays, "{case:?} was lost"),
        }
        assert!(!titles(&storage).await.contains("Untouched"), "{case:?}");
        assert!(!get_detail(&storage, &task).await.unwrap().completed);
        remove_tasks(&storage).await;
    }
}

/// TK012: checking again after unchecking creates the tasks again, once; a changed task
/// that stayed is not touched by the next uncheck. A repeated uncheck does nothing.
#[tokio::test]
async fn checking_again_creates_them_again() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    act(&storage, &task, &[("1", "Dry")]).await;
    flip(&storage, &task, true).await;
    update_title(&storage, &named(&storage, "Dry").await, "Mine", None)
        .await
        .unwrap();
    for _ in 0..2 {
        flip(&storage, &task, false).await;
        assert_eq!(titles(&storage).await, "Mine Wash");
        // Back to how it was created: still the owner's, the uncheck has let it go.
        flip(&storage, &task, false).await;
        flip(&storage, &task, true).await;
        assert_eq!(titles(&storage).await, "Dry Mine Wash");
    }
    let mine = named(&storage, "Mine").await;
    update_title(&storage, &mine, "Dry", None).await.unwrap();
    flip(&storage, &task, false).await;
    assert_eq!(titles(&storage).await, "Dry Wash");
    assert_eq!(named(&storage, "Dry").await, mine);
}

/// TK012-A1: a created task the owner deleted does not come back or disturb the uncheck;
/// one brought back with Undo is the owner's and stays.
#[tokio::test]
async fn deleted_created_tasks() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    act(
        &storage,
        &task,
        &[("1", "Gone"), ("1", "Back"), ("1", "Left")],
    )
    .await;
    flip(&storage, &task, true).await;
    delete_task(&storage, &named(&storage, "Gone").await)
        .await
        .unwrap();
    let token = delete_task(&storage, &named(&storage, "Back").await)
        .await
        .unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    flip(&storage, &task, false).await;
    assert_eq!(titles(&storage).await, "Back Wash");
}

/// TK012: deleting the task and Undo keep its actions, also those of its subtasks; the
/// tasks it created stay. A checked task that comes back no longer removes them.
#[tokio::test]
async fn undo_of_a_deletion_keeps_the_actions() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    let child = sub(&storage, &task, "Sort", 1).await;
    act(&storage, &task, &[("1", "Dry #a"), ("", "Fold")]).await;
    act(&storage, &child, &[("2", "Count")]).await;
    flip(&storage, &task, true).await;
    assert_eq!(titles(&storage).await, "Count Dry Fold Sort Wash");
    let token = delete_task(&storage, &task).await.unwrap();
    assert_eq!(titles(&storage).await, "Count Dry Fold");
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(
        stored(&storage, &task).await,
        [(Some(1), "Dry #a".into()), (None, "Fold".into())]
    );
    assert_eq!(stored(&storage, &child).await, [(Some(2), "Count".into())]);
    flip(&storage, &task, false).await;
    assert_eq!(titles(&storage).await, "Count Dry Fold Sort Wash");
    flip(&storage, &task, true).await;
    assert_eq!(titles(&storage).await, "Count Dry Dry Fold Fold Sort Wash");
}

/// TK012: a repeating task fires at every check that moves it; a replay with the old
/// date does nothing. Unchecking on the same day removes what the last check created, on
/// the next day nothing.
#[tokio::test]
async fn a_repeating_task_fires_at_every_check() {
    let storage = Storage::in_memory();
    let task = recurring(&storage, "Wash", "2026-11-09").await;
    act(&storage, &task, &[("1", "Dry")]).await;
    let check = |shown: &'static str, now| set(&storage, &task, true, shown, now);
    check("2026-11-09", NOW).await.unwrap();
    assert_eq!(titles(&storage).await, "Dry Wash");
    for old in ["2026-11-09", "", "nonsense"] {
        check(old, NOW + 10).await.unwrap();
    }
    assert_eq!(titles(&storage).await, "Dry Wash", "replayed");
    // Unchecked on the same day, twice, and checked again.
    for _ in 0..2 {
        set(&storage, &task, false, "", NOW + 20).await.unwrap();
        assert_eq!(titles(&storage).await, "Wash");
        assert_eq!(due(&storage, "Wash").await.as_deref(), Some("2026-11-09"));
    }
    check("2026-11-09", NOW + 30).await.unwrap();
    // On the next day the check can't be undone, so the created task stays.
    set(&storage, &task, false, "", NOW + DAY).await.unwrap();
    assert_eq!(titles(&storage).await, "Dry Wash");
    assert_eq!(due(&storage, "Wash").await.as_deref(), Some("2026-11-16"));
    // The next check fires too; its uncheck leaves the first one's task alone.
    let first = named(&storage, "Dry").await;
    check("2026-11-16", NOW + DAY).await.unwrap();
    assert_eq!(titles(&storage).await, "Dry Dry Wash");
    assert_eq!(due(&storage, "Dry").await.as_deref(), Some("2026-11-10"));
    set(&storage, &task, false, "", NOW + DAY + 10)
        .await
        .unwrap();
    assert_eq!(titles(&storage).await, "Dry Wash");
    assert_eq!(named(&storage, "Dry").await, first);
}

/// TK012: the check that ends the rule fires too, and unchecking undoes it, also later.
#[tokio::test]
async fn the_last_check_of_a_rule_fires() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "Wash",
        due: "2026-11-09",
        start: "",
        tags: "",
        recur: mondays("2026-11-15"),
        remind: "",
    };
    let id = create(&storage, &new, Some(NOW)).await.unwrap();
    let task = id;
    act(&storage, &task, &[("1", "Dry")]).await;
    for _ in 0..2 {
        set(&storage, &task, true, "2026-11-09", NOW).await.unwrap();
        assert!(get_detail(&storage, &task).await.unwrap().completed);
        assert_eq!(titles(&storage).await, "Dry Wash");
        // Already checked: nothing more.
        set(&storage, &task, true, "2026-11-09", NOW).await.unwrap();
        assert_eq!(titles(&storage).await, "Dry Wash");
        set(&storage, &task, false, "", NOW + 3 * DAY)
            .await
            .unwrap();
        assert_eq!(titles(&storage).await, "Wash");
    }
}

/// TK012: subtasks completed together with their parent fire their own actions, those
/// that were checked already do not. Each uncheck undoes only its own task's.
#[tokio::test]
async fn subtasks_completed_with_the_parent_fire() {
    let storage = Storage::in_memory();
    let parent = add(&storage, "Laundry", None, None).await;
    let open = sub(&storage, &parent, "Open", 1).await;
    let done = sub(&storage, &parent, "Done", 2).await;
    complete_at(&storage, &done, "2026-11-07 10:00+00").await;
    act(&storage, &parent, &[("1", "P")]).await;
    act(&storage, &open, &[("2", "O")]).await;
    act(&storage, &done, &[("3", "D")]).await;
    let unconfirmed = Check {
        completed: true,
        complete_subtasks: false,
        shown_due: "",
        zone: "UTC",
    };
    let before = everything(&storage).await;
    let r = set_completed_with(&storage, &parent, &unconfirmed, Some(NOW)).await;
    assert_eq!(code(&r), "subtask_open");
    assert_eq!(everything(&storage).await, before);
    flip(&storage, &parent, true).await;
    assert_eq!(titles(&storage).await, "Done Laundry O Open P");
    assert_eq!(due(&storage, "O").await.as_deref(), Some("2026-11-10"));
    let made = named(&storage, "O").await;
    assert_eq!(parent_id_of(&storage, &made).await, None);
    flip(&storage, &parent, false).await;
    assert_eq!(titles(&storage).await, "Done Laundry O Open");
    flip(&storage, &open, false).await;
    assert_eq!(titles(&storage).await, "Done Laundry Open");
}

/// TK012: what the subtasks of a repeating parent created with it is undone with the
/// parent; a task the subtask's own check created before stays.
#[tokio::test]
async fn a_repeating_parent_is_undone_with_its_subtasks() {
    let storage = Storage::in_memory();
    let parent = recurring(&storage, "Laundry", "2026-11-09").await;
    let a = sub(&storage, &parent, "Aa", 1).await;
    let b = sub(&storage, &parent, "Bb", 2).await;
    act(&storage, &parent, &[("1", "P")]).await;
    act(&storage, &a, &[("1", "A")]).await;
    act(&storage, &b, &[("1", "B")]).await;
    flip(&storage, &b, true).await;
    set(&storage, &parent, true, "2026-11-09", NOW)
        .await
        .unwrap();
    assert_eq!(titles(&storage).await, "A Aa B Bb Laundry P");
    // The subtasks are active again, so a replay would complete them once more.
    set(&storage, &parent, true, "2026-11-09", NOW)
        .await
        .unwrap();
    assert_eq!(titles(&storage).await, "A Aa B Bb Laundry P");
    set(&storage, &parent, false, "", NOW + 10).await.unwrap();
    assert_eq!(titles(&storage).await, "Aa B Bb Laundry");
}

/// TK012-A4: a check that has no room under a limit is refused and writes nothing;
/// exactly at the limit it works (checking frees one active place).
#[tokio::test]
async fn the_task_limits_refuse_the_whole_check() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    seed(&storage, 499, "x").await;
    act(&storage, &task, &[("1", "Dry"), ("1", "Fold")]).await;
    let before = everything(&storage).await;
    assert_eq!(
        code(&set(&storage, &task, true, "", NOW).await),
        "task_limit"
    );
    assert_eq!(everything(&storage).await, before);
    act(&storage, &task, &[("1", "Dry")]).await;
    flip(&storage, &task, true).await;
    assert_eq!(active_count(&storage).await, 500);
    // The created task goes first, so there is room for the unchecked one.
    flip(&storage, &task, false).await;
    assert_eq!(active_count(&storage).await, 500);
    // A changed one stays, so there is none; the uncheck is refused as a whole.
    flip(&storage, &task, true).await;
    let dry = named(&storage, "Dry").await;
    update_title(&storage, &dry, "Mine", None).await.unwrap();
    let before = everything(&storage).await;
    assert_eq!(
        code(&set(&storage, &task, false, "", NOW).await),
        "task_limit"
    );
    assert_eq!(everything(&storage).await, before);

    remove_tasks(&storage).await;
    let task = add(&storage, "Wash", None, None).await;
    seed_completed(&storage, 1998, "x").await;
    act(&storage, &task, &[("1", "Dry"), ("1", "Fold")]).await;
    let before = everything(&storage).await;
    assert_eq!(
        code(&set(&storage, &task, true, "", NOW).await),
        "task_total"
    );
    assert_eq!(everything(&storage).await, before);
    act(&storage, &task, &[("1", "Dry")]).await;
    flip(&storage, &task, true).await;
    assert_eq!(count(&storage).await, 2000);
}

/// TK012-A4: the same for a repeating task (which stays active, so nothing is freed) and
/// for a subtask's action that fails after the parent's worked.
#[tokio::test]
async fn a_limit_stops_repeating_tasks_and_parents_too() {
    let storage = Storage::in_memory();
    let task = recurring(&storage, "Wash", "2026-11-09").await;
    act(&storage, &task, &[("1", "Dry")]).await;
    seed(&storage, 499, "x").await;
    let before = everything(&storage).await;
    let r = set(&storage, &task, true, "2026-11-09", NOW).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(everything(&storage).await, before);

    remove_tasks(&storage).await;
    let parent = add(&storage, "Laundry", None, None).await;
    let child = sub(&storage, &parent, "Sort", 1).await;
    seed(&storage, 498, "x").await;
    act(&storage, &parent, &[("1", "A"), ("1", "B")]).await;
    act(&storage, &child, &[("1", "C")]).await;
    let before = everything(&storage).await;
    let r = set(&storage, &parent, true, "", NOW).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(everything(&storage).await, before);
    act(&storage, &parent, &[("1", "A")]).await;
    flip(&storage, &parent, true).await;
    assert_eq!(active_count(&storage).await, 500);
}

/// TK012-A4: new tags follow the limit of 100 and of 20 a minute; the check is refused
/// then. The rate of new tasks does not apply.
#[tokio::test]
async fn the_tag_limits_refuse_the_check() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    let last_year = time("2026-01-01 00:00Z");
    super::templates::tags_at(&storage, 99, "n", last_year).await;
    act(&storage, &task, &[("1", "Dry #new1"), ("1", "Fold #new2")]).await;
    let before = everything(&storage).await;
    assert_eq!(
        code(&set(&storage, &task, true, "", NOW).await),
        "tag_limit"
    );
    assert_eq!(everything(&storage).await, before);
    act(&storage, &task, &[("1", "Dry #new1"), ("1", "Fold #n1")]).await;
    flip(&storage, &task, true).await;
    assert_eq!(tag_count(&storage).await, 100);

    remove_rows(&storage, |book| &mut book.tags, |_| true).await;
    edit_tasks(&storage, |task| task.tags.clear()).await;
    let words = |from: i32, to: i32| -> String { (from..to).map(|i| format!(" #w{i}")).collect() };
    let task = add(&storage, "Iron", None, None).await;
    let lists = [words(0, 10), words(10, 20), words(20, 21)].map(|w| format!("x{w}"));
    act(
        &storage,
        &task,
        &[("", &lists[0]), ("", &lists[1]), ("", &lists[2])],
    )
    .await;
    let r = set(&storage, &task, true, "", NOW).await;
    assert_eq!(code(&r), "tag_rate");
    assert_eq!(tag_count(&storage).await, 0);
    // 30 tasks within a minute: more than the owner may create by hand.
    let before = count(&storage).await;
    for _ in 0..3 {
        let task = add(&storage, "Many", None, None).await;
        act(&storage, &task, &[("", "x"); 10]).await;
        flip(&storage, &task, true).await;
    }
    assert_eq!(count(&storage).await, before + 33);
}

/// TK012-A4: two checks at once, of a plain and of a repeating task, create the tasks
/// once; so do a check and an uncheck (all or nothing).
#[tokio::test]
async fn two_checks_at_once_fire_once() {
    let storage = Storage::in_memory();
    let plain = add(&storage, "Plain", None, None).await;
    let repeating = recurring(&storage, "Repeating", "2026-11-09").await;
    for (task, shown) in [(&plain, ""), (&repeating, "2026-11-09")] {
        act(&storage, task, &[("1", "A"), ("1", "B")]).await;
        let before = count(&storage).await;
        let (a, b) = bounded(async {
            tokio::join!(
                set(&storage, task, true, shown, NOW),
                set(&storage, task, true, shown, NOW)
            )
        })
        .await;
        assert_eq!((code(&a), code(&b)), ("ok".into(), "ok".into()));
        assert_eq!(count(&storage).await, before + 2, "{shown:?}");
    }
    for _ in 0..5 {
        flip(&storage, &plain, true).await;
        let before = count(&storage).await;
        let (a, b) = bounded(async {
            tokio::join!(
                set(&storage, &plain, false, "", NOW),
                set(&storage, &plain, true, "", NOW)
            )
        })
        .await;
        assert_eq!((code(&a), code(&b)), ("ok".into(), "ok".into()));
        let checked = get_detail(&storage, &plain).await.unwrap().completed;
        let want = if checked { before } else { before - 2 };
        assert_eq!(count(&storage).await, want, "checked: {checked}");
    }
}

/// TK012-A4: a check together with a save runs the old list or the new one, never a mix,
/// and the new list is stored.
#[tokio::test]
async fn a_check_during_a_save_runs_one_list() {
    let storage = Storage::in_memory();
    for _ in 0..8 {
        let task = add(&storage, "Wash", None, None).await;
        act(&storage, &task, &[("1", "old"), ("1", "old")]).await;
        let new = field(&[("1", "new"), ("1", "new"), ("1", "new")]);
        let (a, b) = bounded(async {
            tokio::join!(
                save_actions(&storage, &task, "completed", &new),
                set(&storage, &task, true, "", NOW)
            )
        })
        .await;
        assert_eq!((code(&a), code(&b)), ("ok".into(), "ok".into()));
        let made = titles(&storage).await;
        assert!(
            [
                "Wash old old",
                "Wash new new new",
                "new new new Wash",
                "old old Wash"
            ]
            .contains(&made.as_str()),
            "{made}"
        );
        assert_eq!(stored(&storage, &task).await.len(), 3);
        remove_tasks(&storage).await;
    }
}
