//! Tests for the actions "Change the title" and "Notify my devices" (TK014,
//! `design/timer.md` "Actions"): their settings, and above all which title a task has
//! after timers, checks, unchecks and the owner's own titles in different orders
//! (TK014-A1). Expected values are the validation checks and abuse cases of
//! `user-stories/TK014-More-Actions.md`. "Now" is [`NOW`], Sunday 2026-11-08 12:00 UTC.
//! The notifications themselves are in `reminders/tests/action_notifications.rs`,
//! backups in `backup/tests/more_actions.rs`, the page in `scripts/browser-test.py`.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, add, bounded, count, names_on, seed,
    subtasks::{code, recurring, sub},
    timers::{begin, pass, set, waiting},
};
use crate::tasks::{
    action_store::save,
    actions::ActionKind,
    delete::{delete_task, undo_delete_task},
    edit::{get_detail, update_dates, update_title},
    messages::task_error_message,
    recurrence::RecurFields,
    service::lock_instance,
    subtask_store::set_parent,
    title_store,
};

/// The due date of the repeating tasks, a Monday.
const DUE: &str = "2026-11-09";

/// The title of the task and, when one waits to come back, `|` and that title.
async fn look(pool: &PgPool, task: &str) -> String {
    let (title, original): (String, Option<String>) = sqlx::query_as(
        "SELECT t.title, s.original FROM tasks t LEFT JOIN task_titles s ON s.task_id = t.id
          WHERE t.public_id = $1::uuid",
    )
    .bind(task)
    .fetch_one(pool)
    .await
    .unwrap();
    original.map_or(title.clone(), |original| format!("{title}|{original}"))
}

/// The due date of the task, empty for none.
async fn due(pool: &PgPool, task: &str) -> String {
    let detail = get_detail(pool, task).await.unwrap();
    detail.due_date.unwrap_or_default()
}

/// Saves the rule "every Monday" with the last day `until`, or no rule for `None`; the
/// due date stays.
async fn repeat(pool: &PgPool, task: &str, until: Option<&str>) {
    let rule = RecurFields {
        recur: if until.is_some() { "weekly" } else { "" },
        weekday: if until.is_some() { "1" } else { "" },
        until: until.unwrap_or_default(),
        ..RecurFields::default()
    };
    let due = due(pool, task).await;
    update_dates(pool, task, &due, "", &rule, "").await.unwrap();
}

/// Gives the task one `change_title` for `trigger`.
async fn retitle(pool: &PgPool, task: &str, trigger: &str, title: &str) {
    let action = format!("change_title\t\t{title}");
    save(pool, task, trigger, &action).await.unwrap();
}

/// The timer of the task runs out and changes its title.
async fn time_up(pool: &PgPool, task: &str, title: &str) {
    retitle(pool, task, "timer_ended", title).await;
    begin(pool, task, 1, NOW).await;
    assert_eq!(pass(pool, NOW + 60).await, 1);
}

/// Checks or unchecks the task with the date its row shows; subtasks are confirmed.
async fn flip(pool: &PgPool, task: &str, completed: bool) {
    let shown = due(pool, task).await;
    set(pool, task, completed, &shown, NOW).await.unwrap();
}

/// Does each step with the task and compares [`look`] after it. Steps: `timer <title>`
/// (its time is up, the title changes), `check`, `uncheck`, `type <title>` (the owner),
/// `on check <title>` (the action of the check; empty for none), `repeat <last day>`,
/// `no rule`, and `delete and undo`.
async fn play(pool: &PgPool, task: &str, steps: &[(&str, &str)]) {
    for (n, (step, want)) in steps.iter().enumerate() {
        match step.split_once(' ').unwrap_or((step, "")) {
            ("timer", title) => time_up(pool, task, title).await,
            ("check", "") => flip(pool, task, true).await,
            ("uncheck", "") => flip(pool, task, false).await,
            ("type", title) => {
                update_title(pool, task, title, Some(NOW)).await.unwrap();
            }
            ("on", "check ") => drop(save(pool, task, "completed", "").await.unwrap()),
            ("on", title) => {
                let title = title.strip_prefix("check ").unwrap();
                retitle(pool, task, "completed", title).await;
            }
            ("repeat", until) => repeat(pool, task, Some(until)).await,
            ("no", "rule") => repeat(pool, task, None).await,
            ("delete", "and undo") => {
                let token = delete_task(pool, task).await.unwrap();
                undo_delete_task(pool, &token, None).await.unwrap();
            }
            _ => panic!("unknown step {step}"),
        }
        let all: Vec<&str> = steps[..=n].iter().map(|(step, _)| *step).collect();
        assert_eq!(look(pool, task).await, *want, "after {all:?}");
    }
}

