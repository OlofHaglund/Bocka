-- Sub tags (TA003; design/tags.md "Sub tags"). A tag name is 1 to 3 segments
-- joined by '/'; `a/b` is a sub tag of `a`. `parent_id` points to the parent of a
-- sub tag and is null for a main tag. The foreign key has no cascade, so a tag
-- with sub tags cannot be deleted (the orphan cleanup keeps it); it is deferred,
-- so a transaction may delete or create a chain of tags in any order.
ALTER TABLE tags
    ADD COLUMN parent_id BIGINT NULL
        CONSTRAINT tags_parent_id_fkey REFERENCES tags (id) DEFERRABLE INITIALLY DEFERRED;

-- Longer names: 30 characters per segment and 60 in all (the app checks the
-- segments); the key is the lowercase name, which may be longer in characters.
ALTER TABLE tags DROP CONSTRAINT tags_name_check;
ALTER TABLE tags DROP CONSTRAINT tags_name_key_check;
ALTER TABLE tags ADD CONSTRAINT tags_name_check CHECK (char_length(name) BETWEEN 1 AND 60);
ALTER TABLE tags
    ADD CONSTRAINT tags_name_key_check CHECK (char_length(name_key) BETWEEN 1 AND 180);

-- A sub tag (a name with '/') has a parent; a main tag has none.
ALTER TABLE tags
    ADD CONSTRAINT tags_parent_check CHECK ((parent_id IS NULL) = (strpos(name, '/') = 0));

CREATE INDEX tags_parent_idx ON tags (parent_id);
