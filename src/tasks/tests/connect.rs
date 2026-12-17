//! Database tests for connecting a task as a subtask (TK010, `design/subtasks.md`
//! "Connecting by dragging", AS-70, GAP-104), against `subtask_store::set_parent`
//! and `subtask_store::parent_candidates`, and the nested lists afterwards. HTTP
//! checks (Origin, session, status codes, JSON, server-rendered drag handles) are
//! in `http/connect.rs`. Expected values are the validation checks and abuse cases
//! of `user-stories/TK010-Connect-Subtask.md`.

use sqlx::PgPool;

use super::{
    UNKNOWN, add, bounded, complete_at,
    subtasks::{
        assert_unique, at_now, code, dump, flat, join, parent_id_of, recurring, seed_subs, sub,
        sub_titles, top, two_level_links,
    },
};
use crate::tasks::{
    delete::delete_task,
    subtask_store::{parent_candidates, set_parent},
    views::View,
};

/// The number of subtasks of the task with internal id `parent`.
async fn subtask_count(pool: &PgPool, parent: i64) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM tasks WHERE parent_id = $1")
        .bind(parent)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The handles a candidate list names, in order.
async fn candidates(pool: &PgPool, task: &str) -> Vec<String> {
    parent_candidates(pool, task)
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect()
}

/// TK010: `set_task_parent(A, B)` makes A a subtask of B (no previous parent);
/// the All list shows A under B and not at the top level; `(A, "")` makes it
/// independent and returns B; sending the returned previous parent back (Undo)
/// restores each state.
#[sqlx::test]
async fn make_subtask_independent_and_undo(pool: PgPool) {
    let (bid, b) = add(&pool, "B-PARENT", None, None).await;
    let (_, a) = add(&pool, "A-MOVED", None, None).await;
    assert_eq!(set_parent(&pool, &a, &b).await.unwrap(), None);
    assert_eq!(parent_id_of(&pool, &a).await, Some(bid));
    let (rows, _) = at_now(&pool, View::All).await;
    assert_unique(&rows);
    assert!(rows.iter().all(|r| r.id != a), "A still at the top level");
    assert_eq!(sub_titles(top(&rows, &b)), ["A-MOVED"]);
    assert_eq!(top(&rows, &b).subtasks_total, 1);

    // Make independent: the previous parent comes back for Undo.
    let prev = set_parent(&pool, &a, "").await.unwrap();
    assert_eq!(prev.as_deref(), Some(b.as_str()));
    assert_eq!(parent_id_of(&pool, &a).await, None);
    let (rows, _) = at_now(&pool, View::All).await;
    assert!(top(&rows, &b).subtasks.is_empty());
    top(&rows, &a);

    // Undo of "make independent": back under B; it had no parent before.
    assert_eq!(set_parent(&pool, &a, &prev.unwrap()).await.unwrap(), None);
    assert_eq!(parent_id_of(&pool, &a).await, Some(bid));

    // Undo of "make subtask" (previous parent None, sent as ""): independent.
    let prev = set_parent(&pool, &a, "").await.unwrap();
    assert_eq!(prev.as_deref(), Some(b.as_str()));
    assert_eq!(set_parent(&pool, &a, "").await.unwrap(), None);
    assert_eq!(parent_id_of(&pool, &a).await, None);
    assert_eq!(two_level_links(&pool).await, 0);
}

/// TK010: moving a subtask onto another task moves it (returns the old parent);
/// Undo with that handle moves it back; the lists follow.
#[sqlx::test]
async fn moving_a_subtask_to_another_parent(pool: PgPool) {
    let (p1id, p1) = add(&pool, "P-ONE", None, None).await;
    let (p2id, p2) = add(&pool, "P-TWO", None, None).await;
    let (_, s) = sub(&pool, p1id, "S-CHILD", 1).await;
    let prev = set_parent(&pool, &s, &p2).await.unwrap();
    assert_eq!(prev.as_deref(), Some(p1.as_str()));
    assert_eq!(parent_id_of(&pool, &s).await, Some(p2id));
    let (rows, _) = at_now(&pool, View::All).await;
    assert_unique(&rows);
    assert!(top(&rows, &p1).subtasks.is_empty());
    assert_eq!(sub_titles(top(&rows, &p2)), ["S-CHILD"]);
    // Undo.
    let prev = set_parent(&pool, &s, &prev.unwrap()).await.unwrap();
    assert_eq!(prev.as_deref(), Some(p2.as_str()));
    assert_eq!(parent_id_of(&pool, &s).await, Some(p1id));
    assert_eq!(subtask_count(&pool, p2id).await, 0);
}

