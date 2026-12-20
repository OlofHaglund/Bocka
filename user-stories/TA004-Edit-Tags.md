# Rename and Delete Tags

## User Story

As the owner I would like to be able to rename and delete tags.

### Owner decisions
- Deleting a tag that a view or event uses stops first, says that it is in use, lists the views and events that use it, and asks for confirmation.
- Deleting a main tag deletes its sub tags too.

### Decisions
Design in [tags.md](../design/tags.md) "Renaming and deleting". "Rename" and "Delete" are in the context menu of a tag.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TA004-A1 Deleting or renaming tags cross-site or without a session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** The owner's tags, views and events; their names.
- **Goal:** Delete or rename through the owner's browser, or read where a tag is used.
- **Abuse path:** 1) A cross-site POST to `delete_tag` or `rename_tag` with a handle from a link. 2) Or any of the three functions without a cookie.
- **Impact:** H. **Likelihood:** M.

### TA004-A2 Deleting more than the owner agreed to
- **Actor:** The owner by mistake; a second device; script with a session.
- **Target asset:** Views, events, event templates and sub tags.
- **Goal:** (Accidental) lose something the dialog did not show.
- **Abuse path:** 1) Open the delete dialog. 2) On another device, make a view with only that tag, or a sub tag. 3) Confirm in the first dialog.
- **Impact:** H. **Likelihood:** L.

### TA004-A3 Breaking the tag rules through a rename
- **Actor:** Script with a session.
- **Target asset:** Unique names, lengths, levels, the link between main and sub tags.
- **Goal:** Two tags with one name, a sub tag without its parent, a name or template text that is too long.
- **Abuse path:** 1) Rename to a taken name in another case, to `a/b`, to an empty or 61-character name, or a main tag so that a sub tag gets too long. 2) Rename two tags to the same name at once.
- **Impact:** M. **Likelihood:** M.

### TA004-A4 Script through a name
- **Actor:** Anyone who can name a view or event (the owner, a restored file).
- **Target asset:** The page.
- **Goal:** Run script in the dialog that lists views and events.
- **Abuse path:** 1) Name a view `<img src=x onerror=…>` with a tag. 2) Choose "Delete" on the tag.
- **Impact:** H. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Origin guard and session for both writers, session for `get_tag_usage`; `private, no-store`. | Origin rejections and requests without a session are logged. |
| A2 | The request names everything that goes with the tag; if something else would be deleted, nothing is (`tag_confirm`) and the dialog shows the new list. One transaction under the instance lock. | Deletions are logged with counts; refusals by code. |
| A3 | The shared tag name rules on every name that changes, the unique key, the instance lock; all or nothing. | Refusals logged by code; tests for each rule and for simultaneous renames. |
| A4 | Names are text nodes. | Test that a hostile name is returned as data; browser test of the dialog and the pane (`scripts/browser-test.py`). |

### Validation checks (tests)
- Rename: shown for tasks, views and events; handle, pin and links stay; sub tags at both levels follow and stay linked to the tag; renaming a sub tag keeps its parent; another case of the same name works.
- Rename: empty, not allowed characters, `/`, too long (also through a sub tag) and a taken name (any case) are refused and change nothing; two simultaneous renames to one name leave one winner.
- Rename: the tag's words in task templates and event template tasks change, also for sub tags, and similar words (`#workshop`, `a#work`) do not; a text over 200 characters is `tag_template` and changes nothing.
- A task deleted before a rename comes back with the renamed tag, when the tag still exists.
- `get_tag_usage` counts each task once, completed ones included, and sorts each view, event and event template correctly into deleted or kept.
- Delete: tasks stay; views with another tag, a date or a window, and events and event templates with another tag, stay without the tag; the others are deleted; sub tags go too; an unused parent goes, a used one stays.
- Delete without the right confirmation, also when something was added meanwhile, is `tag_confirm` and changes nothing.
- The handle of a view, event or task, and an unknown or malformed one, is `tag_gone` for all three functions.
- Foreign, `null` or missing `Origin` (both writers), or no session (all three): nothing is changed or returned.
