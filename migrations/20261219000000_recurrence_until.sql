-- The last day a repeating task may be due (TK001; design/recurrence.md "Forever
-- or until"). NULL repeats forever. Templates have none: their dates are relative.
ALTER TABLE task_recurrence
    ADD COLUMN until DATE NULL
        CONSTRAINT task_recurrence_until_range
            CHECK (until BETWEEN DATE '2000-01-01' AND DATE '2100-12-31');
