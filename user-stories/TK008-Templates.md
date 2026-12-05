# Templates

## User Story
As a user I often create the same tasks. I would like to be able to create a template that I can use to create new tasks.

### Decisions
Design in [templates.md](../design/templates.md). Owner decisions: choosing a template creates the task at once (one click); templates are made with "Save as template" from a task and created, edited and deleted on a Templates page linked from the bottom of the left pane.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### TK008-A1 CSRF and missing session
- **Actor:** Malicious website; anonymous client.
- **Target asset:** Tasks and templates.
- **Goal:** Create tasks from templates, or create, change or delete templates, as the owner.
- **Abuse path:** 1) A cross-site POST to `create_task_from_template`, `save_task_template`, `save_task_as_template` or `delete_template`. 2) Or a direct POST without a session.
- **Impact:** M. **Likelihood:** L.

### TK008-A2 Hostile template content
- **Actor:** Anyone with a session, a CSRF attacker, or a crafted backup.
- **Target asset:** Page integrity; the tasks created from the template.
- **Goal:** Stored XSS through the text or description, or a template that creates a task the create form would refuse (hidden characters, too many tags, offsets that give dates outside 2000–2100, a rule without a due date, a reminder at 07:03).
- **Abuse path:** 1) Save a template with markup, control or bidi characters, 10 000 characters, 11 tags, negative or huge offsets, start after due. 2) Use it.
- **Impact:** M. **Likelihood:** L.

### TK008-A3 Task and tag flooding through one click
- **Actor:** A script with a session, or the owner by mistake (double click).
- **Target asset:** Storage and the task list.
- **Goal:** Create thousands of tasks or tags quickly with repeated template use.
- **Abuse path:** 1) Call `create_task_from_template` in a loop. 2) A template with ten new tag words, used after the tags were cleaned up.
- **Impact:** M. **Likelihood:** M.

### TK008-A4 Naming records the server never issued
- **Actor:** Anyone with a session.
- **Target asset:** Templates and tasks.
- **Goal:** Use, change or delete a template by guessing, or probe handles.
- **Abuse path:** 1) Send numeric, database-id, malformed or random handles, or a task handle as a template handle. 2) Compare the responses.
- **Impact:** L. **Likelihood:** L.

### TK008-A5 Template flooding
- **Actor:** A script with a session, or a CSRF attacker.
- **Target asset:** Storage, the template menu.
- **Goal:** Make the menu unusable or fill the database with templates.
- **Abuse path:** 1) Call `save_task_template` or `save_task_as_template` in a loop.
- **Impact:** L. **Likelihood:** L.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | `guard()` (Origin) and session on every function, before any read or write (conventions). | Tests: cross-origin and no-session calls write nothing; log warning as for other functions. |
| A2 | Saved through the same rule functions as the create form (title split, title, tag, description, recurrence, reminder) plus the offset rules; database `CHECK`s as the second layer; using a template goes through `create_task`'s code, which checks again; text only as Leptos text nodes; the restore checker uses the same functions. | Tests for each hostile value at save, at use, and in a restored backup; review: no `inner_html`. |
| A3 | The task limits (`task_total`, `task_limit`, `task_rate`) and tag limits apply to every use, in the instance lock; the button is disabled while a create is in flight. | Tests that the limits apply to template use; the existing limit logs. |
| A4 | Random UUID handles; one lookup by `public_id` only; malformed and unknown both `template_gone`; a task handle is not a template handle. | Tests with malformed, unknown and cross-type handles give the same result and write nothing. |
| A5 | 100 task templates and 10 new templates per minute (`template_limit`, `template_rate`) in the instance lock. | Tests at the limits. |

### Validation checks (tests)
- Save: valid template round-trips through `list_templates`; each rule of the table in templates.md gives its code and writes nothing (empty and 201-character text, Cc/Cf characters, 11 tags, bad tag word, description 2001 characters, offset −1 and 366, start after due, rule or reminder without due offset, reminder 07:03, every recurrence parameter error).
- Use: with today = D in the `tz` zone, a template with due offset 3, start offset 1, weekly rule and reminder 07:00 creates one task due D+3, start D+1, the rule anchored on D+3 and the reminder; its tags are created when missing; no due offset gives no dates; two zones around midnight give different dates.
- Use applies `task_total`, `task_limit`, `task_rate`, `tag_limit`, `tag_rate` and writes nothing when one fails; an offset that gives a date after 2100-12-31 is `date_range`.
- Save as template: text is the title plus ` #tag` per tag; offsets from today (a past due date gives 0); the rule and reminder are copied; a composed text over 200 characters is `template_text_long`; the task is unchanged.
- Edit replaces all fields; delete removes it (and its rule); both with an unknown handle are `template_gone`.
- Handles: malformed, unknown, a task handle, and a deleted template's handle all give `template_gone` for use, edit and delete.
- Limits: the 101st task template is `template_limit`; the 11th within a minute is `template_rate`.
- CSRF and session: every writing function with a wrong `Origin`, or without a session, writes nothing.
- Rendering: the create form has the templates button; the menu lists the templates as text (hostile text escaped, not in attributes); `/templates` needs a session, has `Cache-Control: private, no-store`, and lists both sections; the pane has the Templates link at the bottom.
- Backup: task templates are exported and restored with their ids; a backup without `task_templates` restores with none; hostile values in a backup are refused with the template codes.

### Assumptions / known gaps

See [known-gaps.md](../known-gaps.md).
