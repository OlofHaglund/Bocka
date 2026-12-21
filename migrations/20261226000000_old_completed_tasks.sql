-- Old completed tasks (TK016; design/task-model.md "Old completed tasks"). How long
-- completed tasks are kept: one month, or never removed. `cleanup_after` holds back
-- the removal: an upgraded instance waits 24 hours before the first one, so the
-- owner can download a backup or choose "Never" first.
ALTER TABLE instance
    ADD COLUMN keep_completed TEXT NOT NULL DEFAULT 'month'
        CONSTRAINT instance_keep_completed CHECK (keep_completed IN ('month', 'never')),
    ADD COLUMN cleanup_after TIMESTAMPTZ;
UPDATE instance SET cleanup_after = now() + interval '24 hours';

CREATE INDEX tasks_completed_at_idx ON tasks (completed_at) WHERE completed_at IS NOT NULL;
