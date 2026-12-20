//! Database tests for task actions (TK012, `design/actions.md`): saving them
//! (`action_store::save`), running them with a check and undoing them with an uncheck
//! (`service::set_completed_with`). Expected values are the validation checks and abuse
//! cases of `user-stories/TK012-Task-Actions.md`. "Now" is [`NOW`], Sunday 2026-11-08
//! 12:00 UTC, the zone UTC. HTTP checks are in `http/actions.rs`, backups in
//! `backup/tests/actions.rs`, the section in the dialog in `scripts/browser-test.py`.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, active_count, add, bounded, complete_at, count, create_tagged, handle_of,
    insert_tag, link, names_on, seed, seed_completed,
    subtasks::{code, parent_id_of, recurring, sub},
    tag_count, tag_names,
};
use crate::tasks::{
    action_store::save,
    delete::{delete_task, undo_delete_task},
    edit::{get_detail, update_dates, update_description, update_title},
    error::TaskError,
    event_store::create_event,
    events::EventForm,
    phase_store::set_phase,
    recurrence::RecurFields,
    service::{Check, NewTask, create, set_completed_with},
    subtask_store::{create as create_subtask, set_parent},
    tag_edit::{delete_tag, rename_tag},
    tag_store::{add_task_tag, remove_task_tag},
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
async fn act(pool: &PgPool, task: &str, actions: &[(&str, &str)]) {
    save(pool, task, "completed", &field(actions))
        .await
        .unwrap();
}

/// The stored actions of the task as (days, title), in order.
async fn stored(pool: &PgPool, task: &str) -> Vec<(Option<i32>, String)> {
    let actions = get_detail(pool, task).await.unwrap().actions;
    assert!(actions.iter().all(|a| a.kind == "create_task"));
    actions.into_iter().map(|a| (a.days, a.text)).collect()
}

/// Checks or unchecks a task at `now`, its open subtasks confirmed; `shown` is the due
/// date of its row.
async fn set(
    pool: &PgPool,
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
    set_completed_with(pool, task, &check, Some(now)).await
}

/// [`set`] at [`NOW`] without a shown date; it must succeed.
async fn flip(pool: &PgPool, task: &str, completed: bool) {
    set(pool, task, completed, "", NOW).await.unwrap();
}

/// The titles of all tasks, sorted and joined with spaces.
async fn titles(pool: &PgPool) -> String {
    let all: Vec<String> = sqlx::query_scalar("SELECT title FROM tasks ORDER BY title, id")
        .fetch_all(pool)
        .await
        .unwrap();
    all.join(" ")
}

/// The handle of the newest task with this title.
async fn named(pool: &PgPool, title: &str) -> String {
    sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE title = $1 ORDER BY id DESC")
        .bind(title)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The due date of the newest task with this title.
async fn due(pool: &PgPool, title: &str) -> Option<String> {
    let task = named(pool, title).await;
    get_detail(pool, &task).await.unwrap().due_date
}

/// Every row an action could touch, to prove that nothing was written.
async fn everything(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT 'task ' || t::text FROM tasks t
         UNION ALL SELECT 'tag ' || t::text FROM tags t
         UNION ALL SELECT 'link ' || t::text FROM task_tags t
         UNION ALL SELECT 'rule ' || t::text FROM task_recurrence t
         UNION ALL SELECT 'phase ' || t::text FROM event_task_phases t
         UNION ALL SELECT 'action ' || t::text FROM task_actions t
         UNION ALL SELECT 'created ' || t::text FROM action_created_tasks t
         ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap()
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
async fn event(pool: &PgPool, name: &str, tags: &str, now: i64) -> String {
    let form = EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags,
        pauses: "",
    };
    create_event(pool, &form, Some(now)).await.unwrap().id
}

/// TK012: the whole list is saved, changed, reordered and emptied, and comes back in
/// order with trimmed titles; the same action twice is allowed, and so are 10 of them.
#[sqlx::test]
async fn actions_are_saved_in_order(pool: PgPool) {
    let (_, task) = add(&pool, "Wash", None, None).await;
    let (_, other) = add(&pool, "Other", None, None).await;
    act(&pool, &other, &[("3", "stays")]).await;
    let longest = "x".repeat(200);
    let lists: [&[(&str, &str)]; 5] = [
        &[("1", "Dry"), ("", "Fold #home"), ("0", "Dry")],
        &[("", "Fold #home"), ("365", "Iron"), ("1", "Dry")],
        &[("1", longest.as_str()); 10],
        &[("7", "Only")],
        &[],
    ];
    for list in lists {
        act(&pool, &task, list).await;
        let want: Vec<(Option<i32>, String)> = list
            .iter()
            .map(|(days, title)| (days.parse().ok(), (*title).to_owned()))
            .collect();
        assert_eq!(stored(&pool, &task).await, want);
    }
    let detail = save(&pool, &task, "completed", "create_task\t 2 \t  Dry  ")
        .await
        .unwrap();
    assert_eq!(
        (detail.actions[0].days, detail.actions[0].text.as_str()),
        (Some(2), "Dry")
    );
    assert_eq!(stored(&pool, &other).await, [(Some(3), "stays".into())]);
    // Saving creates no task and no tag.
    assert_eq!((count(&pool).await, tag_count(&pool).await), (2, 0));
}

/// TK012-A5: each wrong value has its code and changes nothing, also when the other
/// lines are right. The database refuses them as well.
#[sqlx::test]
async fn wrong_actions_are_refused(pool: PgPool) {
    let (id, task) = add(&pool, "Wash", None, None).await;
    act(&pool, &task, &[("1", "Dry")]).await;
    let before = everything(&pool).await;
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
        let r = save(&pool, &task, "completed", &raw).await;
        assert_eq!(code(&r), want, "{raw:.80?}");
    }
    for trigger in ["", "timer_ended", "COMPLETED", "completed "] {
        let r = save(&pool, &task, trigger, &one("1", "x")).await;
        assert_eq!(code(&r), "action_invalid", "{trigger:?}");
    }
    for handle in [UNKNOWN, "", "1", "x' OR 1=1 --"] {
        let r = save(&pool, handle, "completed", &one("1", "x")).await;
        assert_eq!(code(&r), "task_gone", "{handle:?}");
    }
    for values in [
        "'timer_ended', 1, 'create_task', 'x', 1",
        "'completed', 1, 'notify', 'x', 1",
        "'completed', 10, 'create_task', 'x', 1",
        "'completed', -1, 'create_task', 'x', 1",
        "'completed', 0, 'create_task', 'same place', 1",
        "'completed', 1, 'create_task', '', 1",
        "'completed', 1, 'create_task', repeat('x', 201), 1",
        "'completed', 1, 'create_task', 'x', -1",
        "'completed', 1, 'create_task', 'x', 366",
    ] {
        let sql = format!(
            "INSERT INTO task_actions (task_id, trigger, position, kind, text, days)
             VALUES ({id}, {values})"
        );
        let r = sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&pool).await;
        assert!(r.is_err(), "{values}");
    }
    assert_eq!(everything(&pool).await, before);
}

