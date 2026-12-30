//! Tests for sub tags (TA003, `design/tags.md` "Sub tags").
//! HTTP-level checks (rendering of the Sub tags line, `list_tasks`) are in
//! `http/sub_tags.rs`, restore in `backup/tests/sub_tags.rs`. Expected values are
//! the validation checks and abuse cases of `user-stories/TA003-Sub-Tags.md`.

use super::{
    NOW, add,
    app::{
        add_task_tag, create_event, create_task_from_template, create_view, delete_task,
        delete_view, list, remove_task_tag, save_event_as_template, save_task_template,
        search_tags, undo_delete_task, update_title,
    },
    bounded, complete_at, create_tagged, insert_tag, link, names_on, sorted_titles, tag_count,
    tag_handle, tag_names,
};
use crate::auth::tests::data::{edit_rows, edit_tasks, look, remove_rows, tags};
use crate::tasks::tags::name_key;
use crate::{
    storage::file::Storage,
    tasks::{
        api::{TagView, TaskList},
        custom_views::ViewForm,
        error::TaskError,
        events::EventForm,
        views::View,
    },
};
use std::collections::BTreeSet;

/// The error code of a result, `"ok"` for success.
fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// The names of a list of tags, in the order given.
fn names(tags: &[TagView]) -> Vec<&str> {
    tags.iter().map(|t| t.name.as_str()).collect()
}

/// Lists `view` at [`NOW`] in zone `UTC`.
async fn at_now(storage: &Storage, view: View) -> TaskList {
    list(storage, view, "UTC", Some(NOW)).await.unwrap()
}

/// A task with the given tags (names, sub tags allowed) added through
/// `add_task_tag` with the real clock; returns the handle.
async fn tagged(storage: &Storage, title: &str, tags: &[&str]) -> String {
    let h = add(storage, title, None, None).await;
    for tag in tags {
        add_task_tag(storage, &h, tag, None).await.unwrap();
    }
    h
}

/// The parent's name of the tag named `name` (`None` for a main tag).
pub(super) async fn parent_of(storage: &Storage, name: &str) -> Option<String> {
    let id = tag_handle(storage, name).await;
    let parent = look(storage, move |book| book.parent_tag(&id));
    parent.await.map(|tag| tag.name)
}

/// Inserts `n` main tags named `{prefix}{i}` created an hour ago (outside the
/// rate window).
async fn seed_tags(storage: &Storage, n: i64, prefix: &str) {
    super::tags::seed_tags(storage, n, prefix).await;
}

/// Counts of (tasks, tags, links), to prove "nothing written".
async fn totals(storage: &Storage) -> (usize, usize, usize) {
    look(storage, |book| {
        let links = book.tasks.iter().map(|(_, task)| task.tags.len()).sum();
        (book.tasks.len(), book.tags.len(), links)
    })
    .await
}

/// The tag-table invariants of TA003: every sub tag's parent is the tag named by
/// its prefix (by key), every main tag has no parent, and no tag is left unused
/// without sub tags (the orphan cleanup ran). Returns the broken rows as text.
pub(super) async fn inconsistencies(storage: &Storage) -> Vec<String> {
    look(storage, |book| {
        let mut wrong = Vec::new();
        let used: BTreeSet<&String> = (book.tasks.iter().flat_map(|(_, row)| &row.tags))
            .chain(book.views.iter().flat_map(|(_, row)| &row.tags))
            .chain(book.events.iter().flat_map(|(_, row)| &row.tags))
            .chain(book.event_templates.iter().flat_map(|(_, row)| &row.tags))
            .collect();
        for id in &used {
            if book.tags.get(id).is_none() {
                wrong.push(format!("{id} is used and missing"));
            }
        }
        for (id, tag) in book.tags.iter() {
            let key = tag.key();
            let start = format!("{key}/");
            let has_sub_tag = book.tags.iter().any(|(_, t)| t.key().starts_with(&start));
            if !used.contains(&id.to_owned()) && !has_sub_tag {
                wrong.push(format!("{} is not used", tag.name));
            }
            let parent = key.rsplit_once('/').map(|(parent, _)| parent);
            if parent.is_some_and(|parent| book.tag_by_key(parent).is_none()) {
                wrong.push(format!("{} has no parent", tag.name));
            }
        }
        wrong
    })
    .await
}

/// A custom view form with a name, a mode and tag handles.
fn view_form<'a>(name: &'a str, mode: &'a str, tags: &'a str) -> ViewForm<'a> {
    ViewForm {
        name,
        match_mode: mode,
        tags,
        start_from: "",
        start_to: "",
        due_from: "",
        due_to: "",
        window_basis: "",
        window_days: "",
    }
}

