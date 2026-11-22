-- Tags (TA001, TA002). A tag is found by its lowercase `name_key` (case
-- insensitive); `name` keeps the capitalisation of its first use. `public_id` is
-- the handle the browser uses. The link to tags has no cascade: a tag that a task
-- uses cannot be deleted.
CREATE TABLE tags (
    id         BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    public_id  UUID        NOT NULL DEFAULT gen_random_uuid(),
    name       TEXT        NOT NULL CHECK (char_length(name) BETWEEN 1 AND 30),
    name_key   TEXT        NOT NULL CHECK (char_length(name_key) BETWEEN 1 AND 90),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT tags_public_id_key UNIQUE (public_id),
    CONSTRAINT tags_name_key UNIQUE (name_key)
);

CREATE TABLE task_tags (
    task_id BIGINT NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    tag_id  BIGINT NOT NULL REFERENCES tags (id),
    PRIMARY KEY (task_id, tag_id)
);
CREATE INDEX task_tags_tag_idx ON task_tags (tag_id);