/// TK012: one task per action, with the title, the due date and the tags, and nothing
/// else of the checked task. A check of a checked task creates nothing.
#[sqlx::test]
async fn a_check_creates_one_task_per_action(pool: PgPool) {
    let new = NewTask {
        title: "Wash #home",
        due: "2026-11-20",
        start: "2026-11-10",
        tags: "",
        recur: RecurFields::default(),
        remind: "07:00",
    };
    let id = create(&pool, &new, Some(NOW)).await.unwrap();
    let task = handle_of(&pool, id).await;
    update_description(&pool, &task, "how to wash")
        .await
        .unwrap();
    let (_, parent) = add(&pool, "Parent", None, None).await;
    set_parent(&pool, &task, &parent).await.unwrap();
    let actions = [
        ("1", "Dry"),
        ("", "Fold #Linen"),
        ("0", "Iron"),
        ("365", "Dry"),
    ];
    act(&pool, &task, &actions).await;
    flip(&pool, &task, true).await;
    flip(&pool, &task, true).await;
    let made: Vec<(String, Option<String>, String)> = sqlx::query_as(
        "SELECT title, due_date::text, public_id::text FROM tasks WHERE id > $1
          AND title NOT IN ('Parent') ORDER BY id",
    )
    .bind(id)
    .fetch_all(&pool)
    .await
    .unwrap();
    let got: Vec<(&str, Option<&str>)> = made
        .iter()
        .map(|(title, due, _)| (title.as_str(), due.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            ("Dry", Some("2026-11-09")),
            ("Fold", None),
            ("Iron", Some("2026-11-08")),
            ("Dry", Some("2027-11-08")),
        ]
    );
    for (title, _, handle) in &made {
        let d = get_detail(&pool, handle).await.unwrap();
        assert_eq!(
            (d.description, d.start_date, d.remind_at, d.completed),
            (None, None, None, false),
            "{title}"
        );
        assert!(d.recurrence.is_none() && d.parent.is_none());
        assert!(d.subtasks.is_empty() && d.actions.is_empty());
    }
    assert_eq!(names_on(&pool, &made[0].2).await, ["home"]);
    assert_eq!(names_on(&pool, &made[1].2).await, ["Linen", "home"]);
    // A created task has no actions, so checking it starts no chain (TK012-A3).
    let before = count(&pool).await;
    flip(&pool, &made[0].2, true).await;
    assert_eq!(count(&pool).await, before);
}