/// An event form over 2026-12-01..05 with tag handles and no pauses.
fn event_form<'a>(name: &'a str, tags: &'a str) -> EventForm<'a> {
    EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags,
        pauses: "",
    }
}

/// TA003: creating a task with `#a/b` creates `a` and `a/b` and links only `a/b`;
/// `#a/b/c` creates the third level under `a/b`; `parent_id` follows the chain.
#[tokio::test]
async fn a_sub_tag_creates_its_ancestors_and_links_only_itself() {
    let storage = Storage::in_memory();
    let id = create_tagged(&storage, "x #a/b", "", None).await.unwrap();
    assert_eq!(tag_names(&storage).await, ["a", "a/b"]);
    let h = id;
    assert_eq!(names_on(&storage, &h).await, ["a/b"]);
    assert_eq!(parent_of(&storage, "a").await, None);
    assert_eq!(parent_of(&storage, "a/b").await.as_deref(), Some("a"));
    // A new task with three levels creates only the missing one and links only it.
    let id = create_tagged(&storage, "y #a/b/c", "", None).await.unwrap();
    assert_eq!(tag_names(&storage).await, ["a", "a/b", "a/b/c"]);
    let h = id;
    assert_eq!(names_on(&storage, &h).await, ["a/b/c"]);
    assert_eq!(parent_of(&storage, "a/b/c").await.as_deref(), Some("a/b"));
    // From nothing, `#p/q/r` creates three tags and one link.
    let before = totals(&storage).await;
    create_tagged(&storage, "z #p/q/r", "", None).await.unwrap();
    let after = totals(&storage).await;
    assert_eq!((after.1 - before.1, after.2 - before.2), (3, 1));
    assert!(inconsistencies(&storage).await.is_empty());
}

/// TA003: the same through `add_task_tag` and a title edit: ancestors are
/// created, only the named tag is linked.
#[tokio::test]
async fn add_task_tag_and_title_edits_create_ancestors() {
    let storage = Storage::in_memory();
    let h = add(&storage, "one", None, None).await;
    let tags = add_task_tag(&storage, &h, "åka-iväg/hemkomst", None)
        .await
        .unwrap();
    assert_eq!(names(&tags), ["åka-iväg/hemkomst"]);
    assert_eq!(tag_names(&storage).await, ["åka-iväg", "åka-iväg/hemkomst"]);
    let h2 = add(&storage, "two", None, None).await;
    let detail = update_title(&storage, &h2, "two #m/n/o", None)
        .await
        .unwrap();
    assert_eq!(detail.title, "two");
    assert_eq!(names_on(&storage, &h2).await, ["m/n/o"]);
    assert!(tag_names(&storage).await.contains(&"m/n".to_owned()));
    assert!(tag_names(&storage).await.contains(&"m".to_owned()));
    // Names that break the rules are refused before anything is written.
    let before = totals(&storage).await;
    for (name, want) in [
        ("a/b/c/d", "tag_depth"),
        ("a//b", "tag_name"),
        ("/a", "tag_name"),
        ("a/", "tag_name"),
        ("a\u{2215}b", "tag_name"),
    ] {
        let r = add_task_tag(&storage, &h, name, None).await;
        assert_eq!(code(&r), want, "{name:?}");
    }
    let r = add_task_tag(&storage, &h, &format!("a/{}", "s".repeat(31)), None).await;
    assert_eq!(code(&r), "tag_long");
    let r = update_title(&storage, &h, "x #a/b/c/d", None).await;
    assert_eq!(code(&r), "tag_depth");
    let r = create_tagged(&storage, "x #q/r/s/t", "", None).await;
    assert_eq!(code(&r), "tag_depth");
    assert_eq!(totals(&storage).await, before);
}

/// TA003, TA003-A2: with an existing `#A` the parent is reused and keeps its
/// display name; `#Work/x` reuses `#work`; `#ÅKA/x` after `#åka/x` makes no
/// second tag.
#[tokio::test]
async fn an_existing_parent_is_reused_ignoring_case() {
    let storage = Storage::in_memory();
    create_tagged(&storage, "first #A", "", None).await.unwrap();
    create_tagged(&storage, "second #a/b", "", None)
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await, ["A", "a/b"]);
    assert_eq!(parent_of(&storage, "a/b").await.as_deref(), Some("A"));
    create_tagged(&storage, "third #work", "", None)
        .await
        .unwrap();
    create_tagged(&storage, "fourth #Work/X", "", None)
        .await
        .unwrap();
    assert_eq!(parent_of(&storage, "Work/X").await.as_deref(), Some("work"));
    create_tagged(&storage, "fifth #åka/x", "", None)
        .await
        .unwrap();
    let h = add(&storage, "sixth", None, None).await;
    add_task_tag(&storage, &h, "ÅKA/X", None).await.unwrap();
    assert_eq!(names_on(&storage, &h).await, ["åka/x"]);
    let names = tag_names(&storage).await;
    let keys = names
        .iter()
        .filter(|name| name_key(name).starts_with("åka"));
    assert_eq!(keys.count(), 2, "åka and åka/x, nothing more");
    // A middle level of another spelling is reused too.
    create_tagged(&storage, "seventh #a/B/c", "", None)
        .await
        .unwrap();
    assert_eq!(parent_of(&storage, "a/B/c").await.as_deref(), Some("a/b"));
    assert!(inconsistencies(&storage).await.is_empty());
}

