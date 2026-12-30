//! Tests for connecting a task as a subtask (TK010, `design/subtasks.md`
//! "Connecting by dragging"): connecting, the candidates for a parent and the
//! nested lists afterwards. HTTP
//! checks (Origin, session, status codes, JSON, server-rendered drag handles) are
//! in `http/connect.rs`. Expected values are the validation checks and abuse cases
//! of `user-stories/TK010-Connect-Subtask.md`.

use super::{
    UNKNOWN, add,
    app::{delete_task, parent_candidates, set_parent},
    bounded, complete_at,
    subtasks::{
        assert_unique, at_now, code, dump, flat, join, parent_id_of, recurring, seed_subs, sub,
        sub_titles, top, two_level_links,
    },
};
use crate::auth::tests::data::{edit_task, tasks, time};
use crate::clock::MINUTE;
use crate::{storage::file::Storage, tasks::views::View};

/// The number of subtasks of the task with internal id `parent`.
async fn subtask_count(storage: &Storage, parent: &str) -> usize {
    let mut all = tasks(storage).await;
    all.retain(|(_, task)| task.parent.as_deref() == Some(parent));
    all.len()
}

/// The handles a candidate list names, in order.
async fn candidates(storage: &Storage, task: &str) -> Vec<String> {
    parent_candidates(storage, task)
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
#[tokio::test]
async fn make_subtask_independent_and_undo() {
    let storage = Storage::in_memory();
    let b = add(&storage, "B-PARENT", None, None).await;
    let a = add(&storage, "A-MOVED", None, None).await;
    assert_eq!(set_parent(&storage, &a, &b).await.unwrap(), None);
    assert_eq!(parent_id_of(&storage, &a).await.as_ref(), Some(&b));
    let (rows, _) = at_now(&storage, View::All).await;
    assert_unique(&rows);
    assert!(rows.iter().all(|r| r.id != a), "A still at the top level");
    assert_eq!(sub_titles(top(&rows, &b)), ["A-MOVED"]);
    assert_eq!(top(&rows, &b).subtasks_total, 1);

    // Make independent: the previous parent comes back for Undo.
    let prev = set_parent(&storage, &a, "").await.unwrap();
    assert_eq!(prev.as_deref(), Some(b.as_str()));
    assert_eq!(parent_id_of(&storage, &a).await, None);
    let (rows, _) = at_now(&storage, View::All).await;
    assert!(top(&rows, &b).subtasks.is_empty());
    top(&rows, &a);

    // Undo of "make independent": back under B; it had no parent before.
    assert_eq!(
        set_parent(&storage, &a, &prev.unwrap()).await.unwrap(),
        None
    );
    assert_eq!(parent_id_of(&storage, &a).await.as_ref(), Some(&b));

    // Undo of "make subtask" (previous parent None, sent as ""): independent.
    let prev = set_parent(&storage, &a, "").await.unwrap();
    assert_eq!(prev.as_deref(), Some(b.as_str()));
    assert_eq!(set_parent(&storage, &a, "").await.unwrap(), None);
    assert_eq!(parent_id_of(&storage, &a).await, None);
    assert_eq!(two_level_links(&storage).await, 0);
}

/// TK010: moving a subtask onto another task moves it (returns the old parent);
/// Undo with that handle moves it back; the lists follow.
#[tokio::test]
async fn moving_a_subtask_to_another_parent() {
    let storage = Storage::in_memory();
    let p1 = add(&storage, "P-ONE", None, None).await;
    let p2 = add(&storage, "P-TWO", None, None).await;
    let s = sub(&storage, &p1, "S-CHILD", 1).await;
    let prev = set_parent(&storage, &s, &p2).await.unwrap();
    assert_eq!(prev.as_deref(), Some(p1.as_str()));
    assert_eq!(parent_id_of(&storage, &s).await.as_ref(), Some(&p2));
    let (rows, _) = at_now(&storage, View::All).await;
    assert_unique(&rows);
    assert!(top(&rows, &p1).subtasks.is_empty());
    assert_eq!(sub_titles(top(&rows, &p2)), ["S-CHILD"]);
    // Undo.
    let prev = set_parent(&storage, &s, &prev.unwrap()).await.unwrap();
    assert_eq!(prev.as_deref(), Some(p2.as_str()));
    assert_eq!(parent_id_of(&storage, &s).await.as_ref(), Some(&p1));
    assert_eq!(subtask_count(&storage, &p2).await, 0);
}

/// TK010-A1, A5: self is `subtask_self`; a parent onto a task and a task onto a
/// subtask are `subtask_depth`; a recurring task is `subtask_recur`; a parent with
/// 50 is `subtask_limit` (completed subtasks count). Each writes nothing. The
/// order of the rules holds when several apply.
#[tokio::test]
async fn rule_violations_write_nothing() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let s = sub(&storage, &p, "S", 1).await;
    let x = add(&storage, "X", None, None).await;
    let r = recurring(&storage, "R", "2026-11-09").await;
    let full = add(&storage, "FULL", None, None).await;
    seed_subs(&storage, &full, 49, "f").await;
    let done = sub(&storage, &full, "done", 100).await;
    complete_at(&storage, &done, "2026-11-01 10:00+00").await;
    let before = dump(&storage).await;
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
        let got = code(&set_parent(&storage, task, parent).await);
        assert_eq!(got, want, "{task} -> {parent}");
    }
    assert_eq!(dump(&storage).await, before);
    assert_eq!(two_level_links(&storage).await, 0);
}

