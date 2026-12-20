-- Subtasks in templates (TK015; design/templates.md "Subtasks in templates").

-- The subtasks of a task template, in order: a text with `#tag` words.
CREATE TABLE task_template_subtasks (
    template_id BIGINT NOT NULL REFERENCES task_templates (id) ON DELETE CASCADE,
    position    INT    NOT NULL CHECK (position BETWEEN 0 AND 49),
    text        TEXT   NOT NULL CHECK (char_length(text) BETWEEN 1 AND 200),
    PRIMARY KEY (template_id, position)
);

-- A subtask line of an event template belongs to the nearest task line before it.
-- It has no days and no phase of its own, so the first line can't be one.
ALTER TABLE event_template_tasks
    ADD COLUMN subtask BOOLEAN NOT NULL DEFAULT false,
    ADD CONSTRAINT event_template_tasks_subtask
        CHECK (NOT subtask OR (position > 0 AND days_before IS NULL AND phase = 'before'));