/// TA003, TA003-A4: the pane lists main tags only; `search_tags` finds sub tags
/// (`a/` lists them, case ignored).
#[tokio::test]
async fn pane_lists_main_tags_and_search_finds_sub_tags() {
    let storage = Storage::in_memory();
    tagged(&storage, "one", &["a/b/c", "a/d", "x/hidden", "z"]).await;
    let l = at_now(&storage, View::All).await;
    assert_eq!(names(&l.tags), ["a", "x", "z"]);
    assert!(l.sub_tags.is_empty() && l.parent_tag.is_none());
    let found = search_tags(&storage, "a/").await.unwrap();
    assert_eq!(names(&found), ["a/b", "a/b/c", "a/d"]);
    let found = search_tags(&storage, "A/B").await.unwrap();
    assert_eq!(names(&found), ["a/b", "a/b/c"]);
    let found = search_tags(&storage, "a").await.unwrap();
    assert_eq!(names(&found), ["a", "a/b", "a/b/c", "a/d"]);
    let found = search_tags(&storage, "x/h").await.unwrap();
    assert_eq!(names(&found), ["x/hidden"]);
    // Prefixes that cannot be part of a tag name find nothing.
    for prefix in ["a/b/c/", "a//", "a\u{2215}", "a%", "%", "_"] {
        let found = search_tags(&storage, prefix).await.unwrap();
        assert!(
            found.iter().all(|t| t.name.starts_with(prefix)),
            "{prefix:?}: {:?}",
            names(&found)
        );
    }
    assert!(search_tags(&storage, "a%").await.unwrap().is_empty());
    assert!(search_tags(&storage, "a/b/c/").await.unwrap().is_empty());
}

/// TA003, TA003-A3: the view of `a` shows the tasks of `a`, `a/b` and `a/b/c`
/// (active and completed today), not those of `ab`, `a_b`, `a%` or `a'`; it has
/// the Sub tags `a/b` and `a/b/c` and no parent. The view of `a/b` has the
/// parent `a`, the sub tag `a/b/c` and not the tasks of `a`. The view of `a/b/c`
/// has the parent `a/b` and no sub tags.
#[tokio::test]
async fn tag_views_include_sub_tags_and_nothing_else() {
    let storage = Storage::in_memory();
    tagged(&storage, "on a", &["a"]).await;
    tagged(&storage, "on a/b", &["a/b"]).await;
    tagged(&storage, "on a/b/c", &["a/b/c"]).await;
    tagged(&storage, "on ab", &["ab"]).await;
    tagged(&storage, "on ab/x", &["ab/x"]).await;
    tagged(&storage, "on a_b", &["a_b"]).await;
    tagged(&storage, "on A_B/c", &["a_b/c"]).await;
    // `%` and `'` are not tag characters: inserted directly, as hostile data.
    for name in ["a%", "a'"] {
        let tag = insert_tag(&storage, name).await;
        let id = add(&storage, &format!("on {name}"), None, None).await;
        link(&storage, id, tag).await;
    }
    let done = tagged(&storage, "done a/b", &["a/b"]).await;
    complete_at(&storage, done, "2026-11-08 08:00+00").await;
    let done_ab = tagged(&storage, "done ab", &["ab"]).await;
    complete_at(&storage, done_ab, "2026-11-08 08:00+00").await;

    let a = tag_handle(&storage, "a").await;
    let l = at_now(&storage, View::Tag(a.clone())).await;
    assert_eq!(l.view, format!("tag:{a}"));
    assert_eq!(sorted_titles(&l.active), ["on a", "on a/b", "on a/b/c"]);
    assert_eq!(sorted_titles(&l.completed), ["done a/b"]);
    assert_eq!(names(&l.sub_tags), ["a/b", "a/b/c"]);
    assert_eq!(l.parent_tag, None);
    // The prefill is the viewed tag itself (unchanged rule).
    assert_eq!(names(&l.prefill.tags), ["a"]);

    let ab_sub = tag_handle(&storage, "a/b").await;
    let l = at_now(&storage, View::Tag(ab_sub.clone())).await;
    assert_eq!(sorted_titles(&l.active), ["on a/b", "on a/b/c"]);
    assert_eq!(names(&l.sub_tags), ["a/b/c"]);
    assert_eq!(l.parent_tag.as_ref().map(|t| t.name.as_str()), Some("a"));
    assert_eq!(l.parent_tag.as_ref().map(|t| t.id.clone()), Some(a.clone()));
    assert_eq!(names(&l.prefill.tags), ["a/b"]);

    let abc = tag_handle(&storage, "a/b/c").await;
    let l = at_now(&storage, View::Tag(abc)).await;
    assert_eq!(sorted_titles(&l.active), ["on a/b/c"]);
    assert!(l.sub_tags.is_empty());
    assert_eq!(l.parent_tag.map(|t| t.id), Some(ab_sub));

    // `ab` is not under `a`, and `a` is not under `ab`.
    let ab = tag_handle(&storage, "ab").await;
    let l = at_now(&storage, View::Tag(ab)).await;
    assert_eq!(sorted_titles(&l.active), ["on ab", "on ab/x"]);
    assert_eq!(names(&l.sub_tags), ["ab/x"]);
    // `a_b` (with `_`, a LIKE wildcard) has only its own sub tag.
    let a_b = tag_handle(&storage, "a_b").await;
    let l = at_now(&storage, View::Tag(a_b)).await;
    assert_eq!(sorted_titles(&l.active), ["on A_B/c", "on a_b"]);
    assert_eq!(names(&l.sub_tags), ["a_b/c"]);
    // `a%` (a LIKE wildcard) matches only itself.
    let pct = tag_handle(&storage, "a%").await;
    let l = at_now(&storage, View::Tag(pct)).await;
    assert_eq!(sorted_titles(&l.active), ["on a%"]);
    assert!(l.sub_tags.is_empty());
    let quote = tag_handle(&storage, "a'").await;
    let l = at_now(&storage, View::Tag(quote)).await;
    assert_eq!(sorted_titles(&l.active), ["on a'"]);
    // The pane still lists main tags only.
    assert_eq!(names(&l.tags), ["a", "a%", "a'", "a_b", "ab"]);
}