/// TK012: the days count from today in the owner's zone, not from the task's due date.
#[sqlx::test]
async fn the_days_count_from_the_owners_today(pool: PgPool) {
    // At 12:00 UTC it is the 9th in Kiritimati and still the 8th in Pago Pago.
    for (zone, want) in [
        ("Pacific/Kiritimati", "2026-11-10"),
        ("Pacific/Pago_Pago", "2026-11-09"),
    ] {
        let (_, task) = add(&pool, "Wash", Some("2026-10-01"), None).await;
        act(&pool, &task, &[("1", zone)]).await;
        let check = Check {
            completed: true,
            complete_subtasks: false,
            shown_due: "2026-10-01",
            zone,
        };
        set_completed_with(&pool, &task, &check, Some(NOW))
            .await
            .unwrap();
        assert_eq!(due(&pool, zone).await.as_deref(), Some(want));
    }
}

/// TK012: the tags of the text come first, then those of the task as far as there is
/// room for 10; a tag that is in both, in other case too, counts once.
#[sqlx::test]
async fn the_tags_are_capped_at_ten(pool: PgPool) {
    let (id, task) = add(&pool, "Wash", None, None).await;
    for i in 0..10 {
        let (tag, _) = insert_tag(&pool, &format!("t{i}")).await;
        link(&pool, id, tag).await;
    }
    act(&pool, &task, &[("", "mixed #zz #T3"), ("", "same #T3")]).await;
    flip(&pool, &task, true).await;
    let mixed = names_on(&pool, &named(&pool, "mixed").await).await;
    assert_eq!(
        mixed,
        ["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8", "zz"]
    );
    let same = names_on(&pool, &named(&pool, "same").await).await;
    assert_eq!(same, names_on(&pool, &task).await);
    // Ten tags of its own leave no room for another.
    let (id, full) = add(&pool, "Full", None, None).await;
    let (tag, _) = insert_tag(&pool, "left-out").await;
    link(&pool, id, tag).await;
    let own: String = (0..10).map(|i| format!(" #t{i}")).collect();
    act(&pool, &full, &[("", &format!("ten{own}"))]).await;
    flip(&pool, &full, true).await;
    let ten = names_on(&pool, &named(&pool, "ten").await).await;
    assert!(ten.len() == 10 && !ten.contains(&"left-out".to_owned()));
}

