//! Pure tests of the subtask rules (TK009, `design/subtasks.md` "Model",
//! `src/tasks/subtasks.rs`): rule order, the 50 limit, the completion question, error codes
//! and texts. The arrangement of the lists is in `subtasks.rs`.

use crate::tasks::{
    error::TaskError,
    messages::task_error_message,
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
