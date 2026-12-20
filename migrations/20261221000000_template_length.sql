-- An event template may have no length, for events that last differently from time to
-- time (EV002; design/templates.md "Events of unknown length"). NULL is not known; the
-- range check from before still applies to a length.
ALTER TABLE event_templates ALTER COLUMN length_days DROP NOT NULL;