/// TA003: the Sub tags line is sorted by key (ignoring case) and includes the
/// ancestors created on the way (`a/alpha` for `a/alpha/x`).
#[tokio::test]
async fn sub_tags_are_sorted_by_key() {
    let storage = Storage::in_memory();
    tagged(&storage, "t", &["a/Zed", "a/beta", "a/alpha/x", "a/Beta/y"]).await;
    let a = tag_handle(&storage, "a").await;
    let l = at_now(&storage, View::Tag(a)).await;
    assert_eq!(
        names(&l.sub_tags),
        ["a/alpha", "a/alpha/x", "a/beta", "a/Beta/y", "a/Zed"]
    );
    // Only tags in a tag view: other views have neither line.
    let l = at_now(&storage, View::Today).await;
    assert!(l.sub_tags.is_empty() && l.parent_tag.is_none());
}

/// TA003, TA003-A3: a custom view with tag `a` includes tasks of `a/b` and
/// `a/b/c` (mode all and any), never `ab` or `a_b`; with `all` over `a` and
/// `B`, a task needs a sub tag of `a` (or `a`) and `B`.
#[tokio::test]
async fn custom_views_include_sub_tags() {
    let storage = Storage::in_memory();
    tagged(&storage, "on a", &["a"]).await;
    tagged(&storage, "on a/b", &["a/b"]).await;
    tagged(&storage, "on a/b/c and B", &["a/b/c", "B"]).await;
    tagged(&storage, "on ab", &["ab"]).await;
    tagged(&storage, "on a_b", &["a_b"]).await;
    tagged(&storage, "on B", &["B"]).await;
    tagged(&storage, "on B/x", &["B/x"]).await;
    let a = tag_handle(&storage, "a").await;
    let b = tag_handle(&storage, "B").await;
    let both = format!("{a} {b}");
    let mut out = Vec::new();
    for (i, (name, mode, tags)) in [
        ("all a", "all", a.as_str()),
        ("any a", "any", a.as_str()),
        ("all a B", "all", both.as_str()),
        ("any a B", "any", both.as_str()),
    ]
    .into_iter()
    .enumerate()
    {
        let v = create_view(
            &storage,
            &view_form(name, mode, tags),
            Some(NOW - 100_000 + 61 * i as i64),
        )
        .await
        .unwrap();
        let l = at_now(&storage, View::Custom(v.id)).await;
        out.push(
            sorted_titles(&l.active)
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(out[0], ["on a", "on a/b", "on a/b/c and B"]);
    assert_eq!(out[1], ["on a", "on a/b", "on a/b/c and B"]);
    assert_eq!(out[2], ["on a/b/c and B"]);
    assert_eq!(
        out[3],
        ["on B", "on B/x", "on a", "on a/b", "on a/b/c and B"]
    );
}

/// TA003, TA003-A3: an event with tag `a` includes tasks of `a/b` (and their
/// completed-today rows), never `ab`; "Save as template" keeps a member's sub
/// tag in its task line.
#[tokio::test]
async fn events_include_sub_tags() {
    let storage = Storage::in_memory();
    tagged(&storage, "on a", &["a"]).await;
    tagged(&storage, "on a/b", &["a/b"]).await;
    tagged(&storage, "on a/b/c", &["a/b/c"]).await;
    tagged(&storage, "on ab", &["ab"]).await;
    let done = tagged(&storage, "done a/b", &["a/b"]).await;
    complete_at(&storage, done, "2026-11-08 08:00+00").await;
    let a = tag_handle(&storage, "a").await;
    let ev = create_event(&storage, &event_form("Trip", &a), Some(NOW))
        .await
        .unwrap();
    let l = at_now(&storage, View::Event(ev.id.clone())).await;
    assert_eq!(sorted_titles(&l.active), ["on a", "on a/b", "on a/b/c"]);
    assert_eq!(sorted_titles(&l.completed), ["done a/b"]);
    // An event on a sub tag has that sub tag's family only.
    let ab = tag_handle(&storage, "a/b").await;
    let ev2 = create_event(&storage, &event_form("Leg", &ab), Some(NOW + 61))
        .await
        .unwrap();
    let l = at_now(&storage, View::Event(ev2.id)).await;
    assert_eq!(sorted_titles(&l.active), ["on a/b", "on a/b/c"]);
    // Save as template: one line per member; a sub tag stays in the line.
    let saved = save_event_as_template(&storage, &ev.id, Some(NOW + 200))
        .await
        .unwrap();
    let mut lines: Vec<&str> = saved.tasks.iter().map(|t| t.text.as_str()).collect();
    lines.sort_unstable();
    assert_eq!(lines, ["on a", "on a/b #a/b", "on a/b/c #a/b/c"]);
    assert_eq!(names(&saved.tags), ["a"]);
}

/// TA003-A1: removing the last task of `a/b` (and `a` has no task) deletes both;
/// `a/b/c` removes all three; deleting the task does the same.
#[tokio::test]
async fn orphan_cleanup_walks_up_the_chain() {
    let storage = Storage::in_memory();
    let h = tagged(&storage, "one", &["a/b"]).await;
    let ab = tag_handle(&storage, "a/b").await;
    remove_task_tag(&storage, &h, &ab).await.unwrap();
    assert!(tag_names(&storage).await.is_empty());
    add_task_tag(&storage, &h, "a/b/c", None).await.unwrap();
    assert_eq!(tag_count(&storage).await, 3);
    let abc = tag_handle(&storage, "a/b/c").await;
    remove_task_tag(&storage, &h, &abc).await.unwrap();
    assert!(tag_names(&storage).await.is_empty());
    // Deleting the last task does the same.
    add_task_tag(&storage, &h, "p/q/r", None).await.unwrap();
    delete_task(&storage, &h).await.unwrap();
    assert!(tag_names(&storage).await.is_empty());
}

/// TA003: the cleanup stops at a tag that is still used: by its own task, by a
/// sibling sub tag, by a custom view, by an event; and a parent with a sub tag is
/// never deleted when its own last link goes.
#[tokio::test]
async fn orphan_cleanup_keeps_used_ancestors() {
    let storage = Storage::in_memory();
    // `a` has its own task.
    let ha = tagged(&storage, "on a", &["a"]).await;
    let h = tagged(&storage, "sub", &["a/b"]).await;
    remove_task_tag(&storage, &h, &tag_handle(&storage, "a/b").await)
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await, ["a"]);
    // A sibling keeps the parent.
    add_task_tag(&storage, &h, "a/b", None).await.unwrap();
    add_task_tag(&storage, &h, "a/c", None).await.unwrap();
    remove_task_tag(&storage, &ha, &tag_handle(&storage, "a").await)
        .await
        .unwrap();
    assert_eq!(
        tag_names(&storage).await,
        ["a", "a/b", "a/c"],
        "a has sub tags"
    );
    remove_task_tag(&storage, &h, &tag_handle(&storage, "a/b").await)
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await, ["a", "a/c"]);
    remove_task_tag(&storage, &h, &tag_handle(&storage, "a/c").await)
        .await
        .unwrap();
    assert!(tag_names(&storage).await.is_empty());
    // A custom view on `a` keeps `a` when the last `a/b` goes.
    add_task_tag(&storage, &h, "a/b", None).await.unwrap();
    let a = tag_handle(&storage, "a").await;
    let v = create_view(&storage, &view_form("on a", "all", &a), None)
        .await
        .unwrap();
    remove_task_tag(&storage, &h, &tag_handle(&storage, "a/b").await)
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await, ["a"]);
    // Deleting the view frees it.
    delete_view(&storage, &v.id).await.unwrap();
    assert!(tag_names(&storage).await.is_empty());
    // An event on `x/y` keeps `x/y` and so `x`, after the task goes.
    add_task_tag(&storage, &h, "x/y/z", None).await.unwrap();
    let xy = tag_handle(&storage, "x/y").await;
    create_event(&storage, &event_form("E", &xy), Some(NOW))
        .await
        .unwrap();
    remove_task_tag(&storage, &h, &tag_handle(&storage, "x/y/z").await)
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await, ["x", "x/y"]);
    assert!(inconsistencies(&storage).await.is_empty());
}

