# Tags

What a tag is, how a title becomes tags, and the rules that apply wherever tags are written, listed or shown. Applies to TA001, TA002, TK004, VL002 and every story that touches tags.
Task rules are in [task-model.md](task-model.md), views in [views.md](views.md), shared rules (handles, text, Origin check) in [conventions.md](conventions.md).

## What a tag is

A tag is named by a word. Tags are **case insensitive**: `#Work` and `#work` are the same tag. The tag keeps the capitalisation in which it was first created (the display name); the lowercase form is only used to find it. Look-alikes are not detected: a Cyrillic `о` in `work`, fullwidth letters, or the same letter composed differently in Unicode make separate tags, and the lowercase form is Rust's `to_lowercase`, not full case folding (`ß` and `SS` differ). Accepted: only the owner sees the tags.

## Tag syntax in a title

`tasks::tags` (a pure function, no database) finds the tags in the raw title. A **tag token** is:

1. a `#` at the start of the title or directly after whitespace (`char::is_whitespace`), then
2. a name of **1 to 30 characters**, each one a Unicode letter or digit (`char::is_alphanumeric`), `_` or `-` (or, since TA003, up to 3 such segments joined by single `/`, see "Sub tags"), then
3. whitespace or the end of the title.

Everything else is plain text and stays in the title: a lone `#`, `#` followed by punctuation (`#!`, `##x`), `#` inside a word (`C#`, `a#b`), and a token with other characters attached (`#work,`, `#a.b`, `#work!`). A name longer than 30 characters is the error `tag_long` (nothing is written). More than 10 distinct tags in one title is `tag_count`. The same tag twice in a title (ignoring case) counts once.

The `#` only triggers the tag functionality while typing. Tags are displayed without it (owner), see "Showing tags".

**What is left of the title:** each token is removed together with the whitespace before it (or, for a token at the start, the whitespace after it); the rest of the text, including its inner whitespace, is kept; then the title is trimmed. `Buy milk #Shop #home` becomes the title `Buy milk` with the tags `Shop`, `home`. A title that has only tags is empty afterwards and fails with `title_empty`, with nothing written and no tag created.

## Order of checks in a write that carries a title

Used by create (TK001, TA001) and by editing the title (TK004). The title is the raw text the owner typed.

1. Raw text: trim, at most 200 characters (the raw text, tokens included), no control or format characters (`title_long`, `title_chars`, [task-model.md](task-model.md)).
2. Find the tag tokens; `tag_long`, `tag_count`.
3. Remove them; the remaining title must be non-empty (`title_empty`) and passes the title rules again.
4. Dates (create only).
5. In the `instance`-locked transaction (conventions): limits and rate, resolve or create the tags, write the task and the links. Everything happens in one transaction: on any error nothing is written, including tags.

## Storage

Schema:

- `tags(id bigint identity pk, public_id uuid not null default gen_random_uuid(), name text not null check (char_length(name) between 1 and 30), name_key text not null check (char_length(name_key) between 1 and 90), created_at timestamptz not null default now())` with `UNIQUE (public_id)` and **`UNIQUE (name_key)`**.
- `name_key` is `str::to_lowercase()` of the name, computed by the server. The length is checked on the name (30 characters) before lowercasing, because lowercasing can make a string longer (`name_key` allows 90 for that reason).
- `task_tags(task_id bigint not null, tag_id bigint not null, primary key (task_id, tag_id))` with foreign keys `task_id -> tasks(id) ON DELETE CASCADE` and `tag_id -> tags(id)`, and an index on `tag_id`. A link to a missing task or tag cannot exist, even through a bug (second layer).
- `tasks` gets no tag column.

## Creating, finding and removing

- **Resolve or create** (one rule for the title, for the detail view and for the pane): look up `name_key`; if missing, insert with `ON CONFLICT (name_key) DO NOTHING` and read the row again. Two concurrent requests that create `#Work` and `#work` end with one tag. It runs under the `instance` lock as well.
- **Limits (per instance):** at most **10 tags on a task** (`tag_count`), at most **100 tags** (`tag_limit`), at most **20 new tags per rolling minute** (`tag_rate`, counted from `tags.created_at`). Checked in the locked transaction after the task limits (`task_total`, `task_limit`, `task_rate`).
- **Removal:** removing a tag from a task deletes the link. If the tag then has no task, custom view (`view_tags`), event (`event_tags`) or event template (`event_template_tags`, [templates.md](templates.md)), the tag row is deleted in the same transaction, so unused tags do not use up the 100. A tag that only has completed tasks stays until those tasks are deleted (TK007).
- A tag handle (`public_id`) names a tag in requests, never the database id (conventions). Selecting an existing tag by name (typing) resolves it by `name_key`, so a name never creates a second tag.

