-- Tasks (TK001 to TK005). `public_id` is the random name the browser uses for a
-- task (never the internal id). The CHECKs repeat the application's rules (title
-- 1..200 characters, description at most 2000, dates from 2000-01-01 to
-- 2100-12-31, start not after due) as a second layer. The index serves the
-- newest-first list and the rolling rate-limit count.
CREATE TABLE tasks (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    public_id    UUID        NOT NULL DEFAULT gen_random_uuid(),
    title        TEXT        NOT NULL CHECK (char_length(title) BETWEEN 1 AND 200),
    description  TEXT
        CONSTRAINT tasks_description_length CHECK (char_length(description) <= 2000),
    due_date     DATE,
    start_date   DATE,
    completed_at TIMESTAMPTZ,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT tasks_due_date_range
        CHECK (due_date BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    CONSTRAINT tasks_start_date_range
        CHECK (start_date BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    CONSTRAINT tasks_start_not_after_due
        CHECK (start_date IS NULL OR due_date IS NULL OR start_date <= due_date)
);
CREATE INDEX tasks_created_idx ON tasks (created_at DESC, id DESC);
CREATE UNIQUE INDEX tasks_public_id_idx ON tasks (public_id);