/// TA003-A1: at 99 tags a task with `#x/y` (both new) is `tag_limit` and nothing
/// is written, by every writer; at 98 it works and ends at 100; with `x`
/// existing at 99, `#x/y` (one new) works.
#[tokio::test]
async fn the_tag_limit_counts_ancestors() {
    let storage = Storage::in_memory();
    let h = add(&storage, "task", None, None).await;
    seed_tags(&storage, 99, "old").await;
    let before = totals(&storage).await;
    let r = create_tagged(&storage, "new #x/y", "", None).await;
    assert_eq!(code(&r), "tag_limit");
    let r = add_task_tag(&storage, &h, "x/y", None).await;
    assert_eq!(code(&r), "tag_limit");
    let r = update_title(&storage, &h, "t #x/y", None).await;
    assert_eq!(code(&r), "tag_limit");
    assert_eq!(totals(&storage).await, before);
    // Over the limit by three, with the ancestors shared by two names.
    remove_rows(
        &storage,
        |book| &mut book.tags,
        |t| ["old1", "old2"].contains(&&*t.name),
    )
    .await;
    // 97 tags: `#p/q #p/r` is p, p/q, p/r = 3 new = 100; fine.
    create_tagged(&storage, "ok #p/q #p/r", "", None)
        .await
        .unwrap();
    assert_eq!(tag_count(&storage).await, 100);
    // Reuse at the limit still works, sub tags included.
    add_task_tag(&storage, &h, "P/Q", None).await.unwrap();
    // 99 with `x` existing: one new tag fits.
    remove_rows(&storage, |book| &mut book.tags, |tag| tag.name == "old3").await;
    edit_rows(
        &storage,
        |book| &mut book.tags,
        |tag| {
            if tag.name == "old4" {
                tag.name = "x".into();
            }
        },
    )
    .await;
    assert_eq!(tag_count(&storage).await, 99);
    add_task_tag(&storage, &h, "x/y", None).await.unwrap();
    assert_eq!(tag_count(&storage).await, 100);
    assert_eq!(parent_of(&storage, "x/y").await.as_deref(), Some("x"));
}