/// TK010-A1, A5: self is `subtask_self`; a parent onto a task and a task onto a
/// subtask are `subtask_depth`; a recurring task is `subtask_recur`; a parent with
/// 50 is `subtask_limit` (completed subtasks count). Each writes nothing. The
/// order of the rules holds when several apply.
#[sqlx::test]
async fn rule_violations_write_nothing(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 1).await;
    let (_, x) = add(&pool, "X", None, None).await;
    let (_, r) = recurring(&pool, "R", "2026-11-09").await;
    let (fid, full) = add(&pool, "FULL", None, None).await;
    seed_subs(&pool, fid, 49, "f").await;
    let (done, _) = sub(&pool, fid, "done", 100).await;
    complete_at(&pool, done, "2026-11-01 10:00+00").await;
    let before = dump(&pool).await;
    for (task, parent, want) in [
        (&x, &x, "subtask_self"),
        (&p, &p, "subtask_self"),
        (&r, &r, "subtask_self"),
        (&p, &x, "subtask_depth"),
        (&x, &s, "subtask_depth"),
        (&s, &s, "subtask_self"),
        (&p, &full, "subtask_depth"),
        (&r, &x, "subtask_recur"),
        (&r, &full, "subtask_recur"),
        (&x, &full, "subtask_limit"),
        (&s, &full, "subtask_limit"),
    ] {
        let got = code(&set_parent(&pool, task, parent).await);
        assert_eq!(got, want, "{task} -> {parent}");
    }
    assert_eq!(dump(&pool).await, before);
    assert_eq!(two_level_links(&pool).await, 0);
}

/// TK010-A5: at the limit, a subtask "moved" onto its own parent of 50 is allowed
/// and changes nothing (it is not counted twice); a subtask of another full
/// parent is refused there; a parent with 49 takes one more (50) and then
/// refuses.
#[sqlx::test]
async fn moves_at_the_subtask_limit(pool: PgPool) {
    let (aid, a) = add(&pool, "FULL-A", None, None).await;
    seed_subs(&pool, aid, 49, "a").await;
    let (_, sa) = sub(&pool, aid, "SA", 100).await;
    let (bid, b) = add(&pool, "FULL-B", None, None).await;
    seed_subs(&pool, bid, 49, "b").await;
    let (_, sb) = sub(&pool, bid, "SB", 100).await;
    let (cid, c) = add(&pool, "FORTY-NINE", None, None).await;
    seed_subs(&pool, cid, 49, "c").await;

    let before = dump(&pool).await;
    let prev = set_parent(&pool, &sa, &a).await.unwrap();
    assert_eq!(prev.as_deref(), Some(a.as_str()));
    assert_eq!(dump(&pool).await, before, "same parent changes nothing");
    assert_eq!(subtask_count(&pool, aid).await, 50);

    assert_eq!(code(&set_parent(&pool, &sb, &a).await), "subtask_limit");
    assert_eq!(dump(&pool).await, before);

    // A move from a full parent to one with 49: both end at 49 and 50.
    let prev = set_parent(&pool, &sb, &c).await.unwrap();
    assert_eq!(prev.as_deref(), Some(b.as_str()));
    assert_eq!(subtask_count(&pool, bid).await, 49);
    assert_eq!(subtask_count(&pool, cid).await, 50);
    let before = dump(&pool).await;
    assert_eq!(code(&set_parent(&pool, &sa, &c).await), "subtask_limit");
    assert_eq!(dump(&pool).await, before);
}

/// TK010-A3: malformed, numeric, unknown, deleted, empty (task field) and other
/// non-UUID handles in either field are `task_gone`, all alike; nothing written.
/// Only exactly `""` as parent means "independent": a blank is `task_gone`.
#[sqlx::test]
async fn bad_handles_in_either_field_are_task_gone(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 1).await;
    let (xid, x) = add(&pool, "X", None, None).await;
    let (_, gone) = add(&pool, "gone", None, None).await;
    delete_task(&pool, &gone).await.unwrap();
    let before = dump(&pool).await;
    let db_id = xid.to_string();
    let braced = format!("{{{x}}}");
    let spaced = format!(" {x}");
    let bad = [
        UNKNOWN,
        "1",
        "0",
        "-1",
        "abc",
        db_id.as_str(),
        gone.as_str(),
        braced.as_str(),
        spaced.as_str(),
        "'; DROP TABLE tasks;--",
    ];
    for h in bad {
        assert_eq!(
            code(&set_parent(&pool, h, &p).await),
            "task_gone",
            "task {h:?}"
        );
        assert_eq!(
            code(&set_parent(&pool, h, "").await),
            "task_gone",
            "task {h:?} ''"
        );
        assert_eq!(
            code(&set_parent(&pool, &x, h).await),
            "task_gone",
            "parent {h:?}"
        );
        assert_eq!(
            code(&set_parent(&pool, &s, h).await),
            "task_gone",
            "parent {h:?}"
        );
        assert_eq!(
            code(&set_parent(&pool, h, h).await),
            "task_gone",
            "both {h:?}"
        );
    }
    for blank in [" ", "\t", "null"] {
        assert_eq!(
            code(&set_parent(&pool, &s, blank).await),
            "task_gone",
            "{blank:?}"
        );
    }
    assert_eq!(code(&set_parent(&pool, "", &p).await), "task_gone");
    assert_eq!(code(&set_parent(&pool, "", "").await), "task_gone");
    assert_eq!(dump(&pool).await, before);
}

