-- Pinned views (VL004; design/views.md "Pinning"). A custom view, event or tag
-- (main or sub tag) with `pinned_at` is listed under "Pinned Views" at the top of
-- the left pane, in the order they were pinned; NULL is not pinned. The pin is
-- part of the row, so it goes when the view, event or tag goes.
ALTER TABLE views ADD COLUMN pinned_at TIMESTAMPTZ NULL;
ALTER TABLE events ADD COLUMN pinned_at TIMESTAMPTZ NULL;
ALTER TABLE tags ADD COLUMN pinned_at TIMESTAMPTZ NULL;