/// TA003-A1: the 20 new tags per minute count ancestors: after 18, `#a/b/c` (3
/// new) is `tag_rate` with nothing written; `#a/b` (2 new) fits; later it works.
#[tokio::test]
async fn the_tag_rate_counts_ancestors() {
    let storage = Storage::in_memory();
    let mut tasks = Vec::new();
    for i in 0..3 {
        tasks.push(add(&storage, &format!("task {i}"), None, None).await);
    }
    for i in 0..18 {
        add_task_tag(&storage, &tasks[i / 9], &format!("r{i}"), Some(NOW))
            .await
            .unwrap();
    }
    let before = totals(&storage).await;
    let r = add_task_tag(&storage, &tasks[2], "a/b/c", Some(NOW)).await;
    assert_eq!(code(&r), "tag_rate");
    let r = update_title(&storage, &tasks[2], "x #a/b/c", Some(NOW + 10)).await;
    assert_eq!(code(&r), "tag_rate");
    // Two names sharing a new parent: a, a/x, a/y = 3 new.
    let r = update_title(&storage, &tasks[2], "x #a/x #a/y", Some(NOW + 10)).await;
    assert_eq!(code(&r), "tag_rate");
    assert_eq!(totals(&storage).await, before);
    add_task_tag(&storage, &tasks[2], "a/b", Some(NOW + 20))
        .await
        .unwrap();
    assert_eq!(tag_count(&storage).await, 20);
    // The ancestors' creation time is the same clock: out of the window later.
    add_task_tag(&storage, &tasks[2], "a/b/c", Some(NOW + 81))
        .await
        .unwrap();
}

