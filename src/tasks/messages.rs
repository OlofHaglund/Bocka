//! User-facing error texts for the home page, keyed by the `?error=` code.
//!
//! Task, tag and view codes get their own text; every other code (`origin`, `server`, unknown
//! input) falls back to [`crate::auth::messages::error_message`], so request
//! data is never echoed.

use crate::auth::messages::{error_message, notice_message};

/// Returns the message for an error `code` from creating, editing or checking a
/// task, a tag or a view.
pub fn task_error_message(code: &str) -> &'static str {
    match code {
        "title_empty" => "Enter a title for the task.",
        "title_long" => "The title must be at most 200 characters.",
        "title_chars" => "The title must be one line without control or invisible characters.",
        "date_invalid" => "Enter the dates as a calendar day, like 2026-11-08.",
        "date_range" => "Dates must be between 2000-01-01 and 2100-12-31.",
        "date_order" => "The start date must not be after the due date.",
        "recur_invalid" => "Choose a valid repeat setting.",
        "recur_needs_due" => {
            "A repeating task needs a due date. Remove the repeat to clear the due date."
        }
        "remind_invalid" => "Choose a reminder time with the hour and a minute in steps of 5.",
        "remind_needs_due" => {
            "A reminder needs a due date. Remove the reminder to clear the due date."
        }
        "push_endpoint" => "This browser's notification address is not accepted.",
        "push_keys" => "This browser's notification keys are not valid.",
        "task_limit" => "You have reached the limit of 500 active tasks.",
        "task_total" => "You have reached the limit of 2000 tasks.",
        "task_gone" => "That task could not be found.",
        "undo_gone" => "That task can no longer be restored.",
        "sync_restored" => "It was made before a backup was restored.",
        "sync_unreadable" => "It could not be read.",
        "view_gone" => "That view could not be found.",
        "task_rate" => "Too many tasks created. Wait a minute and try again.",
        "unauthenticated" => "Your session has ended. Log in again.",
        "description_long" => "The description must be at most 2000 characters.",
        "description_chars" => "The description must not contain control or invisible characters.",
        "tag_long" => "A tag name must be at most 30 characters per level and 60 in all.",
        "tag_depth" => "A tag can have at most 3 levels, like #a/b/c.",
        "tag_name" => "A tag name has letters, digits, _ and - only, with / between levels.",
        "tag_count" => "A task can have at most 10 tags.",
        "tag_limit" => "You have reached the limit of 100 tags.",
        "tag_rate" => "Too many new tags. Wait a minute and try again.",
        "tag_gone" => "That tag could not be found.",
        "tag_taken" => "You already have a tag with that name.",
        "tag_template" => {
            "A template or action that uses the tag would be longer than 200 characters with the new name."
        }
        "tag_confirm" => "What uses the tag has changed. Check the list and confirm again.",
        "view_name_empty" => "Enter a name for the view.",
        "view_name_long" => "The view name must be at most 50 characters.",
        "view_name_chars" => "The view name must not contain control or invisible characters.",
        "view_name_taken" => {
            "You already have a view or event with that name. Old events that are hidden are listed in the settings."
        }
        "view_empty" => "Choose at least one condition: a tag, a date or a date window.",
        "view_mode" => "Choose Match all or Match any.",
        "view_window" => "Choose due date or start date and a number of days from 1 to 365.",
        "view_tags" => "A view can have at most 10 tags.",
        "view_limit" => "You have reached the limit of 20 views.",
        "view_rate" => "Too many new views or events. Wait a minute and try again.",
        "event_limit" => {
            "You have reached the limit of 100 events. You can remove old events in the settings."
        }
        "event_tags" => "Choose at least one tag for the event.",
        "event_gone" => "That event could not be found.",
        "event_not_member" => {
            "That task is not part of the event. Add one of the event's tags first."
        }
        "event_phase" => "Choose Before, On the start day, During or After.",
        "subtask_depth" => {
            "A subtask cannot have subtasks of its own, and a task with subtasks cannot become a subtask."
        }
        "timer_invalid" => "Set the timer to between 1 minute and 24 hours.",
        "timer_checked" => "The task is checked. Uncheck it to start its timer.",
        "action_invalid" => "That action is not known. Reload the page and try again.",
        "action_days" => "Enter the number of days as a whole number from 0 to 365.",
        "keep_invalid" => "Choose one month or never.",
        "action_tag" => "A new title can't have tags. Leave out the words with #.",
        "action_limit" => "A task can have at most 10 actions.",
        "subtask_self" => "A task cannot be its own subtask.",
        "subtask_limit" => "A task can have at most 50 subtasks.",
        "subtask_recur" => "A subtask cannot repeat, and a repeating task cannot become a subtask.",
        "subtask_open" => {
            "This task has open subtasks. Check it again and choose to complete all subtasks."
        }
        "delay_date" => "Choose a day after today and after the current due date.",
        "delay_done" => "That task is already checked.",
        "template_gone" => "That template could not be found.",
        "template_offset" => {
            "Enter the number of days as a whole number from 0 to 365 (During: less than the length; On the start day: 0 or empty)."
        }
        "template_length" => "The length must be from 1 to 366 days, or empty if it differs.",
        "template_name_taken" => "You already have an event template with that name.",
        "template_tasks" => "An event template can have at most 50 tasks.",
        "template_text_long" => {
            "The task's title with its tags is longer than 200 characters. Shorten it first."
        }
        "template_limit" => {
            "You have reached the limit of 100 task templates or 20 event templates."
        }
        "template_subtask" => "A subtask must come after a task and has no days of its own.",
        "template_subtasks" => "A task can have at most 50 subtasks.",
        "template_rate" => "Too many new templates. Wait a minute and try again.",
        "backup_json" => "The file is not a readable backup (it must be a JSON file).",
        "backup_format" => "The file is not a Bocka backup.",
        "backup_version" => "The file comes from a newer version of the app, or has no version.",
        "backup_ids" => "The backup has a missing, malformed or repeated id.",
        "backup_refs" => "The backup refers to a tag or task that is not in the file.",
        "backup_values" => "The backup has a value of the wrong type or an unknown word.",
        "backup_large" => "The file is larger than 8 MiB.",
        _ => error_message(code),
    }
}

/// Returns the confirmation text for a `?notice=` code on the home page: a task
/// created from a template (TK008), else the codes of
/// [`crate::auth::messages::notice_message`]; `None` for unknown codes.
pub fn task_notice_message(code: &str) -> Option<&'static str> {
    match code {
        "from_template" => Some("Created from template."),
        _ => notice_message(code),
    }
}