/// TK010-A4: an Undo after the previous parent was deleted is `task_gone` and
/// writes nothing.
#[sqlx::test]
async fn undo_onto_a_deleted_parent_is_task_gone(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 1).await;
    let prev = set_parent(&pool, &s, "").await.unwrap().unwrap();
    assert_eq!(prev, p);
    delete_task(&pool, &p).await.unwrap();
    let before = dump(&pool).await;
    assert_eq!(code(&set_parent(&pool, &s, &prev).await), "task_gone");
    assert_eq!(dump(&pool).await, before);
}

/// TK010-A1 (GAP-104): in parallel `(A, B)` and `(B, A)`: one wins, the other is
/// `subtask_depth`, never a server error; one level remains. Repeated rounds.
#[sqlx::test]
async fn parallel_cross_moves_leave_one_level(pool: PgPool) {
    for round in 0..8 {
        let (_, a) = add(&pool, &format!("A{round}"), None, None).await;
        let (_, b) = add(&pool, &format!("B{round}"), None, None).await;
        let calls: Vec<_> = [(a.clone(), b.clone()), (b.clone(), a.clone())]
            .into_iter()
            .map(|(task, parent)| {
                let pool = pool.clone();
                tokio::spawn(async move { code(&set_parent(&pool, &task, &parent).await) })
            })
            .collect();
        let mut results = bounded(join(calls)).await;
        results.sort();
        assert_eq!(results, ["ok", "subtask_depth"], "round {round}");
        let linked = [parent_id_of(&pool, &a).await, parent_id_of(&pool, &b).await];
        assert_eq!(
            linked.iter().filter(|p| p.is_some()).count(),
            1,
            "round {round}"
        );
        assert_eq!(two_level_links(&pool).await, 0, "round {round}");
    }
}

/// TK010-A1: a chain in parallel (`(A, B)`, `(B, C)`, `(C, A)`): at most two
/// succeed, the rest are `subtask_depth`; never a server error, one level.
#[sqlx::test]
async fn parallel_chain_moves_leave_one_level(pool: PgPool) {
    for round in 0..5 {
        let mut h = Vec::new();
        for n in ["A", "B", "C"] {
            h.push(add(&pool, &format!("{n}{round}"), None, None).await.1);
        }
        let pairs = [(0, 1), (1, 2), (2, 0)];
        let calls: Vec<_> = pairs
            .iter()
            .map(|&(t, p)| {
                let (pool, task, parent) = (pool.clone(), h[t].clone(), h[p].clone());
                tokio::spawn(async move { code(&set_parent(&pool, &task, &parent).await) })
            })
            .collect();
        let results = bounded(join(calls)).await;
        assert!(
            results.iter().all(|c| c == "ok" || c == "subtask_depth"),
            "{results:?}"
        );
        assert!(results.iter().any(|c| c == "ok"), "{results:?}");
        assert_eq!(two_level_links(&pool).await, 0, "round {round}");
    }
}

/// TK010-A5: 10 parallel moves onto a parent with 49 subtasks: exactly one
/// succeeds, the others are `subtask_limit`, never a server error; 50 in the end.
#[sqlx::test]
async fn parallel_moves_onto_forty_nine_end_at_fifty(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    seed_subs(&pool, pid, 49, "s").await;
    let mut movers = Vec::new();
    for i in 0..10 {
        movers.push(add(&pool, &format!("m{i}"), None, None).await.1);
    }
    let calls: Vec<_> = movers
        .into_iter()
        .map(|task| {
            let (pool, p) = (pool.clone(), p.clone());
            tokio::spawn(async move { code(&set_parent(&pool, &task, &p).await) })
        })
        .collect();
    let results = bounded(join(calls)).await;
    assert_eq!(
        results.iter().filter(|c| *c == "ok").count(),
        1,
        "{results:?}"
    );
    assert!(
        results.iter().all(|c| c == "ok" || c == "subtask_limit"),
        "{results:?}"
    );
    assert_eq!(subtask_count(&pool, pid).await, 50);
}

