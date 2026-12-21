# Actions

TK012, TK013 and TK014 are built; the timer, `change_title` and `notify` are described
in [timer.md](timer.md). The
answers under "Decisions" are the owner's; "Details" was chosen by the team.

An action is something Bocka does by itself with a task when something happens.
A **trigger** says when, an **action** says what.

## Triggers

| Trigger | Fires when |
|---|---|
| `completed` | the task is checked |
| `timer_ended` | the task's timer runs out (TK013) |

## Actions

| Action | Settings | Does |
|---|---|---|
| `create_task` | title, due in N days or none | creates a new task |
| `change_title` | new title | changes the title of the task |
| `notify` | none | notifies all devices with notifications on |

## Rules

- A task has a list of actions per trigger. They run in the order shown.
- Any action can be used with any trigger.
- Actions run on the server, so they work when no device is open.
- A trigger's changes are saved together or not at all. Notifications are sent
  after that, so a failed one undoes nothing.
- Each firing runs its actions once, also after a restart.
- An action never fires another trigger, so there are no loops.
- Actions follow the same rules and limits as the owner doing it by hand.
- Settings are checked when saved and again when the action runs.

## Adding more later

A new trigger or action is a new type with its own settings and checks.
Existing ones don't change. An unknown type is refused, also in a backup.

## Decisions

- **Unchecking** a task removes the tasks its actions created, if nobody has changed
  or checked them.
- A changed title goes back for the next occurrence of a repeating task (TK014).
- A created task gets the same tags as the task.
- A created task has no actions of its own in the first version.

## Details

**Settings.** At most 10 actions per trigger. `create_task` has a title with the rules
of a template text ([templates.md](templates.md): 1–200 characters, `#word` becomes a
tag) and a number of days, 0–365 from the day the task is checked (owner's zone);
empty is no due date.

**The created task** gets the tags of its own text first and then the task's tags, at
most 10 in all, so a full list of tags never stops a check. It gets the task's phases
in its events (so it lands in the same section), but no start date, reminder, repeat
rule, description or parent.

**When it fires**
- Only when the check changes something: not for a task that is checked already, nor
  for a repeating task whose shown date is old.
- A repeating task fires at every check, and also when its rule ends with it.
- Subtasks completed with "Are all subtasks done?" fire their own actions.
- The limits on tasks and tags apply (`task_limit`, `task_total`, `tag_limit`,
  `tag_rate`). Then the check itself is refused with that message and nothing is saved.
  The rate of new tasks per minute doesn't apply, as with event templates.

**Undoing.** `action_created_tasks` remembers for the latest check which tasks it
created and what they looked like. Unchecking deletes those that still look the same
and have no subtasks; the others stay. For a repeating task this works as long as the
check itself can be undone (the same day). Subtasks of a repeating task are active
again after the check, so what they created is undone with the parent. The list is not
in a backup or in the undo of a deletion: after those, created tasks stay.

**Editing.** The detail dialog has a section "When checked" with the actions in order,
buttons to move and remove them and "Add action". It saves by itself
(conventions.md "Dialogs and auto-save"); a line without a title is not saved. Renaming a tag changes its word in the titles, too
([tags.md](tags.md)).
`save_task_actions(task, trigger, actions)` replaces the whole list. One action per
line: `type<TAB>days<TAB>text`. Wrong type, trigger or shape is `action_invalid`,
the days `action_days`, a tag in a new title `action_tag`, the 11th action `action_limit`.

**Not copied:** "Save as template" leaves the actions out for now.

**Storage**
- `task_actions(task_id, trigger, position, kind, text, days)`, deleted with the task.
- `action_created_tasks(task_id pk, checked_task_id, as_created)`, deleted with either.

**Backup** (version 1, optional field): `"actions": [{"trigger": "completed", "type":
"create_task", "text": "Put the clothes away", "days": 1}]` on a task, in order, left
out when empty. Same rules as in the dialog; an unknown type or trigger is
`action_invalid`.
