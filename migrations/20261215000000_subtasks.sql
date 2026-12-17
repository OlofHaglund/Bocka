-- Subtasks (TK009, design/subtasks.md "Model"). A task with a parent is a subtask;
-- deleting the parent deletes its subtasks. One level only: the app checks the
-- rules (subtask_depth, subtask_self, subtask_limit, subtask_recur) in the
-- instance-locked transaction; the constraint and the triggers below are the
-- second layer and should never fire.
ALTER TABLE tasks
    ADD COLUMN parent_id BIGINT NULL
        CONSTRAINT tasks_parent_id_fkey REFERENCES tasks (id) ON DELETE CASCADE;
ALTER TABLE tasks
    ADD CONSTRAINT tasks_parent_self_check CHECK (parent_id IS NULL OR parent_id <> id);
CREATE INDEX tasks_parent_idx ON tasks (parent_id);

-- One level: the parent is not a subtask, a task with subtasks does not become
-- one, and a subtask has no repeat rule.
CREATE FUNCTION tasks_subtask_level() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.parent_id IS NOT NULL THEN
        IF EXISTS (SELECT 1 FROM tasks WHERE id = NEW.parent_id AND parent_id IS NOT NULL)
           OR EXISTS (SELECT 1 FROM tasks WHERE parent_id = NEW.id)
           OR EXISTS (SELECT 1 FROM task_recurrence WHERE task_id = NEW.id) THEN
            RAISE EXCEPTION 'subtask rule broken' USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER tasks_subtask_level
    BEFORE INSERT OR UPDATE OF parent_id ON tasks
    FOR EACH ROW EXECUTE FUNCTION tasks_subtask_level();

CREATE FUNCTION task_recurrence_not_subtask() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (SELECT 1 FROM tasks WHERE id = NEW.task_id AND parent_id IS NOT NULL) THEN
        RAISE EXCEPTION 'subtask rule broken' USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER task_recurrence_not_subtask
    BEFORE INSERT ON task_recurrence
    FOR EACH ROW EXECUTE FUNCTION task_recurrence_not_subtask();