/// Plays every list of steps with a new repeating task "A".
async fn play_repeating(pool: &PgPool, cases: &[&[(&str, &str)]]) {
    for steps in cases {
        let (_, task) = recurring(pool, "A", DUE).await;
        play(pool, &task, steps).await;
        sqlx::query("DELETE FROM tasks")
            .execute(pool)
            .await
            .unwrap();
    }
}

/// Every row an action could touch, to prove that nothing was written.
async fn everything(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT 'task ' || t::text FROM tasks t
         UNION ALL SELECT 'tag ' || t::text FROM tags t
         UNION ALL SELECT 'rule ' || t::text FROM task_recurrence t
         UNION ALL SELECT 'action ' || t::text FROM task_actions t
         UNION ALL SELECT 'created ' || t::text FROM action_created_tasks t
         UNION ALL SELECT 'title ' || t::text FROM task_titles t
         UNION ALL SELECT 'notify ' || t::text FROM action_notifications t
         ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// TK014: all types are saved in order for both triggers and come back; a title that
/// looks like markup or has a `#` that makes no tag is kept as it is.
#[sqlx::test]
async fn all_types_are_saved(pool: PgPool) {
    let (_, task) = add(&pool, "Wash", None, None).await;
    let long = "x".repeat(200);
    let raw = format!(
        "notify\t\t\nchange_title\t\t  Hang up  \ncreate_task\t1\tFold #home\nchange_title\t\t{long}\n\
         change_title\t\t<b>C# 1</b>\nnotify\t\t"
    );
    for trigger in ["completed", "timer_ended"] {
        let detail = save(&pool, &task, trigger, &raw).await.unwrap();
        assert_eq!(get_detail(&pool, &task).await.unwrap(), detail);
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
    assert_eq!(look(&pool, &task).await, "Wash");
}

/// TK014-A5: each wrong value has its code and changes nothing, also next to a right
/// line. The database refuses them as well.
#[sqlx::test]
async fn wrong_settings_are_refused(pool: PgPool) {
    let (id, task) = add(&pool, "Wash", None, None).await;
    retitle(&pool, &task, "completed", "fine").await;
    let before = everything(&pool).await;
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
            let r = save(&pool, &task, trigger, &raw).await;
            assert_eq!(code(&r), want, "{line:.40?}");
        }
    }
    let eleven = ["notify\t\t"; 11].join("\n");
    let r = save(&pool, &task, "completed", &eleven).await;
    assert_eq!(code(&r), "action_limit");
    let r = save(&pool, UNKNOWN, "completed", "notify\t\t").await;
    assert_eq!(code(&r), "task_gone");
    for values in [
        "'notify', 'x', NULL",
        "'notify', '', 0",
        "'change_title', 'x', 0",
        "'change_title', '', NULL",
        "'change_title', repeat('x', 201), NULL",
        "'create_task', '', NULL",
        "'other', 'x', NULL",
    ] {
        let sql = format!(
            "INSERT INTO task_actions (task_id, trigger, position, kind, text, days)
             VALUES ({id}, 'completed', 5, {values})"
        );
        let r = sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&pool).await;
        assert!(r.is_err(), "{values}");
    }
    assert_eq!(everything(&pool).await, before);
    let unknown = task_error_message("no such code");
    assert_ne!(task_error_message("action_tag"), unknown);
    for kind in ActionKind::ALL {
        assert_eq!(ActionKind::parse(kind.as_str()), Some(kind));
    }
}

