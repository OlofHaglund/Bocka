-- Custom views (VL002). The conditions are typed columns that fixed SQL reads;
-- they are never query text. The start and due conditions are inclusive date
-- ranges (each end optional); the rolling window is basis plus number of days.
-- `name_key` (lowercase name) makes names unique ignoring case.
CREATE TABLE views (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    public_id    UUID        NOT NULL DEFAULT gen_random_uuid(),
    name         TEXT        NOT NULL CHECK (char_length(name) BETWEEN 1 AND 50),
    name_key     TEXT        NOT NULL CHECK (char_length(name_key) BETWEEN 1 AND 150),
    match_mode   TEXT        NOT NULL CHECK (match_mode IN ('all', 'any')),
    start_from   DATE CHECK (start_from BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    start_to     DATE CHECK (start_to   BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    due_from     DATE CHECK (due_from   BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    due_to       DATE CHECK (due_to     BETWEEN DATE '2000-01-01' AND DATE '2100-12-31'),
    window_basis TEXT CHECK (window_basis IN ('due', 'start')),
    window_days  INT CHECK (window_days BETWEEN 1 AND 365),
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT views_public_id_key UNIQUE (public_id),
    CONSTRAINT views_name_key UNIQUE (name_key),
    CONSTRAINT views_window_both CHECK ((window_basis IS NULL) = (window_days IS NULL)),
    CONSTRAINT views_start_order CHECK (start_from IS NULL OR start_to IS NULL OR start_from <= start_to),
    CONSTRAINT views_due_order CHECK (due_from IS NULL OR due_to IS NULL OR due_from <= due_to)
);

-- The tags of a view, one condition each. The foreign key to tags has no cascade:
-- a tag that a view uses cannot be deleted (checked at commit, so a statement that
-- removes a view and its tag together still works).
CREATE TABLE view_tags (
    view_id BIGINT NOT NULL REFERENCES views (id) ON DELETE CASCADE,
    tag_id  BIGINT NOT NULL REFERENCES tags (id) DEFERRABLE INITIALLY DEFERRED,
    PRIMARY KEY (view_id, tag_id)
);
CREATE INDEX view_tags_tag_idx ON view_tags (tag_id);