/// TK012: a tag of the text that does not exist (any more) is created; unchecking
/// removes it with the task when nothing else uses it.
#[sqlx::test]
async fn a_missing_tag_is_created_and_cleaned_up(pool: PgPool) {
    let id = create_tagged(&pool, "Wash #keep", "", Some(NOW))
        .await
        .unwrap();
    let task = handle_of(&pool, id).await;
    act(&pool, &task, &[("1", "Dry #house/linen")]).await;
    for round in 0..2 {
        assert_eq!(tag_names(&pool).await, ["keep"], "{round}");
        flip(&pool, &task, true).await;
        assert_eq!(tag_names(&pool).await, ["house", "house/linen", "keep"]);
        flip(&pool, &task, false).await;
        assert_eq!(titles(&pool).await, "Wash");
    }
    flip(&pool, &task, true).await;
    let house: String = sqlx::query_scalar("SELECT public_id::text FROM tags WHERE name = 'house'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let linen = super::tag_handle(&pool, "house/linen").await;
    delete_tag(&pool, &house, &linen).await.unwrap();
    let (_, second) = add(&pool, "Second", None, None).await;
    act(&pool, &second, &[("1", "Iron #house/linen")]).await;
    flip(&pool, &second, true).await;
    let iron = named(&pool, "Iron").await;
    assert_eq!(names_on(&pool, &iron).await, ["house/linen"]);
}

/// TK012 and TA004: after a rename of a tag the actions use the new name, as templates
/// do (`design/tags.md`: "otherwise using the template would bring the old tag back").
#[sqlx::test]
async fn a_renamed_tag_is_renamed_in_actions(pool: PgPool) {
    let id = create_tagged(&pool, "Wash #house", "", Some(NOW))
        .await
        .unwrap();
    let task = handle_of(&pool, id).await;
    act(&pool, &task, &[("1", "Dry #house")]).await;
    let tag = super::tag_handle(&pool, "house").await;
    rename_tag(&pool, &tag, "home").await.unwrap();
    flip(&pool, &task, true).await;
    assert_eq!(tag_names(&pool).await, ["home"]);
}

/// TK012: the created task lands in the same section of the events as the checked one.
#[sqlx::test]
async fn the_phases_are_copied(pool: PgPool) {
    let (id, task) = add(&pool, "Wash", None, None).await;
    let (tag, handle) = insert_tag(&pool, "trip").await;
    link(&pool, id, tag).await;
    let one = event(&pool, "One", &handle, NOW - 1000).await;
    let two = event(&pool, "Two", &handle, NOW - 900).await;
    set_phase(&pool, &task, &one, "after").await.unwrap();
    act(&pool, &task, &[("1", "Dry")]).await;
    flip(&pool, &task, true).await;
    let dry = get_detail(&pool, &named(&pool, "Dry").await).await.unwrap();
    let mut phases: Vec<(String, String)> =
        dry.events.into_iter().map(|e| (e.id, e.phase)).collect();
    phases.sort();
    let mut want = vec![(one, "after".to_owned()), (two, "before".to_owned())];
    want.sort();
    assert_eq!(phases, want);
    flip(&pool, &task, false).await;
    assert_eq!(titles(&pool).await, "Wash");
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

/// Makes the change to the task `made` (titled "Dry", due tomorrow, with the tag `tag`).
async fn change(pool: &PgPool, change: Change, made: &str, tag: &str, event: &str) {
    let no = RecurFields::default();
    let tomorrow = "2026-11-09";
    let dates = |due: &'static str, start: &'static str, rule, remind: &'static str| async move {
        update_dates(pool, made, due, start, &rule, remind)
            .await
            .unwrap();
    };
    match change {
        Change::Nothing => {}
        Change::TagRenamed => rename_tag(pool, tag, "renamed").await.unwrap(),
        Change::CheckedAndUnchecked => {
            set(pool, made, true, tomorrow, NOW + 60).await.unwrap();
            set(pool, made, false, tomorrow, NOW + 70).await.unwrap();
        }
        Change::TitleAndBack => {
            for title in ["Other", "Dry"] {
                update_title(pool, made, title, None).await.unwrap();
            }
        }
        Change::Title => drop(update_title(pool, made, "dry", None).await.unwrap()),
        Change::Description => drop(update_description(pool, made, "x").await.unwrap()),
        Change::Due => dates("2026-11-10", "", no, "").await,
        Change::Start => dates(tomorrow, tomorrow, no, "").await,
        Change::Reminder => dates(tomorrow, "", no, "07:00").await,
        Change::Repeat => dates(tomorrow, "", mondays(""), "").await,
        Change::TagAdded => drop(
            add_task_tag(pool, made, "extra", Some(NOW + 100))
                .await
                .unwrap(),
        ),
        Change::TagRemoved => drop(remove_task_tag(pool, made, tag).await.unwrap()),
        Change::Phase => drop(set_phase(pool, made, event, "after").await.unwrap()),
        Change::Action => act(pool, made, &[("", "more")]).await,
        Change::SubtaskAdded => drop(
            create_subtask(pool, made, "child", Some(NOW + 100))
                .await
                .unwrap(),
        ),
        Change::MadeSubtask => {
            let (_, parent) = add(pool, "Parent", None, None).await;
            set_parent(pool, made, &parent).await.unwrap();
        }
        Change::Checked => set(pool, made, true, tomorrow, NOW + 60).await.unwrap(),
    }
}

/// TK012-A1: unchecking, a month later, keeps a created task that the owner changed in
/// any way, with the change, and removes only one that looks as it was created.
#[sqlx::test]
async fn unchecking_keeps_every_changed_task(pool: PgPool) {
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
        let (id, task) = add(&pool, "Wash", None, None).await;
        let (tag_id, tag) = insert_tag(&pool, &format!("tag{n}")).await;
        link(&pool, id, tag_id).await;
        let event = event(&pool, &format!("E{n}"), &tag, NOW - 9000 + 61 * n as i64).await;
        act(&pool, &task, &[("1", "Dry"), ("", "Untouched")]).await;
        flip(&pool, &task, true).await;
        let made = named(&pool, "Dry").await;
        change(&pool, case, &made, &tag, &event).await;
        let before = get_detail(&pool, &made).await.unwrap();
        set(&pool, &task, false, "", NOW + 30 * DAY).await.unwrap();
        match get_detail(&pool, &made).await {
            Ok(after) => assert!(
                stays && after == before,
                "{case:?} was not removed: {after:?}"
            ),
            Err(_) => assert!(!stays, "{case:?} was lost"),
        }
        assert!(!titles(&pool).await.contains("Untouched"), "{case:?}");
        assert!(!get_detail(&pool, &task).await.unwrap().completed);
        sqlx::query("DELETE FROM tasks")
            .execute(&pool)
            .await
            .unwrap();
    }
}

