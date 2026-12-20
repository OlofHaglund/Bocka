-- The due date a repeating task would have without the events that pause it, and the
-- date it was moved to instead (EV003; design/events.md "Pausing"). Both or neither.
-- The pair only counts while the task is still due on `moved_due_date`, so a date the
-- owner changed afterwards is never overwritten.
ALTER TABLE task_recurrence
    ADD COLUMN unpaused_due_date DATE NULL
        CONSTRAINT task_recurrence_unpaused_range
            CHECK (unpaused_due_date BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    ADD COLUMN moved_due_date DATE NULL
        CONSTRAINT task_recurrence_moved_range
            CHECK (moved_due_date BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    ADD CONSTRAINT task_recurrence_moved_pair
        CHECK ((unpaused_due_date IS NULL) = (moved_due_date IS NULL));
