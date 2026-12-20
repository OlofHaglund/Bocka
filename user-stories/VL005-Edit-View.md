# Edit View

## User Story

As the owner I would like to be able to edit a custom view, so that I don't have to delete it and make it again.

### Decisions
Design in [views.md](../design/views.md) "Editing a custom view". Right-click a custom view and choose "Edit"; the create dialog opens with the view filled in and a Save button. The view keeps its link, pin and place in the pane. Events are not part of this story.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### VL005-A1 Changing or reading a view cross-site or without a session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** The owner's custom views; their names and conditions.
- **Goal:** Change a view through the owner's browser, or read it.
- **Abuse path:** 1) A cross-site POST to `update_view` with a handle from a link. 2) Or `get_view`/`update_view` without a cookie.
- **Impact:** M. **Likelihood:** M.

### VL005-A2 Script through a view name
- **Actor:** Anyone who can name a view (the owner, a restored file).
- **Target asset:** The page.
- **Goal:** Run script when the view is opened for editing.
- **Abuse path:** 1) Name a view `"><img src=x onerror=…>`. 2) Choose "Edit".
- **Impact:** H. **Likelihood:** L.

### VL005-A3 Getting around the rules of creating
- **Actor:** Script with a session.
- **Target asset:** The rules for views: names, conditions, tags.
- **Goal:** Store through an edit what a create refuses.
- **Abuse path:** 1) Save no conditions, 11 tags, a taken name, a reversed range, an unknown tag. 2) Use the handle of an event, tag or task.
- **Impact:** M. **Likelihood:** L.

### VL005-A4 Half-saved view or lost tag
- **Actor:** The owner by mistake; two devices at once.
- **Target asset:** The view and its tags.
- **Goal:** (Accidental) a view with mixed conditions, or a tag deleted that is still used.
- **Abuse path:** 1) Two devices save the same view at the same time. 2) Or an edit removes the last use of a tag while a task gets it.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | Origin guard and session for `update_view`, session for `get_view`; `private, no-store`. | Origin rejections and requests without a session are logged. |
| A2 | The name is an input property and a text node, never markup. | Test that a hostile name is returned as data and escaped in the pane. |
| A3 | The same validation function as a create; only rows of `views` are found by handle. | Refusals logged by code, without the text; tests with every rule and every wrong kind of handle. |
| A4 | One transaction under the instance lock; the last save wins as a whole; only tags nothing else uses are deleted. | Test with simultaneous saves. |

### Validation checks (tests)
- `get_view` returns exactly what was stored, for every kind of condition; `update_view` with those values changes nothing.
- Every field can be changed and removed; the view then lists the matching tasks; the handle, pin, creation time and place in the pane stay.
- The view may keep its name, also in another case; a name of another view or an event is `view_name_taken`.
- Every rule of `create_view` gives the same code and changes nothing; editing works with 20 views and is not limited by the creation rate.
- A tag that only this view used is deleted when it is removed; one still used stays.
- The handle of an event, tag or task, a default view, an unknown or malformed handle is `view_gone` for both functions.
- Foreign, `null` or missing `Origin` (`update_view`), or no session (both): nothing is changed or returned.
- Simultaneous saves leave one of the two versions, complete.
- "Edit" is in the menu of custom views only.