/// TK010-A5: at the limit, a subtask "moved" onto its own parent of 50 is allowed
/// and changes nothing (it is not counted twice); a subtask of another full
/// parent is refused there; a parent with 49 takes one more (50) and then
/// refuses.
#[tokio::test]
async fn moves_at_the_subtask_limit() {
    let storage = Storage::in_memory();
    let a = add(&storage, "FULL-A", None, None).await;
    seed_subs(&storage, &a, 49, "a").await;
    let sa = sub(&storage, &a, "SA", 100).await;
    let b = add(&storage, "FULL-B", None, None).await;
    seed_subs(&storage, &b, 49, "b").await;
    let sb = sub(&storage, &b, "SB", 100).await;
    let c = add(&storage, "FORTY-NINE", None, None).await;
    seed_subs(&storage, &c, 49, "c").await;

    let before = dump(&storage).await;
    let prev = set_parent(&storage, &sa, &a).await.unwrap();
    assert_eq!(prev.as_deref(), Some(a.as_str()));
    assert_eq!(dump(&storage).await, before, "same parent changes nothing");
    assert_eq!(subtask_count(&storage, &a).await, 50);

    assert_eq!(code(&set_parent(&storage, &sb, &a).await), "subtask_limit");
    assert_eq!(dump(&storage).await, before);

    // A move from a full parent to one with 49: both end at 49 and 50.
    let prev = set_parent(&storage, &sb, &c).await.unwrap();
    assert_eq!(prev.as_deref(), Some(b.as_str()));
    assert_eq!(subtask_count(&storage, &b).await, 49);
    assert_eq!(subtask_count(&storage, &c).await, 50);
    let before = dump(&storage).await;
    assert_eq!(code(&set_parent(&storage, &sa, &c).await), "subtask_limit");
    assert_eq!(dump(&storage).await, before);
}

/// TK010-A3: malformed, numeric, unknown, deleted, empty (task field) and other
/// non-UUID handles in either field are `task_gone`, all alike; nothing written.
/// Only exactly `""` as parent means "independent": a blank is `task_gone`.
#[tokio::test]
async fn bad_handles_in_either_field_are_task_gone() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let s = sub(&storage, &p, "S", 1).await;
    let x = add(&storage, "X", None, None).await;
    let gone = add(&storage, "gone", None, None).await;
    delete_task(&storage, &gone).await.unwrap();
    let before = dump(&storage).await;
    let braced = format!("{{{x}}}");
    let spaced = format!(" {x}");
    let bad = [
        UNKNOWN,
        "1",
        "0",
        "-1",
        "abc",
        gone.as_str(),
        braced.as_str(),
        spaced.as_str(),
        "'; DROP TABLE tasks;--",
    ];
    for h in bad {
        assert_eq!(
            code(&set_parent(&storage, h, &p).await),
            "task_gone",
            "task {h:?}"
        );
        assert_eq!(
            code(&set_parent(&storage, h, "").await),
            "task_gone",
            "task {h:?} ''"
        );
        assert_eq!(
            code(&set_parent(&storage, &x, h).await),
            "task_gone",
            "parent {h:?}"
        );
        assert_eq!(
            code(&set_parent(&storage, &s, h).await),
            "task_gone",
            "parent {h:?}"
        );
        assert_eq!(
            code(&set_parent(&storage, h, h).await),
            "task_gone",
            "both {h:?}"
        );
    }
    for blank in [" ", "\t", "null"] {
        assert_eq!(
            code(&set_parent(&storage, &s, blank).await),
            "task_gone",
            "{blank:?}"
        );
    }
    assert_eq!(code(&set_parent(&storage, "", &p).await), "task_gone");
    assert_eq!(code(&set_parent(&storage, "", "").await), "task_gone");
    assert_eq!(dump(&storage).await, before);
}

