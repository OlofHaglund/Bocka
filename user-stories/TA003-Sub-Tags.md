# Sub tags

## User Story

As a user I would like to have subtags by writing `/` in the name. Only the main tag should be listed in the tags list. The tag view should list all sub tags.

Example:
`#åka-iväg`
`#åka-iväg/hemkomst`

### Decisions (the developer follows these)
Design in [tags.md](../design/tags.md) ("Sub tags") and [views.md](../design/views.md) (tag view). Owner decision: the view of a main tag shows its own tasks and the tasks of all its sub tags, with links to the sub tags above the list. Team decisions are AS-67 and GAP-99 in [known-gaps.md](../known-gaps.md).

- **No new server function.** `list_tasks(view = "tag:<uuid>")` returns, in addition, the sub tags (handle, display name) and the parent (if any) of the viewed tag. The pane data lists main tags only.
- **Tag rules** change in `tasks::tags` (pure): segments, `tag_long`, `tag_depth`. Every writer of tags uses them.
- **Resolve or create** creates missing ancestors in the same `instance`-locked transaction and counts them against `tag_limit` and `tag_rate`.
- **Orphan cleanup** keeps a tag with sub tags, and re-checks parents after deleting a sub tag.
- **Matching includes sub tags** in tag views, custom views and events (fixed SQL, `starts_with` on `name_key`).

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TA003-A1 Tag flooding through deep names
- **Actor:** Anyone with a session, a script, or a CSRF attacker.
- **Target asset:** The 100-tag limit, storage, the pane.
- **Goal:** Use up the tag limit or the rate faster than one tag per name, or create tags that never get cleaned up.
- **Abuse path:** 1) Create tasks with `#a/b/c`, `#d/e/f`, … so each name creates three tags. 2) Remove the tasks; check whether the ancestors stay forever. 3) Send names with 4+ segments, 1000 segments or 10 000 characters.
- **Impact:** M. **Likelihood:** L.

### TA003-A2 Tag syntax confusion
- **Actor:** Anyone with a session, or text pasted by the owner.
- **Target asset:** Tag integrity (the same text naming two tags), page integrity.
- **Goal:** Make two different tags look the same, create a tag whose name looks like a path or URL, or break the parser.
- **Abuse path:** 1) Write `#a/`, `#/a`, `#a//b`, `#a/../b`, `#a/b/`, `#a\b`, `#ÅKA/x` next to `#åka/x`, `#a/b` with a lookalike `/` (U+2215, U+FF0F). 2) See whether a tag with an empty segment, a duplicate by case, or a name with a non-ASCII slash is created, or a panic occurs.
- **Impact:** L. **Likelihood:** L.

### TA003-A3 Prefix matching that over-matches or injects
- **Actor:** Anyone with a session.
- **Target asset:** Views and events (which tasks they show), the database.
- **Goal:** Make a tag view, custom view or event show tasks of a tag that is not a sub tag (`#ab` under `#a`), or inject through a name with `_`, `%` or `'`.
- **Abuse path:** 1) Create `#a`, `#ab`, `#a_b`, `#a%` and `#a/b`. 2) Open the view of `#a`. 3) If matching uses `LIKE` or a prefix without the `/`, the wrong tasks appear; if SQL is built from the name, it is injected.
- **Impact:** M. **Likelihood:** L.

### TA003-A4 Hiding tags from the pane
- **Actor:** Anyone with a session, or a CSRF attacker.
- **Target asset:** The owner's overview (the pane lists only main tags).
- **Goal:** Hide tasks under a sub tag whose parent the owner does not notice.
- **Abuse path:** 1) Create `#x/hidden` on tasks. 2) The pane lists only `#x`.
- **Impact:** L. **Likelihood:** L.

### TA003-A5 Breaking the orphan cleanup or the foreign keys
- **Actor:** Anyone with a session, or two concurrent requests.
- **Target asset:** Tag table consistency.
- **Goal:** Leave a sub tag without its parent, a parent that is never deleted, or trigger a 500 through concurrent create and remove.
- **Abuse path:** 1) In parallel: add `#a/b` to one task and remove the last `#a/c` from another. 2) Delete a task with `#a/b` while another adds `#a/b/c`. 3) Restore a backup with `a/b` but no `a`.
- **Impact:** M. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | At most 3 segments (`tag_depth`), 30 per segment and 60 in all (`tag_long`), checked before any query; ancestors count against the 100 tags and 20 per minute in the locked transaction; orphan cleanup walks up to the main tag. | Tests: `#a/b/c` creates 3 tags and counts 3; at 99 tags `#x/y` is `tag_limit` and writes nothing; removing the last task removes all three. `tag_limit`/`tag_rate` logged. |
| A2 | The token rule allows only ASCII `/` between non-empty segments; anything else is plain text; ancestors resolved by `name_key`, so case never makes a second tag; lookalike slashes are not allowed tag characters. | Unit tests for each input in A2. |
| A3 | Matching is `t.name_key = $k OR starts_with(t.name_key, $k || '/')` in fixed SQL with bound values (no `LIKE`); names never reach SQL text. | Tests: the view of `#a` shows tasks of `#a` and `#a/b` but not `#ab`, `#a_b`, `#a%`. |
| A4 | The tag view of a main tag lists all its sub tags and their tasks; rows show full names; autocomplete lists sub tags. | Tests of the "Sub tags" line. |
| A5 | `parent_id` foreign key without cascade (deferred) and the check `parent_id is null` iff no `/`; all tag writes in the `instance`-locked transaction; restore creates missing ancestors. | Tests for each path in A5; no 500. |

### Validation checks (tests)
- Unit (`tasks::tags`): `#åka-iväg/hemkomst` is one tag; `#a/b/c` is accepted; `#a/b/c/d` is `tag_depth`; a 31-character segment and a 61-character name are `tag_long`; `#/a`, `#a/`, `#a//b`, `#a/b/`, `#a\b`, `#a∕b` (U+2215) and `#a／b` stay plain text.
- Creating a task with `#a/b` creates `a` and `a/b`, links only `a/b`; with an existing `#A` the parent is reused and keeps its display name.
- Pane lists `a` but not `a/b`; `search_tags("a/")` returns `a/b`.
- The view of `a` shows tasks of `a`, `a/b` and `a/b/c`, not `ab`, `a_b`, `a%`; it has the Sub tags line with `a/b` and `a/b/c`; the view of `a/b` links to `a` and lists `a/b/c`.
- A custom view and an event with tag `a` include tasks of `a/b`.
- Removing the last task of `a/b` (and `a` has no task) deletes both; with a custom view on `a`, `a` stays.
- At 99 tags, a task with `#x/y` (both new) is `tag_limit`, nothing written; 20 per minute counts ancestors.
- Concurrent add of `#a/b` and removal of the last `#a/c`: no 500, the tables are consistent (every sub tag has its parent).
- Restore of a file with `a/b` and no `a` creates `a`; a file with `a/b/c/d` is rejected with its position.
- Database: inserting a tag with `/` and null `parent_id`, or no `/` and a parent, is refused by the check.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
