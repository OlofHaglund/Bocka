-- A timer per task (TK013; design/timer.md). `minutes` is the length, kept for the next
-- time. `ends_at` is set while it runs; `ended_at` when the time was up (the popup
-- shows it for some hours), with the error code in `failed` when its actions could not
-- run.
CREATE TABLE task_timers (
    task_id  BIGINT PRIMARY KEY REFERENCES tasks (id) ON DELETE CASCADE,
    minutes  INT NOT NULL CHECK (minutes BETWEEN 1 AND 1440),
    ends_at  TIMESTAMPTZ,
    ended_at TIMESTAMPTZ,
    failed   TEXT,
    CHECK (ends_at IS NULL OR ended_at IS NULL)
);
CREATE INDEX task_timers_ends_idx ON task_timers (ends_at) WHERE ends_at IS NOT NULL;

ALTER TABLE task_actions DROP CONSTRAINT task_actions_trigger;
ALTER TABLE task_actions
    ADD CONSTRAINT task_actions_trigger CHECK (trigger IN ('completed', 'timer_ended'));
