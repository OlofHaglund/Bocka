-- Events (EV001, design/events.md): a view with a name, a period, tags and the
-- recurring tasks that are paused during the period. `name_key` (lowercase name)
-- is unique among events; uniqueness against custom views is checked inside the
-- instance lock (views.name_key and events.name_key share one name space).
CREATE TABLE events (
    id         BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    public_id  UUID        NOT NULL DEFAULT gen_random_uuid(),
    name       TEXT        NOT NULL CHECK (char_length(name) BETWEEN 1 AND 50),
    name_key   TEXT        NOT NULL CHECK (char_length(name_key) BETWEEN 1 AND 150),
    start_date DATE        NOT NULL
        CONSTRAINT events_start_range CHECK (start_date BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    end_date   DATE        NOT NULL
        CONSTRAINT events_end_range CHECK (end_date BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT events_public_id_key UNIQUE (public_id),
    CONSTRAINT events_name_key UNIQUE (name_key),
    CONSTRAINT events_date_order CHECK (start_date <= end_date)
);

-- The tags of an event. No cascade from tags: a tag that an event uses cannot be
-- deleted (checked at commit, like view_tags).
CREATE TABLE event_tags (
    event_id BIGINT NOT NULL REFERENCES events (id) ON DELETE CASCADE,
    tag_id   BIGINT NOT NULL REFERENCES tags (id) DEFERRABLE INITIALLY DEFERRED,
    PRIMARY KEY (event_id, tag_id)
);
CREATE INDEX event_tags_tag_idx ON event_tags (tag_id);

-- The recurring tasks an event pauses for its period.
CREATE TABLE event_pauses (
    event_id BIGINT NOT NULL REFERENCES events (id) ON DELETE CASCADE,
    task_id  BIGINT NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    PRIMARY KEY (event_id, task_id)
);
CREATE INDEX event_pauses_task_idx ON event_pauses (task_id);
