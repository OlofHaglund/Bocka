-- Long-lived login sessions (AU003). Only the SHA-256 of the cookie token is
-- stored, so a database leak does not yield usable cookies. There is one owner,
-- so a session has no user.
CREATE TABLE sessions (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    token_hash   BYTEA       NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- LEAST(last_seen_at + 90 days, created_at + 1 year); the session is valid
    -- while this lies in the future.
    expires_at   TIMESTAMPTZ NOT NULL
);
CREATE INDEX sessions_created_idx ON sessions (created_at, id);
CREATE INDEX sessions_expires_at_idx ON sessions (expires_at);
