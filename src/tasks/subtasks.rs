//! The rules of subtasks (TK009, `design/subtasks.md` "Model"): one level, not its
//! own parent, at most [`MAX_SUBTASKS`] per parent, no repeat rule on a subtask,
//! and no check of a parent with open subtasks without the owner's confirmation.
//!
//! Pure functions on facts the caller has read (in the instance-locked transaction)
//! or found in a backup file, so creating a subtask (TK009), restoring a backup and
//! connecting a task to another (TK010, `set_task_parent`) share one copy of each
//! rule. Also compiled for the browser.

/// Most subtasks one parent can have.
pub const MAX_SUBTASKS: usize = 50;

/// A broken subtask rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtaskError {
    /// The parent is itself a subtask, or the task that would become a subtask
    /// has subtasks of its own (one level only).
    Depth,
    /// The task would be its own parent.
    SelfParent,
    /// The parent already has [`MAX_SUBTASKS`] subtasks.
    Limit,
    /// A subtask would get a repeat rule, or a recurring task would become a
    /// subtask.
    Recur,
    /// The parent has open subtasks and the check was not confirmed.
    Open,
}

impl SubtaskError {
    /// The error code (`?error=` and dialog errors; texts in `messages`).
    pub fn code(self) -> &'static str {
        match self {
            Self::Depth => "subtask_depth",
            Self::SelfParent => "subtask_self",
            Self::Limit => "subtask_limit",
            Self::Recur => "subtask_recur",
            Self::Open => "subtask_open",
        }
    }
}

/// What is known about a proposed link "`child` becomes a subtask of `parent`".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkFacts {
    /// Child and parent are the same task.
    pub same_task: bool,
    /// The parent is itself a subtask.
    pub parent_is_subtask: bool,
    /// The child has subtasks of its own.
    pub child_has_subtasks: bool,
    /// The child has a repeat rule.
    pub child_recurring: bool,
    /// How many subtasks the parent has already, the child not counted.
    pub parent_subtasks: usize,
}

/// Checks a proposed link, in this order: `subtask_self`, `subtask_depth`,
/// `subtask_recur`, `subtask_limit`.
pub fn check_link(facts: &LinkFacts) -> Result<(), SubtaskError> {
    if facts.same_task {
        return Err(SubtaskError::SelfParent);
    }
    if facts.parent_is_subtask || facts.child_has_subtasks {
        return Err(SubtaskError::Depth);
    }
    if facts.child_recurring {
        return Err(SubtaskError::Recur);
    }
    if facts.parent_subtasks >= MAX_SUBTASKS {
        return Err(SubtaskError::Limit);
    }
    Ok(())
}

/// A repeat rule may be saved on a task only when it is not a subtask
/// (`subtask_recur`). No rule is always allowed.
pub fn check_rule(is_subtask: bool, has_rule: bool) -> Result<(), SubtaskError> {
    if is_subtask && has_rule {
        Err(SubtaskError::Recur)
    } else {
        Ok(())
    }
}

/// A task with `open` unchecked subtasks may be checked only with the owner's
/// confirmation (`complete_subtasks`); otherwise `subtask_open`.
pub fn check_completion(open: i64, complete_subtasks: bool) -> Result<(), SubtaskError> {
    if open > 0 && !complete_subtasks {
        Err(SubtaskError::Open)
    } else {
        Ok(())
    }
}