## Listing and autocomplete

- **Pane:** all tags (at most 100), sorted by `name_key`. Returned with the task list (views.md).
- **Autocomplete** (TA001) is triggered by a tag-token prefix under the caret: `#` followed by 0 to 30 allowed characters, at the start or after whitespace. The read-only function `search_tags(prefix)` returns at most **8** tags (any tag, not only ones with active tasks) whose `name_key` **starts with** the lowercased prefix, ordered by `name_key`. Matching uses `starts_with(name_key, $1)` (or `left(...)`) and never `LIKE`, because `_` is allowed in names and is a `LIKE` wildcard. A prefix longer than 30 characters or with characters that cannot be in a tag returns an empty list.
- **Create entry:** when no tag matches, the list holds one entry, `Create new tag <name>` (the typed name as a text node). Choosing it only completes the text; the tag is created when the task is saved. Typing the full word of an existing tag's prefix and a space also creates it on save: autocomplete never blocks a name.
- **Keyboard:** the list is a `role="listbox"` with `role="option"` entries and `aria-activedescendant`. Down and Up move the highlight; Enter or Tab accepts the highlighted entry (the typed token is replaced by `#` + the tag's display name + a space); Escape closes the list and does not close a dialog; Enter with nothing highlighted submits as usual. The browser asks for matches at most every 150 ms and ignores answers that arrive late (stale). Clicking an entry accepts it.
- **In the detail view** (TA001, TK004): the task's tags are shown as removable chips; a "+" button next to them opens the select list of the tags (the same list function with an empty prefix), whose last entry is the same `Create new tag <name>` for text typed in its field, also when other tags start with that text, because it is the only place there to make a new tag. The dialogs for views and events never offer it. Choosing a tag calls `add_task_tag`, removing one calls `remove_task_tag`.

## Showing tags

A tag is shown as its display name **without `#`** (owner), in a text node, in a link to its view in task rows and in the pane (`href` is built from the handle only), and as plain chips in the detail view and in the create form. Tag names are user-written text: conventions apply (no attribute, no `inner_html`, never in a URL). The `Create new tag <name>` line and the autocomplete entries are text nodes too.

The rest was chosen by the team:

- `#` stays where text is typed: a chosen suggestion completes the field to `#` + name, and the fields of templates and actions show the text as typed.
- Texts with tag words that are only listed (task templates, the create form's template menu, "Choose tasks", the tasks of a template in the create-event dialog) show the title followed by the tags. The question before a template is deleted shows only the title.
- A tag next to other text has a thin outline (`.task-tag`), so it can be told from the title. So does a pinned tag in the pane, because views and events are pinned in the same list.

## Sub tags (TA003)

A tag name may contain `/` to make a **sub tag**: `#åka-iväg/hemkomst` is a sub tag of `#åka-iväg` (owner). Owner decisions: only main tags are listed in the pane; the view of a tag shows its own tasks and the tasks of all its sub tags, with links to the sub tags above the list. Everything else here was chosen by the team.

- **Syntax:** a tag name is 1 to **3 segments** separated by single `/`; each segment is 1 to 30 allowed characters (letters, digits, `_`, `-`); the whole name is at most **60 characters**. A token with a leading, trailing or doubled `/` (`#/a`, `#a/`, `#a//b`) is not a tag token and stays plain text, like `#a.b`. A segment over 30 characters or a name over 60 is `tag_long`; a fourth segment is `tag_depth`. The same rules apply to `add_task_tag`, the views and events dialogs, templates and restore (all use the tag rule functions).
- **The parent** of `a/b/c` is `a/b`, whose parent is `a`. The **main tag** is the first segment. Creating a sub tag (resolve or create) also resolves or creates each missing ancestor, in the same locked transaction; the ancestors are not linked to the task. They count against the 100 tags and the 20 per minute (so a new `#a/b/c` can create 3 tags). Ancestors are found by `name_key`, so `#Work/x` reuses an existing `#work`. Each tag keeps its own display name.
- **Storage:** `tags.parent_id bigint null references tags(id) deferrable initially deferred` (no cascade: a tag with sub tags cannot be deleted, second layer), set for every sub tag and null for a main tag; the name checks become `char_length(name) between 1 and 60` and `name_key` up to 180; a check that `parent_id is null` exactly when the name has no `/`. New migration (append-only).
- **Orphan cleanup:** a tag is also kept while it has a sub tag. When a cleanup deletes a sub tag, its parent is checked again in the same transaction (up to the main tag).
- **Matching:** wherever tasks are matched by a tag (tag views, custom view tag conditions, event tags), the tag **includes its sub tags**: a task matches tag `T` when it has `T` or any tag whose `name_key` starts with `T.name_key || '/'`. The SQL stays fixed text with bound parameters; prefix matching uses `starts_with` (never `LIKE`). Listing a tag view, view or event that includes sub tags is bounded by the 100 tags.
- **Pane:** the Tags list shows **only main tags** (`parent_id is null`). Autocomplete (`search_tags`) lists every tag, sub tags included (a prefix `åka-iväg/` finds the sub tags).
- **Tag view:** above the list, a "Sub tags" line with a link to each descendant (full display name, sorted by `name_key`, text nodes, `href` from the handle). A sub tag's view also has a link to its parent ("in parent"). No line when there are none.
- **Rows and chips** show the full name (`åka-iväg/hemkomst`).
- **Create-form prefill** in a tag view: the viewed tag itself (unchanged rule).
- **Backup** (format version 1, unchanged shape): tag names may now contain `/`. Restore checks names with the new rules and **creates missing ancestors** of a sub tag (a hand-edited file may lack them), counted against the 100. A file with sub tags cannot be restored into an older version of the app.

## Renaming and deleting

TA004. "Rename" and "Delete" in the context menu of a tag ([deleting.md](deleting.md)) open a dialog that first reads where the tag is used (`get_tag_usage(tag)`, read-only).

- **Rename** (`rename_tag(tag, name)`): `name` is the tag's own part of the name, so a sub tag stays under its parent and a main tag stays a main tag. The names of all sub tags follow. The name rules apply to every changed name; another tag with the name is `tag_taken` (tags are not merged), the same name in another case is fine. Handle, links and pin stay.
- **Templates** and **actions** ([actions.md](actions.md)) keep tags as words ([templates.md](templates.md)), so a rename changes those words too; otherwise using them would bring the old tag back. A text that gets longer than 200 characters is `tag_template` and nothing is renamed.
- **Delete** (`delete_tag(tag, confirmed)`): the tag and all its sub tags are taken off the tasks and deleted; the tasks stay. There is no undo.
- **In use** (owner): the dialog lists every view, event and event template that uses the tag or a sub tag, and asks for confirmation. One with another tag, or a view with a date or window, is kept without the tag. One with nothing else to go by cannot exist, so it is deleted too, and the dialog says so.
- `confirmed` holds the handles of the sub tags, views, events and event templates the dialog said would be deleted. If anything else would go, nothing is written (`tag_confirm`) and the dialog shows the new list.
- The words in templates are left alone on delete: using the template creates the tag again.
- A parent that nothing uses any more is cleaned up as usual.
- **Undo of a deleted task** brings its tags back by handle, so a tag renamed meanwhile has its new name. A tag that went away with the task is created again under its old name.

## Errors

`tag_long` (a segment over 30 characters or a name over 60), `tag_depth` (more than 3 segments, TA003), `tag_name` (a name given to `add_task_tag` that is empty or has a character that is not allowed), `tag_count` (over 10 on a task or in a title), `tag_limit` (100 per instance), `tag_rate` (20 per minute), `tag_gone` (a tag handle that is malformed or unknown, with the same result in both cases), `tag_taken`, `tag_template` and `tag_confirm` (see "Renaming and deleting"), and the existing `title_*` codes. Texts go in `tasks/messages.rs`.
