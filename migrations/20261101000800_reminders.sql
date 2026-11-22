-- Reminders (TK006; design/reminders.md). A task has an optional reminder time that
-- fires on its due date in the owner's time zone. `reminded_for` is the due date the
-- latest reminder was sent (or skipped) for: one notification per task per due date.
-- The CHECKs repeat the application's rules as a second layer: whole 5-minute steps,
-- and a reminder needs a due date.
ALTER TABLE tasks ADD COLUMN remind_at    TIME;
ALTER TABLE tasks ADD COLUMN reminded_for DATE;
ALTER TABLE tasks ADD CONSTRAINT tasks_remind_at_step
    CHECK (remind_at IS NULL
           OR (EXTRACT(MINUTE FROM remind_at)::int % 5 = 0
               AND EXTRACT(SECOND FROM remind_at) = 0));
ALTER TABLE tasks ADD CONSTRAINT tasks_remind_needs_due
    CHECK (remind_at IS NULL OR due_date IS NOT NULL);

-- The scheduler runs without a request, so the owner's zone is stored (a name that
-- passed the pg_timezone_names check) together with the VAPID key pair (base64url:
-- 32-byte private scalar, 65-byte uncompressed public point), generated once on the
-- first start. The private key never leaves the server.
ALTER TABLE instance ADD COLUMN time_zone    TEXT NOT NULL DEFAULT 'UTC';
ALTER TABLE instance ADD COLUMN vapid_private TEXT;
ALTER TABLE instance ADD COLUMN vapid_public  TEXT;

-- Browser push subscriptions: at most 10 (the oldest is removed by the application),
-- deleted on a password change and when the push service answers 404 or 410.
CREATE TABLE push_subscriptions (
    id              BIGSERIAL   PRIMARY KEY,
    endpoint        TEXT        NOT NULL UNIQUE CHECK (char_length(endpoint) <= 1024),
    p256dh          TEXT        NOT NULL CHECK (char_length(p256dh) <= 100),
    auth            TEXT        NOT NULL CHECK (char_length(auth) <= 100),
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_success_at TIMESTAMPTZ
);
