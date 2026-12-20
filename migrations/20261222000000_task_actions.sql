-- Actions on tasks (TK012; design/actions.md): what happens when a trigger fires, in
-- order. `text` is a title with `#tag` words, `days` the due date counted from the day
-- the trigger fires (NULL: none). New triggers and kinds extend the checks.
CREATE TABLE task_actions (
    task_id  BIGINT NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    trigger  TEXT   NOT NULL CONSTRAINT task_actions_trigger CHECK (trigger IN ('completed')),
    position INT    NOT NULL CHECK (position BETWEEN 0 AND 9),
    kind     TEXT   NOT NULL CONSTRAINT task_actions_kind CHECK (kind IN ('create_task')),
    text     TEXT   NOT NULL CHECK (char_length(text) BETWEEN 1 AND 200),
    days     INT    CHECK (days BETWEEN 0 AND 365),
    PRIMARY KEY (task_id, trigger, position)
);

-- The tasks that the latest check of `checked_task_id` created, and how each looked
-- then, so unchecking can remove those nobody has changed.
CREATE TABLE action_created_tasks (
    task_id         BIGINT PRIMARY KEY REFERENCES tasks (id) ON DELETE CASCADE,
    checked_task_id BIGINT NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    as_created      TEXT   NOT NULL
);
CREATE INDEX action_created_tasks_checked_idx ON action_created_tasks (checked_task_id);