/// TK014-A1: a task that doesn't repeat. Nothing comes back by itself; unchecking undoes
/// only the title of that check, and only when nobody changed it since.
#[sqlx::test]
async fn titles_of_a_plain_task(pool: PgPool) {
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
        let (_, task) = add(&pool, "A", None, None).await;
        play(&pool, &task, steps).await;
    }
}

/// TK014-A1: the titles that a timer gave a repeating task. The first one comes back at
/// the next occurrence; a title the owner types, also with a `#tag`, wins.
#[sqlx::test]
async fn titles_of_a_repeating_task_with_a_timer(pool: PgPool) {
    play_repeating(
        &pool,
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
#[sqlx::test]
async fn titles_when_the_check_changes_them(pool: PgPool) {
    play_repeating(
        &pool,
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
#[sqlx::test]
async fn titles_at_the_last_occurrence(pool: PgPool) {
    play_repeating(
        &pool,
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
#[sqlx::test]
async fn titles_when_the_rule_goes(pool: PgPool) {
    play_repeating(
        &pool,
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
#[sqlx::test]
async fn titles_after_undoing_a_deletion(pool: PgPool) {
    play_repeating(
        &pool,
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
    let (pid, parent) = recurring(&pool, "P", DUE).await;
    let (_, child) = sub(&pool, pid, "s", 1).await;
    time_up(&pool, &child, "T").await;
    let token = delete_task(&pool, &parent).await.unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(look(&pool, &child).await, "T|s");
    flip(&pool, &parent, true).await;
    assert_eq!(look(&pool, &child).await, "s");
}

/// TK014-A1: adding a tag by typing it in the title field doesn't change the title, so
/// the first one still comes back; otherwise it is lost without the owner touching it.
#[sqlx::test]
async fn a_tag_typed_in_the_title_keeps_the_first_title(pool: PgPool) {
    let (_, task) = recurring(&pool, "Wash", DUE).await;
    time_up(&pool, &task, "Hang up").await;
    let typed = "Hang up #home";
    update_title(&pool, &task, typed, Some(NOW)).await.unwrap();
    assert_eq!(names_on(&pool, &task).await, ["home"]);
    flip(&pool, &task, true).await;
    assert_eq!(look(&pool, &task).await, "Wash");
}

/// TK014-A1: the subtasks of a repeating parent get their first titles back when the
/// parent moves on, and unchecking the parent undoes that. With the parent or before it.
#[sqlx::test]
async fn titles_of_subtasks_of_a_repeating_parent(pool: PgPool) {
    let (pid, parent) = recurring(&pool, "P", DUE).await;
    let (_, a) = sub(&pool, pid, "a", 1).await;
    let (_, b) = sub(&pool, pid, "b", 2).await;
    let now = async |step: &str, want: [&str; 3]| {
        let mut got = Vec::new();
        for task in [&parent, &a, &b] {
            got.push(look(&pool, task).await);
        }
        assert_eq!(got, want, "{step}");
    };
    // Timers; a is checked alone before the parent, b together with it.
    time_up(&pool, &parent, "PT").await;
    time_up(&pool, &a, "aT").await;
    now("timers", ["PT|P", "aT|a", "b"]).await;
    flip(&pool, &a, true).await;
    now("a alone", ["PT|P", "aT|a", "b"]).await;
    flip(&pool, &parent, true).await;
    now("all", ["P", "a", "b"]).await;
    flip(&pool, &parent, false).await;
    now("undone", ["PT|P", "aT|a", "b"]).await;
    flip(&pool, &parent, true).await;
    now("again", ["P", "a", "b"]).await;

    // Their checks change titles, too.
    for (task, title) in [(&parent, "PC"), (&a, "aC"), (&b, "bC")] {
        retitle(&pool, task, "completed", title).await;
    }
    flip(&pool, &a, true).await;
    now("a alone", ["P", "aC|a", "b"]).await;
    flip(&pool, &a, false).await;
    now("a alone undone", ["P", "a", "b"]).await;
    flip(&pool, &a, true).await;
    flip(&pool, &parent, true).await;
    // a was checked before: its first title is back. b's check changed it just now.
    now("all", ["PC|P", "a", "bC|b"]).await;
    flip(&pool, &parent, false).await;
    now("undone", ["P", "aC|a", "b"]).await;
    flip(&pool, &parent, true).await;
    now("again", ["PC|P", "aC|a", "bC|b"]).await;
    // The owner's title of a subtask stays, whatever happens to the parent.
    update_title(&pool, &a, "mine", Some(NOW)).await.unwrap();
    flip(&pool, &parent, false).await;
    now("undone", ["P", "mine", "b"]).await;
    flip(&pool, &parent, true).await;
    flip(&pool, &parent, true).await;
    now("two more", ["PC|P", "aC|mine", "bC|b"]).await;
}

/// TK014-A1: the subtasks of a plain parent, and those completed with the last
/// occurrence, keep the titles of their check; each uncheck undoes its own task.
#[sqlx::test]
async fn titles_of_subtasks_that_stay_checked(pool: PgPool) {
    let (plain_id, plain) = add(&pool, "P", None, None).await;
    let (last_id, last) = recurring(&pool, "P", DUE).await;
    repeat(&pool, &last, Some(DUE)).await;
    for (id, parent) in [(plain_id, &plain), (last_id, &last)] {
        let (_, child) = sub(&pool, id, "s", 1).await;
        retitle(&pool, parent, "completed", "PC").await;
        retitle(&pool, &child, "completed", "sC").await;
        flip(&pool, parent, true).await;
        assert_eq!(look(&pool, parent).await, "PC");
        assert_eq!(look(&pool, &child).await, "sC");
        flip(&pool, parent, false).await;
        assert_eq!(look(&pool, parent).await, "P");
        assert_eq!(look(&pool, &child).await, "sC");
        flip(&pool, &child, false).await;
        assert_eq!(look(&pool, &child).await, "s");
    }
}

/// TK014-A1: a task whose title changed before it became a subtask keeps it. One that is
/// dragged out and back (Undo) still gets its first title back, and one that was dragged
/// out between the check and the uncheck of the parent does, too.
#[sqlx::test]
async fn titles_when_a_task_moves_between_parents(pool: PgPool) {
    let (_, parent) = recurring(&pool, "P", DUE).await;
    let (_, task) = add(&pool, "s", None, None).await;
    time_up(&pool, &task, "T").await;
    set_parent(&pool, &task, &parent).await.unwrap();
    flip(&pool, &parent, true).await;
    assert_eq!(look(&pool, &task).await, "T");

    time_up(&pool, &task, "U").await;
    assert_eq!(look(&pool, &task).await, "U|T");
    set_parent(&pool, &task, "").await.unwrap();
    set_parent(&pool, &task, &parent).await.unwrap();
    flip(&pool, &parent, true).await;
    assert_eq!(look(&pool, &task).await, "T");

    retitle(&pool, &task, "completed", "C").await;
    flip(&pool, &parent, true).await;
    assert_eq!(look(&pool, &task).await, "C|T");
    set_parent(&pool, &task, "").await.unwrap();
    flip(&pool, &parent, false).await;
    assert_eq!(look(&pool, &task).await, "T");
    flip(&pool, &parent, true).await;
    assert_eq!(look(&pool, &task).await, "T");
}

/// TK014-A1: "The same when the repeat rule is removed" holds for the subtasks, too.
#[sqlx::test]
async fn removing_the_rule_of_a_parent_keeps_its_subtasks_titles(pool: PgPool) {
    let (pid, parent) = recurring(&pool, "P", DUE).await;
    let (_, child) = sub(&pool, pid, "s", 1).await;
    time_up(&pool, &child, "T").await;
    repeat(&pool, &parent, None).await;
    repeat(&pool, &parent, Some("")).await;
    flip(&pool, &parent, true).await;
    assert_eq!(look(&pool, &child).await, "T");
}

/// TK014-A1: two checks of a repeating task at once, and a timer that ends at the moment
/// of a check, in both orders. One check counts, and the first title is not lost.
#[sqlx::test]
async fn titles_when_two_things_happen_at_once(pool: PgPool) {
    for rival in ["check", "timer first", "check first"] {
        let (_, task) = recurring(&pool, "A", DUE).await;
        time_up(&pool, &task, "T").await;
        retitle(&pool, &task, "timer_ended", "U").await;
        begin(&pool, &task, 1, NOW).await;
        let mut gate = pool.begin().await.unwrap();
        lock_instance(&mut gate).await.unwrap();
        let check = || {
            let (pool, task) = (pool.clone(), task.clone());
            tokio::spawn(async move { set(&pool, &task, true, DUE, NOW + 60).await.unwrap() })
        };
        let timer = || {
            let pool = pool.clone();
            tokio::spawn(async move {
                pass(&pool, NOW + 60).await;
            })
        };
        bounded(async {
            let first = if rival == "timer first" {
                timer()
            } else {
                check()
            };
            waiting(&pool, 1).await;
            let second = if rival == "check first" {
                timer()
            } else {
                check()
            };
            waiting(&pool, 2).await;
            gate.commit().await.unwrap();
            first.await.unwrap();
            second.await.unwrap();
        })
        .await;
        assert_eq!(look(&pool, &task).await, "A", "{rival}");
        assert_eq!(due(&pool, &task).await, "2026-11-16", "{rival}");
        flip(&pool, &task, false).await;
        let want = if rival == "timer first" { "U|A" } else { "T|A" };
        assert_eq!(look(&pool, &task).await, want, "{rival}");
    }
}

/// TK014-A1: the owner saves a title at the moment an action changes it. The owner's is
/// the last, so it must stay; the save has to wait for the action's transaction before
/// it forgets the first title.
#[sqlx::test]
async fn a_title_typed_while_an_action_runs_stays(pool: PgPool) {
    let (id, task) = recurring(&pool, "A", DUE).await;
    let mut action = pool.begin().await.unwrap();
    lock_instance(&mut action).await.unwrap();
    title_store::change(&mut action, id, "T").await.unwrap();
    let typing = {
        let (pool, task) = (pool.clone(), task.clone());
        tokio::spawn(async move { update_title(&pool, &task, "X", Some(NOW)).await.unwrap() })
    };
    bounded(waiting(&pool, 1)).await;
    action.commit().await.unwrap();
    bounded(typing).await.unwrap();
    assert_eq!(get_detail(&pool, &task).await.unwrap().title, "X");
    flip(&pool, &task, true).await;
    assert_eq!(look(&pool, &task).await, "X");
}

/// TK014 with TK012: the types together, in the order of the list. The new title has no
/// effect on the created task; unchecking removes that and puts the title back.
#[sqlx::test]
async fn the_types_work_together(pool: PgPool) {
    let (_, task) = add(&pool, "Wash", None, None).await;
    let raw = "change_title\t\tFirst\ncreate_task\t1\tDry\nnotify\t\t\nchange_title\t\tSecond";
    save(&pool, &task, "completed", raw).await.unwrap();
    let titles = async || -> Vec<String> {
        sqlx::query_scalar("SELECT title FROM tasks ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    for _ in 0..2 {
        flip(&pool, &task, true).await;
        assert_eq!(titles().await, ["Second", "Dry"]);
        flip(&pool, &task, false).await;
        assert_eq!(titles().await, ["Wash"]);
    }
}

/// TK014-A4: a check that a limit refuses changes no title and queues no notification,
/// also when those came before the refused action; a replay of an old check neither.
#[sqlx::test]
async fn a_refused_check_changes_nothing(pool: PgPool) {
    let (_, task) = recurring(&pool, "A", DUE).await;
    time_up(&pool, &task, "T").await;
    let raw = "change_title\t\tC\nnotify\t\t\ncreate_task\t1\tDry";
    save(&pool, &task, "completed", raw).await.unwrap();
    seed(&pool, 499, "x").await;
    let before = everything(&pool).await;
    let r = set(&pool, &task, true, DUE, NOW).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(everything(&pool).await, before);
    set(&pool, &task, true, "2026-11-02", NOW).await.unwrap();
    assert_eq!(everything(&pool).await, before);
    sqlx::query("DELETE FROM tasks WHERE title LIKE 'x%'")
        .execute(&pool)
        .await
        .unwrap();
    flip(&pool, &task, true).await;
    assert_eq!(look(&pool, &task).await, "C|A");
    assert_eq!(count(&pool).await, 2);
}
