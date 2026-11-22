-- Recurring tasks (TK001, TK003, TK004; design/recurrence.md). One optional rule
-- per task. The CHECKs repeat the application's rules as a second layer: the
-- parameters each kind uses are in range, the others are NULL. `anchor` is the due
-- date when the rule was set (`interval` counts from it). `prev_due_date` and
-- `prev_start_date` are the dates before the latest check (one level of undo).
-- `active` is false once the rule has ended (the next date would pass
-- 2100-12-31): the task is then completed like a normal one.
CREATE TABLE task_recurrence (
    task_id         BIGINT  PRIMARY KEY REFERENCES tasks (id) ON DELETE CASCADE,
    kind            TEXT    NOT NULL,
    n               INT,
    unit            TEXT,
    weekday         INT,
    month           INT,
    day             INT,
    anchor          DATE    NOT NULL,
    prev_due_date   DATE,
    prev_start_date DATE,
    active          BOOLEAN NOT NULL DEFAULT true,
    CONSTRAINT task_recurrence_anchor_range
        CHECK (anchor BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    CONSTRAINT task_recurrence_prev_due_range
        CHECK (prev_due_date BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    CONSTRAINT task_recurrence_prev_start_range
        CHECK (prev_start_date BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    CONSTRAINT task_recurrence_kind_parameters CHECK (
        (kind = 'weekly'
            AND weekday BETWEEN 1 AND 7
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

-- Time of the latest check of a recurring task (NULL for other tasks): the
-- completed-today area shows a recurring task that was checked today.
ALTER TABLE tasks ADD COLUMN last_completed_at TIMESTAMPTZ;