/// TK012: checking again after unchecking creates the tasks again, once; a changed task
/// that stayed is not touched by the next uncheck. A repeated uncheck does nothing.
#[sqlx::test]
async fn checking_again_creates_them_again(pool: PgPool) {
    let (_, task) = add(&pool, "Wash", None, None).await;
    act(&pool, &task, &[("1", "Dry")]).await;
    flip(&pool, &task, true).await;
    update_title(&pool, &named(&pool, "Dry").await, "Mine", None)
        .await
        .unwrap();
    for _ in 0..2 {
        flip(&pool, &task, false).await;
        assert_eq!(titles(&pool).await, "Mine Wash");
        // Back to how it was created: still the owner's, the uncheck has let it go.
        flip(&pool, &task, false).await;
        flip(&pool, &task, true).await;
        assert_eq!(titles(&pool).await, "Dry Mine Wash");
    }
    let mine = named(&pool, "Mine").await;
    update_title(&pool, &mine, "Dry", None).await.unwrap();
    flip(&pool, &task, false).await;
    assert_eq!(titles(&pool).await, "Dry Wash");
    assert_eq!(named(&pool, "Dry").await, mine);
}

/// TK012-A1: a created task the owner deleted does not come back or disturb the uncheck;
/// one brought back with Undo is the owner's and stays.
#[sqlx::test]
async fn deleted_created_tasks(pool: PgPool) {
    let (_, task) = add(&pool, "Wash", None, None).await;
    act(&pool, &task, &[("1", "Gone"), ("1", "Back"), ("1", "Left")]).await;
    flip(&pool, &task, true).await;
    delete_task(&pool, &named(&pool, "Gone").await)
        .await
        .unwrap();
    let token = delete_task(&pool, &named(&pool, "Back").await)
        .await
        .unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    flip(&pool, &task, false).await;
    assert_eq!(titles(&pool).await, "Back Wash");
}

/// TK012: deleting the task and Undo keep its actions, also those of its subtasks; the
/// tasks it created stay. A checked task that comes back no longer removes them.
#[sqlx::test]
async fn undo_of_a_deletion_keeps_the_actions(pool: PgPool) {
    let (id, task) = add(&pool, "Wash", None, None).await;
    let (_, child) = sub(&pool, id, "Sort", 1).await;
    act(&pool, &task, &[("1", "Dry #a"), ("", "Fold")]).await;
    act(&pool, &child, &[("2", "Count")]).await;
    flip(&pool, &task, true).await;
    assert_eq!(titles(&pool).await, "Count Dry Fold Sort Wash");
    let token = delete_task(&pool, &task).await.unwrap();
    assert_eq!(titles(&pool).await, "Count Dry Fold");
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(
        stored(&pool, &task).await,
        [(Some(1), "Dry #a".into()), (None, "Fold".into())]
    );
    assert_eq!(stored(&pool, &child).await, [(Some(2), "Count".into())]);
    flip(&pool, &task, false).await;
    assert_eq!(titles(&pool).await, "Count Dry Fold Sort Wash");
    flip(&pool, &task, true).await;
    assert_eq!(titles(&pool).await, "Count Dry Dry Fold Fold Sort Wash");
}

