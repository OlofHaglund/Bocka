-- Undo for deleted tasks (TK007; design/deleting.md). Deleting a task copies it
-- first into one row here: `data` is one task record of the backup format version 1
-- (design/backup-format.md) plus the names and ids of its tags and the ids of the
-- events that paused it. `token` is a random UUID the page keeps in memory; the row
-- is used once (the undo deletes it) and expires after 60 seconds, when the
-- scheduler loop purges it.
CREATE TABLE deleted_tasks (
    token      UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    data       JSONB       NOT NULL,
    deleted_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX deleted_tasks_deleted_at_idx ON deleted_tasks (deleted_at);
