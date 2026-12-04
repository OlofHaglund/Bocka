-- Weekly rules on several weekdays (TK001; design/recurrence.md). `weekday` becomes
-- the digits of the chosen days in ascending order (1 Monday to 7 Sunday), so '135'
-- is Monday, Wednesday and Friday; a stored single day keeps its meaning.
ALTER TABLE task_recurrence DROP CONSTRAINT task_recurrence_kind_parameters;
ALTER TABLE task_recurrence ALTER COLUMN weekday TYPE TEXT USING weekday::text;
ALTER TABLE task_recurrence ADD CONSTRAINT task_recurrence_kind_parameters CHECK (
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
);