/// TA003: ten sub tags on one task are the most (`tag_count` counts links, not
/// ancestors); an eleventh is `tag_count`.
#[tokio::test]
async fn tags_per_task_count_links_not_ancestors() {
    let storage = Storage::in_memory();
    let title = (0..10).fold("t".to_owned(), |s, i| format!("{s} #k/s{i}"));
    let id = create_tagged(&storage, &title, "", None).await.unwrap();
    let h = id;
    assert_eq!(names_on(&storage, &h).await.len(), 10);
    assert_eq!(tag_count(&storage).await, 11);
    let r = add_task_tag(&storage, &h, "k/s10", None).await;
    assert_eq!(code(&r), "tag_count");
}

/// TA003-A5: concurrent add of `#a/b` to one task and removal of the last
/// `#a/c` from another, many times: no server error and the tables stay
/// consistent (every sub tag has its parent, no orphan).
#[tokio::test]
async fn concurrent_add_and_remove_keep_the_tables_consistent() {
    let storage = Storage::in_memory();
    let mut pairs = Vec::new();
    for i in 0..12 {
        let adder = add(&storage, &format!("adder {i}"), None, None).await;
        let remover = tagged(&storage, &format!("remover {i}"), &["a/c"]).await;
        pairs.push((adder, remover));
    }
    let results = bounded(async {
        let mut joins = Vec::new();
        for (adder, remover) in pairs.clone() {
            let p = storage.clone();
            joins.push(tokio::spawn(async move {
                add_task_tag(&p, &adder, "a/b", None).await.map(|_| ())
            }));
            let p = storage.clone();
            joins.push(tokio::spawn(async move {
                let handle = tags(&p).await.remove("a/c");
                match handle {
                    Some(tag) => remove_task_tag(&p, &remover, &tag).await.map(|_| ()),
                    None => Ok(()),
                }
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert!(matches!(code(r).as_str(), "ok" | "tag_gone"), "{}", code(r));
    }
    assert!(
        inconsistencies(&storage).await.is_empty(),
        "{:?}",
        inconsistencies(&storage).await
    );
    let names = tag_names(&storage).await;
    assert!(names.contains(&"a".to_owned()) && names.contains(&"a/b".to_owned()));
    // Then all of a/b goes and the chain with it.
    for (adder, _) in &pairs {
        let ab = tag_handle(&storage, "a/b").await;
        remove_task_tag(&storage, adder, &ab).await.unwrap();
    }
    for (_, remover) in &pairs {
        if let Some(ac) = tags(&storage).await.remove("a/c") {
            remove_task_tag(&storage, remover, &ac).await.unwrap();
        }
    }
    assert!(tag_names(&storage).await.is_empty());
}

/// TA003-A5: deleting a task with `#a/b` while others add `#a/b/c`: no server
/// error and the tables stay consistent.
#[tokio::test]
async fn concurrent_delete_and_deeper_add_are_consistent() {
    let storage = Storage::in_memory();
    let mut doomed = Vec::new();
    let mut adders = Vec::new();
    for i in 0..10 {
        doomed.push(tagged(&storage, &format!("doomed {i}"), &["a/b"]).await);
        adders.push(add(&storage, &format!("adder {i}"), None, None).await);
    }
    let results = bounded(async {
        let mut joins = Vec::new();
        for (d, a) in doomed.iter().zip(&adders) {
            let (p, d) = (storage.clone(), d.clone());
            joins.push(tokio::spawn(async move {
                delete_task(&p, &d).await.map(|_| ())
            }));
            let (p, a) = (storage.clone(), a.clone());
            joins.push(tokio::spawn(async move {
                add_task_tag(&p, &a, "a/b/c", None).await.map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert_eq!(code(r), "ok");
    }
    assert_eq!(tag_names(&storage).await, ["a", "a/b", "a/b/c"]);
    assert!(inconsistencies(&storage).await.is_empty());
}

/// TA003-A5: undo of a deleted task with `#a/b/c` after the chain was cleaned
/// up brings back the tag with its id and re-creates the missing ancestors; at
/// the tag limit the ancestors count and nothing is created.
#[tokio::test]
async fn undo_recreates_missing_ancestors() {
    let storage = Storage::in_memory();
    let h = tagged(&storage, "one", &["a/b/c"]).await;
    let old = tag_handle(&storage, "a/b/c").await;
    let token = delete_task(&storage, &h).await.unwrap();
    assert!(tag_names(&storage).await.is_empty());
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(tag_names(&storage).await, ["a", "a/b", "a/b/c"]);
    assert_eq!(tag_handle(&storage, "a/b/c").await, old, "same id");
    assert_eq!(names_on(&storage, &h).await, ["a/b/c"]);
    assert!(inconsistencies(&storage).await.is_empty());
    // An existing parent of another spelling is reused on undo.
    let token = delete_task(&storage, &h).await.unwrap();
    create_tagged(&storage, "other #A", "", None).await.unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(tag_names(&storage).await, ["A", "a/b", "a/b/c"]);
    assert_eq!(parent_of(&storage, "a/b").await.as_deref(), Some("A"));
    // At 98 tags, undo of `#p/q/r` needs three: tag_limit, nothing created.
    let h2 = tagged(&storage, "two", &["p/q/r"]).await;
    let token = delete_task(&storage, &h2).await.unwrap();
    let have = tag_count(&storage).await;
    seed_tags(&storage, 98 - have as i64, "old").await;
    let before = totals(&storage).await;
    let r = undo_delete_task(&storage, &token, None).await;
    assert_eq!(code(&r), "tag_limit");
    assert_eq!(totals(&storage).await, before);
}

/// TA003-A1, A2: random titles with slashes, dots, lookalikes and long runs
/// never give a server error, and the tables stay consistent.
#[tokio::test]
async fn fuzzed_slash_titles_never_give_a_server_error() {
    let storage = Storage::in_memory();
    let parts = [
        "a", "B", "åka", "/", "//", "#", "\u{2215}", "\u{FF0F}", ".", "..", "\\", "x_y", "-", " ",
    ];
    let h = add(&storage, "t", None, None).await;
    let mut seed: u64 = 0x5eed;
    for i in 0..300 {
        let mut title = format!("t{i} #");
        for _ in 0..(seed % 9 + 1) {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            title.push_str(parts[(seed >> 33) as usize % parts.len()]);
        }
        let r = update_title(&storage, &h, &title, Some(NOW + 61 * i)).await;
        let c = code(&r);
        assert!(
            matches!(c.as_str(), "ok" | "tag_long" | "tag_depth" | "tag_count"),
            "{title:?}: {c}"
        );
        for name in tag_names(&storage).await {
            assert!(
                crate::tasks::tags::validate_tag_name(&name).is_ok(),
                "{title:?} made {name:?}"
            );
        }
        if i % 5 == 4 {
            assert!(inconsistencies(&storage).await.is_empty(), "{title:?}");
            edit_tasks(&storage, |task| task.tags.clear()).await;
            remove_rows(&storage, |book| &mut book.tags, |_| true).await;
        }
    }
    assert!(inconsistencies(&storage).await.is_empty());
}

/// TA003: a task with both `a` and `a/b` is listed once in the view of `a`, in a
/// custom view and in an event on `a`.
#[tokio::test]
async fn a_task_with_a_tag_and_its_sub_tag_is_listed_once() {
    let storage = Storage::in_memory();
    tagged(&storage, "both", &["a", "a/b", "a/b/c"]).await;
    let a = tag_handle(&storage, "a").await;
    let l = at_now(&storage, View::Tag(a.clone())).await;
    assert_eq!(sorted_titles(&l.active), ["both"]);
    let v = create_view(&storage, &view_form("v", "any", &a), Some(NOW))
        .await
        .unwrap();
    let l = at_now(&storage, View::Custom(v.id)).await;
    assert_eq!(sorted_titles(&l.active), ["both"]);
    let ev = create_event(&storage, &event_form("E", &a), Some(NOW + 61))
        .await
        .unwrap();
    let l = at_now(&storage, View::Event(ev.id)).await;
    assert_eq!(sorted_titles(&l.active), ["both"]);
}

/// TA003 ("the same rules apply to ... templates"): a task template with a
/// sub tag is saved and its use creates the ancestors; `#a/b/c/d` is
/// `tag_depth` and nothing is written.
#[tokio::test]
async fn task_templates_follow_the_sub_tag_rules() {
    let storage = Storage::in_memory();
    use crate::tasks::templates::TaskTemplateForm;
    let form = |text| TaskTemplateForm {
        text,
        ..Default::default()
    };
    let r = save_task_template(&storage, "", &form("x #a/b/c/d"), Some(NOW)).await;
    assert_eq!(code(&r), "tag_depth");
    let long = format!("x #a/{}", "s".repeat(31));
    let r = save_task_template(&storage, "", &form(&long), Some(NOW)).await;
    assert_eq!(code(&r), "tag_long");
    let n = look(&storage, |book| book.task_templates.len()).await;
    assert_eq!(n, 0);
    let saved = save_task_template(&storage, "", &form("Pack #trip/day1"), Some(NOW))
        .await
        .unwrap();
    let id = create_task_from_template(&storage, &saved.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let h = id;
    assert_eq!(names_on(&storage, &h).await, ["trip/day1"]);
    assert_eq!(tag_names(&storage).await, ["trip", "trip/day1"]);
    assert_eq!(
        parent_of(&storage, "trip/day1").await.as_deref(),
        Some("trip")
    );
}