/// TK012: a repeating task fires at every check that moves it; a replay with the old
/// date does nothing. Unchecking on the same day removes what the last check created, on
/// the next day nothing.
#[sqlx::test]
async fn a_repeating_task_fires_at_every_check(pool: PgPool) {
    let (_, task) = recurring(&pool, "Wash", "2026-11-09").await;
    act(&pool, &task, &[("1", "Dry")]).await;
    let check = |shown: &'static str, now| set(&pool, &task, true, shown, now);
    check("2026-11-09", NOW).await.unwrap();
    assert_eq!(titles(&pool).await, "Dry Wash");
    for old in ["2026-11-09", "", "nonsense"] {
        check(old, NOW + 10).await.unwrap();
    }
    assert_eq!(titles(&pool).await, "Dry Wash", "replayed");
    // Unchecked on the same day, twice, and checked again.
    for _ in 0..2 {
        set(&pool, &task, false, "", NOW + 20).await.unwrap();
        assert_eq!(titles(&pool).await, "Wash");
        assert_eq!(due(&pool, "Wash").await.as_deref(), Some("2026-11-09"));
    }
    check("2026-11-09", NOW + 30).await.unwrap();
    // On the next day the check can't be undone, so the created task stays.
    set(&pool, &task, false, "", NOW + DAY).await.unwrap();
    assert_eq!(titles(&pool).await, "Dry Wash");
    assert_eq!(due(&pool, "Wash").await.as_deref(), Some("2026-11-16"));
    // The next check fires too; its uncheck leaves the first one's task alone.
    let first = named(&pool, "Dry").await;
    check("2026-11-16", NOW + DAY).await.unwrap();
    assert_eq!(titles(&pool).await, "Dry Dry Wash");
    assert_eq!(due(&pool, "Dry").await.as_deref(), Some("2026-11-10"));
    set(&pool, &task, false, "", NOW + DAY + 10).await.unwrap();
    assert_eq!(titles(&pool).await, "Dry Wash");
    assert_eq!(named(&pool, "Dry").await, first);
}

/// TK012: the check that ends the rule fires too, and unchecking undoes it, also later.
#[sqlx::test]
async fn the_last_check_of_a_rule_fires(pool: PgPool) {
    let new = NewTask {
        title: "Wash",
        due: "2026-11-09",
        start: "",
        tags: "",
        recur: mondays("2026-11-15"),
        remind: "",
    };
    let id = create(&pool, &new, Some(NOW)).await.unwrap();
    let task = handle_of(&pool, id).await;
    act(&pool, &task, &[("1", "Dry")]).await;
    for _ in 0..2 {
        set(&pool, &task, true, "2026-11-09", NOW).await.unwrap();
        assert!(get_detail(&pool, &task).await.unwrap().completed);
        assert_eq!(titles(&pool).await, "Dry Wash");
        // Already checked: nothing more.
        set(&pool, &task, true, "2026-11-09", NOW).await.unwrap();
        assert_eq!(titles(&pool).await, "Dry Wash");
        set(&pool, &task, false, "", NOW + 3 * DAY).await.unwrap();
        assert_eq!(titles(&pool).await, "Wash");
    }
}

/// TK012: subtasks completed together with their parent fire their own actions, those
/// that were checked already do not. Each uncheck undoes only its own task's.
#[sqlx::test]
async fn subtasks_completed_with_the_parent_fire(pool: PgPool) {
    let (id, parent) = add(&pool, "Laundry", None, None).await;
    let (_, open) = sub(&pool, id, "Open", 1).await;
    let (done_id, done) = sub(&pool, id, "Done", 2).await;
    complete_at(&pool, done_id, "2026-11-07 10:00+00").await;
    act(&pool, &parent, &[("1", "P")]).await;
    act(&pool, &open, &[("2", "O")]).await;
    act(&pool, &done, &[("3", "D")]).await;
    let unconfirmed = Check {
        completed: true,
        complete_subtasks: false,
        shown_due: "",
        zone: "UTC",
    };
    let before = everything(&pool).await;
    let r = set_completed_with(&pool, &parent, &unconfirmed, Some(NOW)).await;
    assert_eq!(code(&r), "subtask_open");
    assert_eq!(everything(&pool).await, before);
    flip(&pool, &parent, true).await;
    assert_eq!(titles(&pool).await, "Done Laundry O Open P");
    assert_eq!(due(&pool, "O").await.as_deref(), Some("2026-11-10"));
    let made = named(&pool, "O").await;
    assert_eq!(parent_id_of(&pool, &made).await, None);
    flip(&pool, &parent, false).await;
    assert_eq!(titles(&pool).await, "Done Laundry O Open");
    flip(&pool, &open, false).await;
    assert_eq!(titles(&pool).await, "Done Laundry Open");
}

