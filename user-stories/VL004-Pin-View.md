# Pin View

## User Story

As the owner I would like to pin views, events and tags, so that the ones I use most are at the top of the left pane.

### Decisions
Design in [views.md](../design/views.md) "Pinning". Owner decisions: right-click and choose "Pin"; a pinned entry moves to Pinned Views instead of being listed twice; sub tags can be pinned too.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### VL004-A1 Pinning cross-site or without a session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** The owner's left pane.
- **Goal:** Rearrange it through the owner's browser or directly.
- **Abuse path:** 1) A cross-site POST to `set_pinned` with a handle from a link. 2) Or without a cookie.
- **Impact:** L. **Likelihood:** M.

### VL004-A2 Script through a pinned name
- **Actor:** Anyone who can name a view, event or tag (the owner, a restored file).
- **Target asset:** The page.
- **Goal:** Run script from the name in the pane.
- **Abuse path:** 1) Name a view `<img src=x onerror=…>`. 2) Pin it.
- **Impact:** H. **Likelihood:** L.

### VL004-A3 Hostile view value
- **Actor:** Script with a session.
- **Target asset:** The database; other rows.
- **Goal:** Change something other than a pin, or cause a server error.
- **Abuse path:** 1) Call `set_pinned` with a default view, a task handle, a view handle under `tag:`, SQL, a NUL or a very long value.
- **Impact:** M. **Likelihood:** L.

### VL004-A4 Bad pin in a backup file
- **Actor:** A crafted or damaged file.
- **Target asset:** The instance.
- **Goal:** Break the pane or the restore.
- **Abuse path:** 1) Restore a file with a `pinned_at` that is not an instant or far in the future.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A2 | Names only as text nodes; links are built from handles. | Test with a hostile name. |
| A1 | Origin guard and session; POST only; SameSite=Lax. | Origin rejections and requests without a session are logged. |
| A3 | The value is parsed to a view and a UUID; one fixed statement per kind with bound parameters, which only sets `pinned_at`; anything else is `view_gone` or `tag_gone`. | Refusals logged without the value; tests with every wrong kind. |
| A4 | The restore checks `pinned_at` like every instant; on an error nothing is changed. | The log names the list, position and rule. |

### Validation checks (tests)
- Pinning a custom view, an event, a main tag and a sub tag lists each under Pinned Views, first pinned first, and no longer in its own list; unpinning puts it back. Without pins there is no Pinned Views heading.
- Pinning twice keeps the place; unpinning something not pinned is not an error; the current view is still marked when it is pinned.
- `today`, `tomorrow`, `all`, task handles, a handle under the wrong prefix, unknown handles and hostile values are refused and change nothing.
- Foreign, `null` or missing `Origin`, or no session: nothing changes.
- A hostile name of a pinned entry is escaped in the markup.
- Deleting a pinned view or event removes it from the pane; a pinned tag goes with its last use, and undoing the deletion of its last task brings it back pinned.
- Backup and restore keep the pins and their order; a file without `pinned_at` restores without pins; a malformed or future `pinned_at` is refused and nothing is changed.
