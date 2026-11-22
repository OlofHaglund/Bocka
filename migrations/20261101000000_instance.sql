-- The instance (AU006, AU007, AU008): a singleton row that holds the owner's
-- password hash. NULL means "not set up yet"; the first-run setup stores the hash
-- with `UPDATE ... WHERE id = 1 AND password_hash IS NULL`. The same row is the
-- lock that serialises data-limit transactions (`SELECT ... FOR UPDATE`).
CREATE TABLE instance (
    id                  SMALLINT    PRIMARY KEY CHECK (id = 1),
    -- PHC string, e.g. $argon2id$v=19$m=19456,t=2,p=1$...; never the password.
    password_hash       TEXT,
    password_changed_at TIMESTAMPTZ
);
INSERT INTO instance (id) VALUES (1);