/// TK012: what the subtasks of a repeating parent created with it is undone with the
/// parent; a task the subtask's own check created before stays.
#[sqlx::test]
async fn a_repeating_parent_is_undone_with_its_subtasks(pool: PgPool) {
    let (id, parent) = recurring(&pool, "Laundry", "2026-11-09").await;
    let (_, a) = sub(&pool, id, "Aa", 1).await;
    let (_, b) = sub(&pool, id, "Bb", 2).await;
    act(&pool, &parent, &[("1", "P")]).await;
    act(&pool, &a, &[("1", "A")]).await;
    act(&pool, &b, &[("1", "B")]).await;
    flip(&pool, &b, true).await;
    set(&pool, &parent, true, "2026-11-09", NOW).await.unwrap();
    assert_eq!(titles(&pool).await, "A Aa B Bb Laundry P");
    // The subtasks are active again, so a replay would complete them once more.
    set(&pool, &parent, true, "2026-11-09", NOW).await.unwrap();
    assert_eq!(titles(&pool).await, "A Aa B Bb Laundry P");
    set(&pool, &parent, false, "", NOW + 10).await.unwrap();
    assert_eq!(titles(&pool).await, "Aa B Bb Laundry");
}

/// TK012-A4: a check that has no room under a limit is refused and writes nothing;
/// exactly at the limit it works (checking frees one active place).
#[sqlx::test]
async fn the_task_limits_refuse_the_whole_check(pool: PgPool) {
    let (_, task) = add(&pool, "Wash", None, None).await;
    seed(&pool, 499, "x").await;
    act(&pool, &task, &[("1", "Dry"), ("1", "Fold")]).await;
    let before = everything(&pool).await;
    assert_eq!(code(&set(&pool, &task, true, "", NOW).await), "task_limit");
    assert_eq!(everything(&pool).await, before);
    act(&pool, &task, &[("1", "Dry")]).await;
    flip(&pool, &task, true).await;
    assert_eq!(active_count(&pool).await, 500);
    // The created task goes first, so there is room for the unchecked one.
    flip(&pool, &task, false).await;
    assert_eq!(active_count(&pool).await, 500);
    // A changed one stays, so there is none; the uncheck is refused as a whole.
    flip(&pool, &task, true).await;
    let dry = named(&pool, "Dry").await;
    update_title(&pool, &dry, "Mine", None).await.unwrap();
    let before = everything(&pool).await;
    assert_eq!(code(&set(&pool, &task, false, "", NOW).await), "task_limit");
    assert_eq!(everything(&pool).await, before);

    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    let (_, task) = add(&pool, "Wash", None, None).await;
    seed_completed(&pool, 1998, "x").await;
    act(&pool, &task, &[("1", "Dry"), ("1", "Fold")]).await;
    let before = everything(&pool).await;
    assert_eq!(code(&set(&pool, &task, true, "", NOW).await), "task_total");
    assert_eq!(everything(&pool).await, before);
    act(&pool, &task, &[("1", "Dry")]).await;
    flip(&pool, &task, true).await;
    assert_eq!(count(&pool).await, 2000);
}

/// TK012-A4: the same for a repeating task (which stays active, so nothing is freed) and
/// for a subtask's action that fails after the parent's worked.
#[sqlx::test]
async fn a_limit_stops_repeating_tasks_and_parents_too(pool: PgPool) {
    let (_, task) = recurring(&pool, "Wash", "2026-11-09").await;
    act(&pool, &task, &[("1", "Dry")]).await;
    seed(&pool, 499, "x").await;
    let before = everything(&pool).await;
    let r = set(&pool, &task, true, "2026-11-09", NOW).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(everything(&pool).await, before);

    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    let (id, parent) = add(&pool, "Laundry", None, None).await;
    let (_, child) = sub(&pool, id, "Sort", 1).await;
    seed(&pool, 498, "x").await;
    act(&pool, &parent, &[("1", "A"), ("1", "B")]).await;
    act(&pool, &child, &[("1", "C")]).await;
    let before = everything(&pool).await;
    let r = set(&pool, &parent, true, "", NOW).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(everything(&pool).await, before);
    act(&pool, &parent, &[("1", "A")]).await;
    flip(&pool, &parent, true).await;
    assert_eq!(active_count(&pool).await, 500);
}