/// TK010-A4: an Undo after the previous parent was deleted is `task_gone` and
/// writes nothing.
#[tokio::test]
async fn undo_onto_a_deleted_parent_is_task_gone() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    let s = sub(&storage, &p, "S", 1).await;
    let prev = set_parent(&storage, &s, "").await.unwrap().unwrap();
    assert_eq!(prev, p);
    delete_task(&storage, &p).await.unwrap();
    let before = dump(&storage).await;
    assert_eq!(code(&set_parent(&storage, &s, &prev).await), "task_gone");
    assert_eq!(dump(&storage).await, before);
}

/// TK010-A1: in parallel `(A, B)` and `(B, A)`: one wins, the other is
/// `subtask_depth`, never a server error; one level remains. Repeated rounds.
#[tokio::test]
async fn parallel_cross_moves_leave_one_level() {
    let storage = Storage::in_memory();
    for round in 0..8 {
        let a = add(&storage, &format!("A{round}"), None, None).await;
        let b = add(&storage, &format!("B{round}"), None, None).await;
        let calls: Vec<_> = [(a.clone(), b.clone()), (b.clone(), a.clone())]
            .into_iter()
            .map(|(task, parent)| {
                let storage = storage.clone();
                tokio::spawn(async move { code(&set_parent(&storage, &task, &parent).await) })
            })
            .collect();
        let mut results = bounded(join(calls)).await;
        results.sort();
        assert_eq!(results, ["ok", "subtask_depth"], "round {round}");
        let linked = [
            parent_id_of(&storage, &a).await,
            parent_id_of(&storage, &b).await,
        ];
        assert_eq!(
            linked.iter().filter(|p| p.is_some()).count(),
            1,
            "round {round}"
        );
        assert_eq!(two_level_links(&storage).await, 0, "round {round}");
    }
}

/// TK010-A1: a chain in parallel (`(A, B)`, `(B, C)`, `(C, A)`): at most two
/// succeed, the rest are `subtask_depth`; never a server error, one level.
#[tokio::test]
async fn parallel_chain_moves_leave_one_level() {
    let storage = Storage::in_memory();
    for round in 0..5 {
        let mut h = Vec::new();
        for n in ["A", "B", "C"] {
            h.push(add(&storage, &format!("{n}{round}"), None, None).await);
        }
        let pairs = [(0, 1), (1, 2), (2, 0)];
        let calls: Vec<_> = pairs
            .iter()
            .map(|&(t, p)| {
                let (storage, task, parent) = (storage.clone(), h[t].clone(), h[p].clone());
                tokio::spawn(async move { code(&set_parent(&storage, &task, &parent).await) })
            })
            .collect();
        let results = bounded(join(calls)).await;
        assert!(
            results.iter().all(|c| c == "ok" || c == "subtask_depth"),
            "{results:?}"
        );
        assert!(results.iter().any(|c| c == "ok"), "{results:?}");
        assert_eq!(two_level_links(&storage).await, 0, "round {round}");
    }
}

