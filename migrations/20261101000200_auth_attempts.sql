-- Throttling records (AU002, AU006, AU007): failed password attempts (login, a
-- wrong current password, a refused setup), counted per client IP over 15 minutes
-- and in total over an hour. Old rows are purged.
CREATE TABLE auth_attempts (
    id         BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind       TEXT        NOT NULL CHECK (kind IN ('login_failure')),
    ip         TEXT        NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX auth_attempts_ip_idx ON auth_attempts (kind, ip, created_at);
CREATE INDEX auth_attempts_time_idx ON auth_attempts (kind, created_at);