/// TK012-A4: new tags follow the limit of 100 and of 20 a minute; the check is refused
/// then. The rate of new tasks does not apply.
#[sqlx::test]
async fn the_tag_limits_refuse_the_check(pool: PgPool) {
    let (_, task) = add(&pool, "Wash", None, None).await;
    sqlx::query(
        "INSERT INTO tags (name, name_key, created_at)
         SELECT 'n' || g, 'n' || g, '2026-01-01' FROM generate_series(1, 99) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    act(&pool, &task, &[("1", "Dry #new1"), ("1", "Fold #new2")]).await;
    let before = everything(&pool).await;
    assert_eq!(code(&set(&pool, &task, true, "", NOW).await), "tag_limit");
    assert_eq!(everything(&pool).await, before);
    act(&pool, &task, &[("1", "Dry #new1"), ("1", "Fold #n1")]).await;
    flip(&pool, &task, true).await;
    assert_eq!(tag_count(&pool).await, 100);

    sqlx::query("TRUNCATE tags CASCADE")
        .execute(&pool)
        .await
        .unwrap();
    let words = |from: i32, to: i32| -> String { (from..to).map(|i| format!(" #w{i}")).collect() };
    let (_, task) = add(&pool, "Iron", None, None).await;
    let lists = [words(0, 10), words(10, 20), words(20, 21)].map(|w| format!("x{w}"));
    act(
        &pool,
        &task,
        &[("", &lists[0]), ("", &lists[1]), ("", &lists[2])],
    )
    .await;
    let r = set(&pool, &task, true, "", NOW).await;
    assert_eq!(code(&r), "tag_rate");
    assert_eq!(tag_count(&pool).await, 0);
    // 30 tasks within a minute: more than the owner may create by hand.
    let before = count(&pool).await;
    for _ in 0..3 {
        let (_, task) = add(&pool, "Many", None, None).await;
        act(&pool, &task, &[("", "x"); 10]).await;
        flip(&pool, &task, true).await;
    }
    assert_eq!(count(&pool).await, before + 33);
}

/// TK012-A4: two checks at once, of a plain and of a repeating task, create the tasks
/// once; so do a check and an uncheck (all or nothing).
#[sqlx::test]
async fn two_checks_at_once_fire_once(pool: PgPool) {
    let (_, plain) = add(&pool, "Plain", None, None).await;
    let (_, repeating) = recurring(&pool, "Repeating", "2026-11-09").await;
    for (task, shown) in [(&plain, ""), (&repeating, "2026-11-09")] {
        act(&pool, task, &[("1", "A"), ("1", "B")]).await;
        let before = count(&pool).await;
        let (a, b) = bounded(async {
            tokio::join!(
                set(&pool, task, true, shown, NOW),
                set(&pool, task, true, shown, NOW)
            )
        })
        .await;
        assert_eq!((code(&a), code(&b)), ("ok".into(), "ok".into()));
        assert_eq!(count(&pool).await, before + 2, "{shown:?}");
    }
    for _ in 0..5 {
        flip(&pool, &plain, true).await;
        let before = count(&pool).await;
        let (a, b) = bounded(async {
            tokio::join!(
                set(&pool, &plain, false, "", NOW),
                set(&pool, &plain, true, "", NOW)
            )
        })
        .await;
        assert_eq!((code(&a), code(&b)), ("ok".into(), "ok".into()));
        let checked = get_detail(&pool, &plain).await.unwrap().completed;
        let want = if checked { before } else { before - 2 };
        assert_eq!(count(&pool).await, want, "checked: {checked}");
    }
}

/// TK012-A4: a check together with a save runs the old list or the new one, never a mix,
/// and the new list is stored.
#[sqlx::test]
async fn a_check_during_a_save_runs_one_list(pool: PgPool) {
    for _ in 0..8 {
        let (_, task) = add(&pool, "Wash", None, None).await;
        act(&pool, &task, &[("1", "old"), ("1", "old")]).await;
        let new = field(&[("1", "new"), ("1", "new"), ("1", "new")]);
        let (a, b) = bounded(async {
            tokio::join!(
                save(&pool, &task, "completed", &new),
                set(&pool, &task, true, "", NOW)
            )
        })
        .await;
        assert_eq!((code(&a), code(&b)), ("ok".into(), "ok".into()));
        let made = titles(&pool).await;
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
        assert_eq!(stored(&pool, &task).await.len(), 3);
        sqlx::query("DELETE FROM tasks")
            .execute(&pool)
            .await
            .unwrap();
    }
}