/// TK010-A5: 10 parallel moves onto a parent with 49 subtasks: exactly one
/// succeeds, the others are `subtask_limit`, never a server error; 50 in the end.
#[tokio::test]
async fn parallel_moves_onto_forty_nine_end_at_fifty() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    seed_subs(&storage, &p, 49, "s").await;
    let mut movers = Vec::new();
    for i in 0..10 {
        movers.push(add(&storage, &format!("m{i}"), None, None).await);
    }
    let calls: Vec<_> = movers
        .into_iter()
        .map(|task| {
            let (storage, p) = (storage.clone(), p.clone());
            tokio::spawn(async move { code(&set_parent(&storage, &task, &p).await) })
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
    assert_eq!(subtask_count(&storage, &p).await, 50);
}

/// TK010: the candidates are the active tasks that are not subtasks, not the task
/// itself, not its current parent and below 50 subtasks, newest first. Completed
/// tasks, subtasks, full parents (completed subtasks count) are left out; a parent
/// with 49 and a recurring task are offered. Read-only.
#[tokio::test]
async fn candidates_are_valid_parents_newest_first() {
    let storage = Storage::in_memory();
    // The recurring task goes through `create` (rate window), so it comes first.
    let r = recurring(&storage, "RECUR", "2026-11-09").await;
    let fid = add(&storage, "FULL", None, None).await;
    seed_subs(&storage, &fid, 49, "f").await;
    let done = sub(&storage, &fid, "f-done", 100).await;
    complete_at(&storage, &done, "2026-11-01 10:00+00").await;
    let nine = add(&storage, "FORTY-NINE", None, None).await;
    seed_subs(&storage, &nine, 48, "n").await;
    let in_nine = sub(&storage, &nine, "IN-NINE", 100).await;
    let cid = add(&storage, "DONE", None, None).await;
    complete_at(&storage, &cid, "2026-11-01 10:00+00").await;
    let old = add(&storage, "OLD", None, None).await;
    let t = add(&storage, "T", None, None).await;
    let newest = add(&storage, "NEWEST", None, None).await;
    // Creation order, whatever clock each helper used: RECUR just after FORTY-NINE.
    for (k, id) in [&fid, &nine, &r, &cid, &old, &t, &newest]
        .into_iter()
        .enumerate()
    {
        let at = time("2026-01-01 00:00Z") + k as i64 * MINUTE;
        edit_task(&storage, id, move |task| task.created_at = at).await;
    }
    let before = dump(&storage).await;

    // T, independent.
    assert_eq!(
        candidates(&storage, &t).await,
        [newest.clone(), old.clone(), r.clone(), nine.clone()]
    );
    // A subtask: its own parent is left out, as is itself.
    assert_eq!(
        candidates(&storage, &in_nine).await,
        [newest.clone(), t.clone(), old.clone(), r.clone()]
    );
    // Titles come back as stored.
    let list = parent_candidates(&storage, &t).await.unwrap();
    let titles: Vec<&str> = list.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["NEWEST", "OLD", "RECUR", "FORTY-NINE"]);
    assert_eq!(dump(&storage).await, before);
}

/// TK010: a task with subtasks gets `subtask_depth`, a recurring task
/// `subtask_recur`, a malformed, numeric, unknown or deleted handle `task_gone`;
/// nothing written.
#[tokio::test]
async fn candidates_refusals() {
    let storage = Storage::in_memory();
    let p = add(&storage, "P", None, None).await;
    sub(&storage, &p, "S", 1).await;
    let r = recurring(&storage, "R", "2026-11-09").await;
    add(&storage, "X", None, None).await;
    let gone = add(&storage, "gone", None, None).await;
    delete_task(&storage, &gone).await.unwrap();
    let before = dump(&storage).await;
    assert_eq!(
        code(&parent_candidates(&storage, &p).await),
        "subtask_depth"
    );
    assert_eq!(
        code(&parent_candidates(&storage, &r).await),
        "subtask_recur"
    );
    for h in [UNKNOWN, "1", "abc", "", gone.as_str()] {
        assert_eq!(
            code(&parent_candidates(&storage, h).await),
            "task_gone",
            "{h:?}"
        );
    }
    assert_eq!(dump(&storage).await, before);
}

/// TK010: after a move, every list (All, and a view showing only the subtask)
/// lists the task once: under the parent when both are shown, else with the
/// "in:" parent.
#[tokio::test]
async fn moved_task_is_listed_once() {
    let storage = Storage::in_memory();
    let p = add(&storage, "PARENT", None, None).await;
    let a = add(&storage, "MOVED", Some("2026-11-08"), None).await;
    set_parent(&storage, &a, &p).await.unwrap();
    let (rows, _) = at_now(&storage, View::All).await;
    assert_unique(&rows);
    assert_eq!(flat(&rows), [p.clone(), a.clone()]);
    let (rows, _) = at_now(&storage, View::Today).await;
    assert_unique(&rows);
    let row = top(&rows, &a);
    assert_eq!(row.parent.as_ref().map(|r| r.id.as_str()), Some(p.as_str()));
}
