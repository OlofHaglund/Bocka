-- Templates (TK008, EV002; design/templates.md). The CHECKs repeat the application's
-- rules as a second layer. `public_id` is the handle the browser uses.

-- A task template: the title as typed with `#tag` words (tags are stored as words,
-- not references), the description, the due and start dates as days after the day
-- of use (0 to 365, start not after due), the reminder time (needs a due offset).
CREATE TABLE task_templates (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    public_id    UUID        NOT NULL DEFAULT gen_random_uuid(),
    text         TEXT        NOT NULL CHECK (char_length(text) BETWEEN 1 AND 200),
    description  TEXT        CHECK (char_length(description) BETWEEN 1 AND 2000),
    due_offset   INT         CHECK (due_offset BETWEEN 0 AND 365),
    start_offset INT         CHECK (start_offset BETWEEN 0 AND 365),
    remind_at    TIME,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT task_templates_public_id_key UNIQUE (public_id),
    CONSTRAINT task_templates_offset_order
        CHECK (start_offset IS NULL OR due_offset IS NULL OR start_offset <= due_offset),
    CONSTRAINT task_templates_remind_at_step
        CHECK (remind_at IS NULL
               OR (EXTRACT(MINUTE FROM remind_at)::int % 5 = 0
                   AND EXTRACT(SECOND FROM remind_at) = 0)),
    CONSTRAINT task_templates_remind_needs_due
        CHECK (remind_at IS NULL OR due_offset IS NOT NULL)
);
CREATE INDEX task_templates_created_idx ON task_templates (created_at);

-- The repeat rule of a task template: the rule columns of `task_recurrence`
-- (with the same parameter CHECK) without the anchor and the undo history. A rule
-- needs a due offset; the application checks that.
CREATE TABLE task_template_recurrence (
    template_id BIGINT PRIMARY KEY REFERENCES task_templates (id) ON DELETE CASCADE,
    kind        TEXT   NOT NULL,
    n           INT,
    unit        TEXT,
    weekday     TEXT,
    month       INT,
    day         INT,
    CONSTRAINT task_template_recurrence_kind_parameters CHECK (
        (kind = 'weekly'
            AND weekday IS NOT NULL AND weekday <> '' AND weekday ~ '^1?2?3?4?5?6?7?$'
            AND n IS NULL AND unit IS NULL AND month IS NULL AND day IS NULL)
        OR (kind = 'monthly_day'
            AND day BETWEEN 1 AND 31
            AND n IS NULL AND unit IS NULL AND weekday IS NULL AND month IS NULL)
        OR (kind IN ('monthly_first', 'monthly_last')
            AND n IS NULL AND unit IS NULL AND weekday IS NULL
            AND month IS NULL AND day IS NULL)
        OR (kind = 'yearly'
            AND month BETWEEN 1 AND 12
            AND day BETWEEN 1 AND CASE WHEN month = 2 THEN 29
                                       WHEN month IN (4, 6, 9, 11) THEN 30
                                       ELSE 31 END
            AND n IS NULL AND unit IS NULL AND weekday IS NULL)
        OR (kind IN ('interval', 'after_done')
            AND n BETWEEN 1 AND 365
            AND unit IN ('day', 'week', 'month')
            AND weekday IS NULL AND month IS NULL AND day IS NULL)
    )
);

-- An event template: name (unique among event templates, ignoring case; it may
-- equal a view or event name) and the length in days, start and end included.
CREATE TABLE event_templates (
    id          BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    public_id   UUID        NOT NULL DEFAULT gen_random_uuid(),
    name        TEXT        NOT NULL CHECK (char_length(name) BETWEEN 1 AND 50),
    name_key    TEXT        NOT NULL CHECK (char_length(name_key) BETWEEN 1 AND 150),
    length_days INT         NOT NULL CHECK (length_days BETWEEN 1 AND 366),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT event_templates_public_id_key UNIQUE (public_id),
    CONSTRAINT event_templates_name_key UNIQUE (name_key)
);
CREATE INDEX event_templates_created_idx ON event_templates (created_at);

-- The tags of an event template. No cascade from tags: a tag that a template uses
-- is kept by the orphan cleanup (checked at commit, like event_tags).
CREATE TABLE event_template_tags (
    template_id BIGINT NOT NULL REFERENCES event_templates (id) ON DELETE CASCADE,
    tag_id      BIGINT NOT NULL REFERENCES tags (id) DEFERRABLE INITIALLY DEFERRED,
    PRIMARY KEY (template_id, tag_id)
);
CREATE INDEX event_template_tags_tag_idx ON event_template_tags (tag_id);

-- The recurring tasks an event template pauses; a deleted task drops out.
CREATE TABLE event_template_pauses (
    template_id BIGINT NOT NULL REFERENCES event_templates (id) ON DELETE CASCADE,
    task_id     BIGINT NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    PRIMARY KEY (template_id, task_id)
);
CREATE INDEX event_template_pauses_task_idx ON event_template_pauses (task_id);

-- The task lines of an event template, in the order entered: a text with `#tag`
-- words and the days before the event's start (NULL: no due date).
CREATE TABLE event_template_tasks (
    template_id BIGINT NOT NULL REFERENCES event_templates (id) ON DELETE CASCADE,
    position    INT    NOT NULL CHECK (position BETWEEN 0 AND 49),
    text        TEXT   NOT NULL CHECK (char_length(text) BETWEEN 1 AND 200),
    days_before INT    CHECK (days_before BETWEEN 0 AND 365),
    PRIMARY KEY (template_id, position)
);
