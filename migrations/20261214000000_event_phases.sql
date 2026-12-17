-- Event phases (EV001 update; design/events.md "Phases"). A task is part of an
-- event through its tags and may be part of several events, so its phase is stored
-- per task and event. No row means 'before' (the default), so existing tasks need
-- no data change and setting a task back to 'before' deletes its row. A row whose
-- task is no longer part of the event (a tag was removed) is kept but has no effect.
CREATE TABLE event_task_phases (
    event_id BIGINT NOT NULL REFERENCES events (id) ON DELETE CASCADE,
    task_id  BIGINT NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    phase    TEXT   NOT NULL CHECK (phase IN ('start_day', 'during', 'after')),
    PRIMARY KEY (event_id, task_id)
);
CREATE INDEX event_task_phases_task_idx ON event_task_phases (task_id);

-- The phase of an event template's task line (EV002 with phases). `days_before`
-- keeps its range and now holds the line's number of days for its phase: days
-- before the start (before), days after the start (during), days after the end
-- (after); a 'start_day' line has 0 (due on the start) or none (no due date).
ALTER TABLE event_template_tasks
    ADD COLUMN phase TEXT NOT NULL DEFAULT 'before'
        CONSTRAINT event_template_tasks_phase_check
            CHECK (phase IN ('before', 'start_day', 'during', 'after'));
ALTER TABLE event_template_tasks
    ADD CONSTRAINT event_template_tasks_start_day_check
        CHECK (phase <> 'start_day' OR days_before IS NULL OR days_before = 0);
