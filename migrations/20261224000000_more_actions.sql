-- The actions "Change the title" and "Notify my devices" (TK014; design/timer.md).
ALTER TABLE task_actions DROP CONSTRAINT task_actions_kind;
ALTER TABLE task_actions ADD CONSTRAINT task_actions_kind
    CHECK (kind IN ('create_task', 'change_title', 'notify'));
ALTER TABLE task_actions DROP CONSTRAINT task_actions_text_check;
ALTER TABLE task_actions ADD CONSTRAINT task_actions_text CHECK (
    CASE WHEN kind = 'notify' THEN text = '' ELSE char_length(text) BETWEEN 1 AND 200 END);
ALTER TABLE task_actions ADD CONSTRAINT task_actions_days_kind
    CHECK (kind = 'create_task' OR days IS NULL);

-- What an action's new title replaced. `original` comes back at the next occurrence of
-- a repeating task. The other columns undo the latest check: the title and original
-- before it, the title after it, and the task whose uncheck undoes it.
CREATE TABLE task_titles (
    task_id         BIGINT PRIMARY KEY REFERENCES tasks (id) ON DELETE CASCADE,
    original        TEXT,
    before_title    TEXT,
    before_original TEXT,
    after_title     TEXT,
    checked_with    BIGINT REFERENCES tasks (id) ON DELETE SET NULL
);
CREATE INDEX task_titles_checked_idx ON task_titles (checked_with);

-- Notifications of actions that wait to be sent: at most one per task.
CREATE TABLE action_notifications (
    task_id    BIGINT PRIMARY KEY REFERENCES tasks (id) ON DELETE CASCADE,
    title      TEXT NOT NULL,
    body       TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL
);