/// TK010: the candidates are the active tasks that are not subtasks, not the task
/// itself, not its current parent and below 50 subtasks, newest first. Completed
/// tasks, subtasks, full parents (completed subtasks count) are left out; a parent
/// with 49 and a recurring task are offered. Read-only.
#[sqlx::test]
async fn candidates_are_valid_parents_newest_first(pool: PgPool) {
    // The recurring task goes through `create` (rate window), so it comes first.
    let (_, r) = recurring(&pool, "RECUR", "2026-11-09").await;
    let (fid, _) = add(&pool, "FULL", None, None).await;
    seed_subs(&pool, fid, 49, "f").await;
    let (done, _) = sub(&pool, fid, "f-done", 100).await;
    complete_at(&pool, done, "2026-11-01 10:00+00").await;
    let (nid, nine) = add(&pool, "FORTY-NINE", None, None).await;
    seed_subs(&pool, nid, 48, "n").await;
    let (_, in_nine) = sub(&pool, nid, "IN-NINE", 100).await;
    let (cid, _) = add(&pool, "DONE", None, None).await;
    complete_at(&pool, cid, "2026-11-01 10:00+00").await;
    let (_, old) = add(&pool, "OLD", None, None).await;
    let (_, t) = add(&pool, "T", None, None).await;
    let (_, newest) = add(&pool, "NEWEST", None, None).await;
    // Creation order: insertion order, whatever clock each helper used.
    sqlx::query(
        "UPDATE tasks SET created_at = TIMESTAMPTZ '2026-01-01 00:00+00' + id * interval '1 minute'
          WHERE parent_id IS NULL",
    )
    .execute(&pool)
    .await
    .unwrap();
    // RECUR just after FORTY-NINE.
    sqlx::query(
        "UPDATE tasks SET created_at = (SELECT created_at + interval '1 second'
                                          FROM tasks WHERE title = 'FORTY-NINE')
          WHERE title = 'RECUR'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = dump(&pool).await;

    // T, independent.
    assert_eq!(
        candidates(&pool, &t).await,
        [newest.clone(), old.clone(), r.clone(), nine.clone()]
    );
    // A subtask: its own parent is left out, as is itself.
    assert_eq!(
        candidates(&pool, &in_nine).await,
        [newest.clone(), t.clone(), old.clone(), r.clone()]
    );
    // Titles come back as stored.
    let list = parent_candidates(&pool, &t).await.unwrap();
    let titles: Vec<&str> = list.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["NEWEST", "OLD", "RECUR", "FORTY-NINE"]);
    assert_eq!(dump(&pool).await, before);
}

/// TK010: a task with subtasks gets `subtask_depth`, a recurring task
/// `subtask_recur`, a malformed, numeric, unknown or deleted handle `task_gone`;
/// nothing written.
#[sqlx::test]
async fn candidates_refusals(pool: PgPool) {
    let (pid, p) = add(&pool, "P", None, None).await;
    sub(&pool, pid, "S", 1).await;
    let (_, r) = recurring(&pool, "R", "2026-11-09").await;
    let (xid, _) = add(&pool, "X", None, None).await;
    let (_, gone) = add(&pool, "gone", None, None).await;
    delete_task(&pool, &gone).await.unwrap();
    let before = dump(&pool).await;
    assert_eq!(code(&parent_candidates(&pool, &p).await), "subtask_depth");
    assert_eq!(code(&parent_candidates(&pool, &r).await), "subtask_recur");
    let db_id = xid.to_string();
    for h in [UNKNOWN, "1", "abc", "", db_id.as_str(), gone.as_str()] {
        assert_eq!(
            code(&parent_candidates(&pool, h).await),
            "task_gone",
            "{h:?}"
        );
    }
    assert_eq!(dump(&pool).await, before);
}

/// TK010: after a move, every list (All, and a view showing only the subtask)
/// lists the task once: under the parent when both are shown, else with the
/// "in:" parent.
#[sqlx::test]
async fn moved_task_is_listed_once(pool: PgPool) {
    let (_, p) = add(&pool, "PARENT", None, None).await;
    let (_, a) = add(&pool, "MOVED", Some("2026-11-08"), None).await;
    set_parent(&pool, &a, &p).await.unwrap();
    let (rows, _) = at_now(&pool, View::All).await;
    assert_unique(&rows);
    assert_eq!(flat(&rows), [p.clone(), a.clone()]);
    let (rows, _) = at_now(&pool, View::Today).await;
    assert_unique(&rows);
    let row = top(&rows, &a);
    assert_eq!(row.parent.as_ref().map(|r| r.id.as_str()), Some(p.as_str()));
}
