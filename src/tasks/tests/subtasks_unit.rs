//! Pure tests of the subtask rules (TK009, `design/subtasks.md` "Model",
//! `src/tasks/subtasks.rs`) and of the list arrangement
//! (`subtask_store::nest`, "Showing subtasks in lists"): rule order, the 50 limit,
//! the completion question, error codes and texts, one level, no row twice, the
//! cap counting subtasks.

use std::collections::HashMap;

use crate::tasks::{
    api::{TaskRef, TaskView},
    error::TaskError,
    messages::task_error_message,
    subtask_store::nest,
    subtasks::{LinkFacts, MAX_SUBTASKS, SubtaskError, check_completion, check_link, check_rule},
};

/// TK009-A3: the documented limit is 50 subtasks per parent.
#[test]
fn the_limit_is_fifty() {
    assert_eq!(MAX_SUBTASKS, 50);
}

/// TK009: a plain link passes; 49 existing subtasks pass, 50 is `subtask_limit`.
#[test]
fn link_limit_is_fifty_subtasks() {
    assert_eq!(check_link(&LinkFacts::default()), Ok(()));
    let at = |n| LinkFacts {
        parent_subtasks: n,
        ..LinkFacts::default()
    };
    assert_eq!(check_link(&at(49)), Ok(()));
    assert_eq!(check_link(&at(50)), Err(SubtaskError::Limit));
    assert_eq!(check_link(&at(usize::MAX)), Err(SubtaskError::Limit));
}

/// TK009-A1: self is `subtask_self`; a parent that is a subtask or a child with
/// subtasks is `subtask_depth`; a recurring child is `subtask_recur`; the order
/// is self, depth, recur, limit (each earlier rule wins over every later one).
#[test]
fn link_rules_and_their_order() {
    let all = LinkFacts {
        same_task: true,
        parent_is_subtask: true,
        child_has_subtasks: true,
        child_recurring: true,
        parent_subtasks: 50,
    };
    assert_eq!(check_link(&all), Err(SubtaskError::SelfParent));
    let no_self = LinkFacts {
        same_task: false,
        ..all
    };
    assert_eq!(check_link(&no_self), Err(SubtaskError::Depth));
    let only_child_deep = LinkFacts {
        parent_is_subtask: false,
        ..no_self
    };
    assert_eq!(check_link(&only_child_deep), Err(SubtaskError::Depth));
    let only_parent_deep = LinkFacts {
        child_has_subtasks: false,
        ..no_self
    };
    assert_eq!(check_link(&only_parent_deep), Err(SubtaskError::Depth));
    let no_depth = LinkFacts {
        parent_is_subtask: false,
        child_has_subtasks: false,
        ..no_self
    };
    assert_eq!(check_link(&no_depth), Err(SubtaskError::Recur));
    let no_recur = LinkFacts {
        child_recurring: false,
        ..no_depth
    };
    assert_eq!(check_link(&no_recur), Err(SubtaskError::Limit));
}

/// TK009: a rule on a subtask is `subtask_recur`; no rule is always allowed, and
/// a task that is not a subtask may have a rule.
#[test]
fn rule_on_a_subtask_is_refused() {
    assert_eq!(check_rule(true, true), Err(SubtaskError::Recur));
    assert_eq!(check_rule(true, false), Ok(()));
    assert_eq!(check_rule(false, true), Ok(()));
    assert_eq!(check_rule(false, false), Ok(()));
}

/// TK009-A2: open subtasks without the confirmation are `subtask_open`; with it,
/// or with none open, the check goes ahead.
#[test]
fn completion_needs_the_confirmation_only_with_open_subtasks() {
    assert_eq!(check_completion(1, false), Err(SubtaskError::Open));
    assert_eq!(check_completion(50, false), Err(SubtaskError::Open));
    assert_eq!(check_completion(1, true), Ok(()));
    assert_eq!(check_completion(0, false), Ok(()));
    assert_eq!(check_completion(0, true), Ok(()));
}

/// TK009: the documented codes, each with its own text (not the fallback), and
/// the codes travel through `TaskError`.
#[test]
fn codes_and_messages() {
    let fallback = task_error_message("no-such-code");
    for (e, code) in [
        (SubtaskError::Depth, "subtask_depth"),
        (SubtaskError::SelfParent, "subtask_self"),
        (SubtaskError::Limit, "subtask_limit"),
        (SubtaskError::Recur, "subtask_recur"),
        (SubtaskError::Open, "subtask_open"),
    ] {
        assert_eq!(e.code(), code);
        assert_eq!(TaskError::from(e).code(), code);
        let text = task_error_message(code);
        assert_ne!(text, fallback, "{code}");
        assert!(!text.contains('<'), "{code}");
    }
}

/// A bare row with this handle and title.
fn row(id: &str) -> TaskView {
    TaskView {
        id: id.to_owned(),
        title: format!("T-{id}"),
        due_date: None,
        start_date: None,
        remind_at: None,
        tags: Vec::new(),
        recurrence: None,
        phase: None,
        parent: None,
        subtasks: Vec::new(),
        subtasks_done: 0,
        subtasks_total: 0,
    }
}

/// A parent reference.
fn parent(id: &str) -> TaskRef {
    TaskRef {
        id: id.to_owned(),
        title: format!("T-{id}"),
    }
}

/// Every handle of the arranged list, rows and subtasks, in order.
fn flat(rows: &[TaskView]) -> Vec<String> {
    rows.iter()
        .flat_map(|r| std::iter::once(r.id.clone()).chain(r.subtasks.iter().map(|s| s.id.clone())))
        .collect()
}

/// TK009: a subtask whose parent is a row goes under the parent (not at the top
/// level), also when the subtask is a row of its own before its parent; a
/// subtask whose parent is not a row keeps its place with the "in:" parent; the
/// parent gets its counts; nothing is listed twice; one level only.
#[test]
fn nest_places_each_task_once() {
    // View rows: s1 (subtask of p, also matching), p, s9 (subtask of q, q not shown).
    let rows = vec![row("s1"), row("p"), row("s9")];
    let children = vec![("p".to_owned(), row("s1")), ("p".to_owned(), row("s2"))];
    let parents = HashMap::from([
        ("s1".to_owned(), parent("p")),
        ("s2".to_owned(), parent("p")),
        ("s9".to_owned(), parent("q")),
    ]);
    let counts = HashMap::from([("p".to_owned(), (1, 3))]);
    let out = nest(rows, children, &parents, &counts, 500);
    assert_eq!(flat(&out), ["p", "s1", "s2", "s9"]);
    assert_eq!(out.len(), 2);
    let p = &out[0];
    assert_eq!((p.subtasks_done, p.subtasks_total), (1, 3));
    assert_eq!(p.parent, None);
    assert!(
        p.subtasks
            .iter()
            .all(|s| s.subtasks.is_empty() && s.parent.is_none())
    );
    assert_eq!(out[1].parent, Some(parent("q")));
    assert!(out[1].subtasks.is_empty());
    // Duplicate rows and duplicate children are dropped.
    let rows = vec![row("p"), row("p"), row("x")];
    let children = vec![("p".to_owned(), row("s1")), ("p".to_owned(), row("s1"))];
    let out = nest(rows, children, &parents, &counts, 500);
    assert_eq!(flat(&out), ["p", "s1", "x"]);
}

/// TK009-A3: the cap counts every row shown, subtasks included, in the order
/// shown: 3 parents with 2 subtasks each and cap 5 give p1, its 2, p2, 1 of its.
#[test]
fn nest_cap_counts_subtasks() {
    let rows = vec![row("p1"), row("p2"), row("p3")];
    let mut children = Vec::new();
    for p in ["p1", "p2", "p3"] {
        for i in 1..=2 {
            children.push((p.to_owned(), row(&format!("{p}s{i}"))));
        }
    }
    let out = nest(rows, children, &HashMap::new(), &HashMap::new(), 5);
    assert_eq!(flat(&out), ["p1", "p1s1", "p1s2", "p2", "p2s1"]);
    let out = nest(
        vec![row("a"), row("b")],
        Vec::new(),
        &HashMap::new(),
        &HashMap::new(),
        0,
    );
    assert!(out.is_empty());
}
