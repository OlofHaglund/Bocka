//! Database tests for sub tags (TA003, `design/tags.md` "Sub tags"), against
//! `service::create`, `edit::update_title`, `tag_store`, `list::list`,
//! `view_store`, `event_store`, `delete` and the migration's constraints.
//! HTTP-level checks (rendering of the Sub tags line, `list_tasks`) are in
//! `http/sub_tags.rs`, restore in `backup/tests/sub_tags.rs`. Expected values are
//! the validation checks and abuse cases of `user-stories/TA003-Sub-Tags.md`.

use sqlx::PgPool;

use super::{
    NOW, add, bounded, complete_at, create_tagged, insert_tag, link, names_on, sorted_titles,
    tag_count, tag_handle, tag_names,
};
use crate::tasks::{
    api::{TagView, TaskList},
    custom_views::ViewForm,
    delete::{delete_task, undo_delete_task},
    edit::update_title,
    error::TaskError,
    event_store::create_event,
    events::EventForm,
    list::list,
    tag_store::{add_task_tag, remove_task_tag, search_tags},
    template_store::save_event_as_template,
    view_store::{create_view, delete_view},
    views::View,
};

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
async fn at_now(pool: &PgPool, view: View) -> TaskList {
    list(pool, view, "UTC", Some(NOW)).await.unwrap()
}

/// A task with the given tags (names, sub tags allowed) added through
/// `add_task_tag` with the database clock; returns (id, handle).
async fn tagged(pool: &PgPool, title: &str, tags: &[&str]) -> (i64, String) {
    let (id, h) = add(pool, title, None, None).await;
    for tag in tags {
        add_task_tag(pool, &h, tag, None).await.unwrap();
    }
    (id, h)
}

/// The parent's name of the tag named `name` (`None` for a main tag).
pub(super) async fn parent_of(pool: &PgPool, name: &str) -> Option<String> {
    sqlx::query_scalar(
        "SELECT p.name FROM tags g LEFT JOIN tags p ON p.id = g.parent_id WHERE g.name = $1",
    )
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Inserts `n` main tags named `{prefix}{i}` created an hour ago (outside the
/// rate window).
async fn seed_tags(pool: &PgPool, n: i64, prefix: &str) {
    sqlx::query(
        "INSERT INTO tags (name, name_key, created_at)
         SELECT $1 || g, lower($1 || g), now() - interval '1 hour'
           FROM generate_series(1, $2::bigint) AS g",
    )
    .bind(prefix)
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

/// Counts of (tasks, tags, links), to prove "nothing written".
async fn totals(pool: &PgPool) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM tasks), (SELECT count(*) FROM tags),
                (SELECT count(*) FROM task_tags)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The tag-table invariants of TA003: every sub tag's parent is the tag named by
/// its prefix (by key), every main tag has no parent, and no tag is left unused
/// without sub tags (the orphan cleanup ran). Returns the broken rows as text.
pub(super) async fn inconsistencies(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT g.name || ' parent=' || COALESCE(p.name, '-')
           FROM tags g LEFT JOIN tags p ON p.id = g.parent_id
          WHERE (strpos(g.name, '/') = 0 AND g.parent_id IS NOT NULL)
             OR (strpos(g.name, '/') > 0
                 AND (p.id IS NULL
                      OR p.name_key <> regexp_replace(g.name_key, '/[^/]*$', '')))
             OR (NOT EXISTS (SELECT 1 FROM task_tags tt WHERE tt.tag_id = g.id)
                 AND NOT EXISTS (SELECT 1 FROM view_tags vt WHERE vt.tag_id = g.id)
                 AND NOT EXISTS (SELECT 1 FROM event_tags et WHERE et.tag_id = g.id)
                 AND NOT EXISTS (SELECT 1 FROM event_template_tags x WHERE x.tag_id = g.id)
                 AND NOT EXISTS (SELECT 1 FROM tags s WHERE s.parent_id = g.id))",
    )
    .fetch_all(pool)
    .await
    .unwrap()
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
#[sqlx::test]
async fn a_sub_tag_creates_its_ancestors_and_links_only_itself(pool: PgPool) {
    let id = create_tagged(&pool, "x #a/b", "", None).await.unwrap();
    assert_eq!(tag_names(&pool).await, ["a", "a/b"]);
    let h = super::handle_of(&pool, id).await;
    assert_eq!(names_on(&pool, &h).await, ["a/b"]);
    assert_eq!(parent_of(&pool, "a").await, None);
    assert_eq!(parent_of(&pool, "a/b").await.as_deref(), Some("a"));
    // A new task with three levels creates only the missing one and links only it.
    let id = create_tagged(&pool, "y #a/b/c", "", None).await.unwrap();
    assert_eq!(tag_names(&pool).await, ["a", "a/b", "a/b/c"]);
    let h = super::handle_of(&pool, id).await;
    assert_eq!(names_on(&pool, &h).await, ["a/b/c"]);
    assert_eq!(parent_of(&pool, "a/b/c").await.as_deref(), Some("a/b"));
    // From nothing, `#p/q/r` creates three tags and one link.
    let before = totals(&pool).await;
    create_tagged(&pool, "z #p/q/r", "", None).await.unwrap();
    let after = totals(&pool).await;
    assert_eq!((after.1 - before.1, after.2 - before.2), (3, 1));
    assert!(inconsistencies(&pool).await.is_empty());
}

/// TA003: the same through `add_task_tag` and a title edit: ancestors are
/// created, only the named tag is linked.
#[sqlx::test]
async fn add_task_tag_and_title_edits_create_ancestors(pool: PgPool) {
    let (_, h) = add(&pool, "one", None, None).await;
    let tags = add_task_tag(&pool, &h, "åka-iväg/hemkomst", None)
        .await
        .unwrap();
    assert_eq!(names(&tags), ["åka-iväg/hemkomst"]);
    assert_eq!(tag_names(&pool).await, ["åka-iväg", "åka-iväg/hemkomst"]);
    let (_, h2) = add(&pool, "two", None, None).await;
    let detail = update_title(&pool, &h2, "two #m/n/o", None).await.unwrap();
    assert_eq!(detail.title, "two");
    assert_eq!(names_on(&pool, &h2).await, ["m/n/o"]);
    assert!(tag_names(&pool).await.contains(&"m/n".to_owned()));
    assert!(tag_names(&pool).await.contains(&"m".to_owned()));
    // Names that break the rules are refused before anything is written.
    let before = totals(&pool).await;
    for (name, want) in [
        ("a/b/c/d", "tag_depth"),
        ("a//b", "tag_name"),
        ("/a", "tag_name"),
        ("a/", "tag_name"),
        ("a\u{2215}b", "tag_name"),
    ] {
        let r = add_task_tag(&pool, &h, name, None).await;
        assert_eq!(code(&r), want, "{name:?}");
    }
    let r = add_task_tag(&pool, &h, &format!("a/{}", "s".repeat(31)), None).await;
    assert_eq!(code(&r), "tag_long");
    let r = update_title(&pool, &h, "x #a/b/c/d", None).await;
    assert_eq!(code(&r), "tag_depth");
    let r = create_tagged(&pool, "x #q/r/s/t", "", None).await;
    assert_eq!(code(&r), "tag_depth");
    assert_eq!(totals(&pool).await, before);
}

/// TA003, TA003-A2: with an existing `#A` the parent is reused and keeps its
/// display name; `#Work/x` reuses `#work`; `#ÅKA/x` after `#åka/x` makes no
/// second tag.
#[sqlx::test]
async fn an_existing_parent_is_reused_ignoring_case(pool: PgPool) {
    create_tagged(&pool, "first #A", "", None).await.unwrap();
    create_tagged(&pool, "second #a/b", "", None).await.unwrap();
    assert_eq!(tag_names(&pool).await, ["A", "a/b"]);
    assert_eq!(parent_of(&pool, "a/b").await.as_deref(), Some("A"));
    create_tagged(&pool, "third #work", "", None).await.unwrap();
    create_tagged(&pool, "fourth #Work/X", "", None)
        .await
        .unwrap();
    assert_eq!(parent_of(&pool, "Work/X").await.as_deref(), Some("work"));
    create_tagged(&pool, "fifth #åka/x", "", None)
        .await
        .unwrap();
    let (_, h) = add(&pool, "sixth", None, None).await;
    add_task_tag(&pool, &h, "ÅKA/X", None).await.unwrap();
    assert_eq!(names_on(&pool, &h).await, ["åka/x"]);
    let keys: i64 = sqlx::query_scalar("SELECT count(*) FROM tags WHERE name_key LIKE 'åka%'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(keys, 2, "åka and åka/x, nothing more");
    // A middle level of another spelling is reused too.
    create_tagged(&pool, "seventh #a/B/c", "", None)
        .await
        .unwrap();
    assert_eq!(parent_of(&pool, "a/B/c").await.as_deref(), Some("a/b"));
    assert!(inconsistencies(&pool).await.is_empty());
}

/// TA003, TA003-A4: the pane lists main tags only; `search_tags` finds sub tags
/// (`a/` lists them, case ignored).
#[sqlx::test]
async fn pane_lists_main_tags_and_search_finds_sub_tags(pool: PgPool) {
    tagged(&pool, "one", &["a/b/c", "a/d", "x/hidden", "z"]).await;
    let l = at_now(&pool, View::All).await;
    assert_eq!(names(&l.tags), ["a", "x", "z"]);
    assert!(l.sub_tags.is_empty() && l.parent_tag.is_none());
    let found = search_tags(&pool, "a/").await.unwrap();
    assert_eq!(names(&found), ["a/b", "a/b/c", "a/d"]);
    let found = search_tags(&pool, "A/B").await.unwrap();
    assert_eq!(names(&found), ["a/b", "a/b/c"]);
    let found = search_tags(&pool, "a").await.unwrap();
    assert_eq!(names(&found), ["a", "a/b", "a/b/c", "a/d"]);
    let found = search_tags(&pool, "x/h").await.unwrap();
    assert_eq!(names(&found), ["x/hidden"]);
    // Prefixes that cannot be part of a tag name find nothing.
    for prefix in ["a/b/c/", "a//", "a\u{2215}", "a%", "%", "_"] {
        let found = search_tags(&pool, prefix).await.unwrap();
        assert!(
            found.iter().all(|t| t.name.starts_with(prefix)),
            "{prefix:?}: {:?}",
            names(&found)
        );
    }
    assert!(search_tags(&pool, "a%").await.unwrap().is_empty());
    assert!(search_tags(&pool, "a/b/c/").await.unwrap().is_empty());
}

/// TA003, TA003-A3: the view of `a` shows the tasks of `a`, `a/b` and `a/b/c`
/// (active and completed today), not those of `ab`, `a_b`, `a%` or `a'`; it has
/// the Sub tags `a/b` and `a/b/c` and no parent. The view of `a/b` has the
/// parent `a`, the sub tag `a/b/c` and not the tasks of `a`. The view of `a/b/c`
/// has the parent `a/b` and no sub tags.
#[sqlx::test]
async fn tag_views_include_sub_tags_and_nothing_else(pool: PgPool) {
    tagged(&pool, "on a", &["a"]).await;
    tagged(&pool, "on a/b", &["a/b"]).await;
    tagged(&pool, "on a/b/c", &["a/b/c"]).await;
    tagged(&pool, "on ab", &["ab"]).await;
    tagged(&pool, "on ab/x", &["ab/x"]).await;
    tagged(&pool, "on a_b", &["a_b"]).await;
    tagged(&pool, "on A_B/c", &["a_b/c"]).await;
    // `%` and `'` are not tag characters: inserted directly, as hostile data.
    for name in ["a%", "a'"] {
        let (tag, _) = insert_tag(&pool, name).await;
        let (id, _) = add(&pool, &format!("on {name}"), None, None).await;
        link(&pool, id, tag).await;
    }
    let (done, _) = tagged(&pool, "done a/b", &["a/b"]).await;
    complete_at(&pool, done, "2026-11-08 08:00+00").await;
    let (done_ab, _) = tagged(&pool, "done ab", &["ab"]).await;
    complete_at(&pool, done_ab, "2026-11-08 08:00+00").await;

    let a = tag_handle(&pool, "a").await;
    let l = at_now(&pool, View::Tag(a.clone())).await;
    assert_eq!(l.view, format!("tag:{a}"));
    assert_eq!(sorted_titles(&l.active), ["on a", "on a/b", "on a/b/c"]);
    assert_eq!(sorted_titles(&l.completed), ["done a/b"]);
    assert_eq!(names(&l.sub_tags), ["a/b", "a/b/c"]);
    assert_eq!(l.parent_tag, None);
    // The prefill is the viewed tag itself (unchanged rule).
    assert_eq!(names(&l.prefill.tags), ["a"]);

    let ab_sub = tag_handle(&pool, "a/b").await;
    let l = at_now(&pool, View::Tag(ab_sub.clone())).await;
    assert_eq!(sorted_titles(&l.active), ["on a/b", "on a/b/c"]);
    assert_eq!(names(&l.sub_tags), ["a/b/c"]);
    assert_eq!(l.parent_tag.as_ref().map(|t| t.name.as_str()), Some("a"));
    assert_eq!(l.parent_tag.as_ref().map(|t| t.id.clone()), Some(a.clone()));
    assert_eq!(names(&l.prefill.tags), ["a/b"]);

    let abc = tag_handle(&pool, "a/b/c").await;
    let l = at_now(&pool, View::Tag(abc)).await;
    assert_eq!(sorted_titles(&l.active), ["on a/b/c"]);
    assert!(l.sub_tags.is_empty());
    assert_eq!(l.parent_tag.map(|t| t.id), Some(ab_sub));

    // `ab` is not under `a`, and `a` is not under `ab`.
    let ab = tag_handle(&pool, "ab").await;
    let l = at_now(&pool, View::Tag(ab)).await;
    assert_eq!(sorted_titles(&l.active), ["on ab", "on ab/x"]);
    assert_eq!(names(&l.sub_tags), ["ab/x"]);
    // `a_b` (with `_`, a LIKE wildcard) has only its own sub tag.
    let a_b = tag_handle(&pool, "a_b").await;
    let l = at_now(&pool, View::Tag(a_b)).await;
    assert_eq!(sorted_titles(&l.active), ["on A_B/c", "on a_b"]);
    assert_eq!(names(&l.sub_tags), ["a_b/c"]);
    // `a%` (a LIKE wildcard) matches only itself.
    let pct = tag_handle(&pool, "a%").await;
    let l = at_now(&pool, View::Tag(pct)).await;
    assert_eq!(sorted_titles(&l.active), ["on a%"]);
    assert!(l.sub_tags.is_empty());
    let quote = tag_handle(&pool, "a'").await;
    let l = at_now(&pool, View::Tag(quote)).await;
    assert_eq!(sorted_titles(&l.active), ["on a'"]);
    // The pane still lists main tags only.
    assert_eq!(names(&l.tags), ["a", "a%", "a'", "a_b", "ab"]);
}

/// TA003: the Sub tags line is sorted by key (ignoring case) and includes the
/// ancestors created on the way (`a/alpha` for `a/alpha/x`).
#[sqlx::test]
async fn sub_tags_are_sorted_by_key(pool: PgPool) {
    tagged(&pool, "t", &["a/Zed", "a/beta", "a/alpha/x", "a/Beta/y"]).await;
    let a = tag_handle(&pool, "a").await;
    let l = at_now(&pool, View::Tag(a)).await;
    assert_eq!(
        names(&l.sub_tags),
        ["a/alpha", "a/alpha/x", "a/beta", "a/Beta/y", "a/Zed"]
    );
    // Only tags in a tag view: other views have neither line.
    let l = at_now(&pool, View::Today).await;
    assert!(l.sub_tags.is_empty() && l.parent_tag.is_none());
}

/// TA003, TA003-A3: a custom view with tag `a` includes tasks of `a/b` and
/// `a/b/c` (mode all and any), never `ab` or `a_b`; with `all` over `a` and
/// `B`, a task needs a sub tag of `a` (or `a`) and `B`.
#[sqlx::test]
async fn custom_views_include_sub_tags(pool: PgPool) {
    tagged(&pool, "on a", &["a"]).await;
    tagged(&pool, "on a/b", &["a/b"]).await;
    tagged(&pool, "on a/b/c and B", &["a/b/c", "B"]).await;
    tagged(&pool, "on ab", &["ab"]).await;
    tagged(&pool, "on a_b", &["a_b"]).await;
    tagged(&pool, "on B", &["B"]).await;
    tagged(&pool, "on B/x", &["B/x"]).await;
    let a = tag_handle(&pool, "a").await;
    let b = tag_handle(&pool, "B").await;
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
            &pool,
            &view_form(name, mode, tags),
            Some(NOW - 100_000 + 61 * i as i64),
        )
        .await
        .unwrap();
        let l = at_now(&pool, View::Custom(v.id)).await;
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
/// tag in its task line (AS-67).
#[sqlx::test]
async fn events_include_sub_tags(pool: PgPool) {
    tagged(&pool, "on a", &["a"]).await;
    tagged(&pool, "on a/b", &["a/b"]).await;
    tagged(&pool, "on a/b/c", &["a/b/c"]).await;
    tagged(&pool, "on ab", &["ab"]).await;
    let (done, _) = tagged(&pool, "done a/b", &["a/b"]).await;
    complete_at(&pool, done, "2026-11-08 08:00+00").await;
    let a = tag_handle(&pool, "a").await;
    let ev = create_event(&pool, &event_form("Trip", &a), Some(NOW))
        .await
        .unwrap();
    let l = at_now(&pool, View::Event(ev.id.clone())).await;
    assert_eq!(sorted_titles(&l.active), ["on a", "on a/b", "on a/b/c"]);
    assert_eq!(sorted_titles(&l.completed), ["done a/b"]);
    // An event on a sub tag has that sub tag's family only.
    let ab = tag_handle(&pool, "a/b").await;
    let ev2 = create_event(&pool, &event_form("Leg", &ab), Some(NOW + 61))
        .await
        .unwrap();
    let l = at_now(&pool, View::Event(ev2.id)).await;
    assert_eq!(sorted_titles(&l.active), ["on a/b", "on a/b/c"]);
    // Save as template: one line per member; a sub tag stays in the line.
    let saved = save_event_as_template(&pool, &ev.id, Some(NOW + 200))
        .await
        .unwrap();
    let mut lines: Vec<&str> = saved.tasks.iter().map(|t| t.text.as_str()).collect();
    lines.sort_unstable();
    assert_eq!(lines, ["on a", "on a/b #a/b", "on a/b/c #a/b/c"]);
    assert_eq!(names(&saved.tags), ["a"]);
}

/// TA003-A1: removing the last task of `a/b` (and `a` has no task) deletes both;
/// `a/b/c` removes all three; deleting the task does the same.
#[sqlx::test]
async fn orphan_cleanup_walks_up_the_chain(pool: PgPool) {
    let (_, h) = tagged(&pool, "one", &["a/b"]).await;
    let ab = tag_handle(&pool, "a/b").await;
    remove_task_tag(&pool, &h, &ab).await.unwrap();
    assert!(tag_names(&pool).await.is_empty());
    add_task_tag(&pool, &h, "a/b/c", None).await.unwrap();
    assert_eq!(tag_count(&pool).await, 3);
    let abc = tag_handle(&pool, "a/b/c").await;
    remove_task_tag(&pool, &h, &abc).await.unwrap();
    assert!(tag_names(&pool).await.is_empty());
    // Deleting the last task does the same.
    add_task_tag(&pool, &h, "p/q/r", None).await.unwrap();
    delete_task(&pool, &h).await.unwrap();
    assert!(tag_names(&pool).await.is_empty());
}

/// TA003: the cleanup stops at a tag that is still used: by its own task, by a
/// sibling sub tag, by a custom view, by an event; and a parent with a sub tag is
/// never deleted when its own last link goes.
#[sqlx::test]
async fn orphan_cleanup_keeps_used_ancestors(pool: PgPool) {
    // `a` has its own task.
    let (_, ha) = tagged(&pool, "on a", &["a"]).await;
    let (_, h) = tagged(&pool, "sub", &["a/b"]).await;
    remove_task_tag(&pool, &h, &tag_handle(&pool, "a/b").await)
        .await
        .unwrap();
    assert_eq!(tag_names(&pool).await, ["a"]);
    // A sibling keeps the parent.
    add_task_tag(&pool, &h, "a/b", None).await.unwrap();
    add_task_tag(&pool, &h, "a/c", None).await.unwrap();
    remove_task_tag(&pool, &ha, &tag_handle(&pool, "a").await)
        .await
        .unwrap();
    assert_eq!(
        tag_names(&pool).await,
        ["a", "a/b", "a/c"],
        "a has sub tags"
    );
    remove_task_tag(&pool, &h, &tag_handle(&pool, "a/b").await)
        .await
        .unwrap();
    assert_eq!(tag_names(&pool).await, ["a", "a/c"]);
    remove_task_tag(&pool, &h, &tag_handle(&pool, "a/c").await)
        .await
        .unwrap();
    assert!(tag_names(&pool).await.is_empty());
    // A custom view on `a` keeps `a` when the last `a/b` goes.
    add_task_tag(&pool, &h, "a/b", None).await.unwrap();
    let a = tag_handle(&pool, "a").await;
    let v = create_view(&pool, &view_form("on a", "all", &a), None)
        .await
        .unwrap();
    remove_task_tag(&pool, &h, &tag_handle(&pool, "a/b").await)
        .await
        .unwrap();
    assert_eq!(tag_names(&pool).await, ["a"]);
    // Deleting the view frees it.
    delete_view(&pool, &v.id).await.unwrap();
    assert!(tag_names(&pool).await.is_empty());
    // An event on `x/y` keeps `x/y` and so `x`, after the task goes.
    add_task_tag(&pool, &h, "x/y/z", None).await.unwrap();
    let xy = tag_handle(&pool, "x/y").await;
    create_event(&pool, &event_form("E", &xy), Some(NOW))
        .await
        .unwrap();
    remove_task_tag(&pool, &h, &tag_handle(&pool, "x/y/z").await)
        .await
        .unwrap();
    assert_eq!(tag_names(&pool).await, ["x", "x/y"]);
    assert!(inconsistencies(&pool).await.is_empty());
}

/// TA003-A1: at 99 tags a task with `#x/y` (both new) is `tag_limit` and nothing
/// is written, by every writer; at 98 it works and ends at 100; with `x`
/// existing at 99, `#x/y` (one new) works.
#[sqlx::test]
async fn the_tag_limit_counts_ancestors(pool: PgPool) {
    let (_, h) = add(&pool, "task", None, None).await;
    seed_tags(&pool, 99, "old").await;
    let before = totals(&pool).await;
    let r = create_tagged(&pool, "new #x/y", "", None).await;
    assert_eq!(code(&r), "tag_limit");
    let r = add_task_tag(&pool, &h, "x/y", None).await;
    assert_eq!(code(&r), "tag_limit");
    let r = update_title(&pool, &h, "t #x/y", None).await;
    assert_eq!(code(&r), "tag_limit");
    assert_eq!(totals(&pool).await, before);
    // Over the limit by three, with the ancestors shared by two names.
    sqlx::query("DELETE FROM tags WHERE name IN ('old1', 'old2')")
        .execute(&pool)
        .await
        .unwrap();
    // 97 tags: `#p/q #p/r` is p, p/q, p/r = 3 new = 100; fine.
    create_tagged(&pool, "ok #p/q #p/r", "", None)
        .await
        .unwrap();
    assert_eq!(tag_count(&pool).await, 100);
    // Reuse at the limit still works, sub tags included.
    add_task_tag(&pool, &h, "P/Q", None).await.unwrap();
    // 99 with `x` existing: one new tag fits.
    sqlx::query("DELETE FROM tags WHERE name = 'old3'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tags SET name = 'x', name_key = 'x' WHERE name = 'old4'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(tag_count(&pool).await, 99);
    add_task_tag(&pool, &h, "x/y", None).await.unwrap();
    assert_eq!(tag_count(&pool).await, 100);
    assert_eq!(parent_of(&pool, "x/y").await.as_deref(), Some("x"));
}

/// TA003-A1: the 20 new tags per minute count ancestors: after 18, `#a/b/c` (3
/// new) is `tag_rate` with nothing written; `#a/b` (2 new) fits; later it works.
#[sqlx::test]
async fn the_tag_rate_counts_ancestors(pool: PgPool) {
    let mut tasks = Vec::new();
    for i in 0..3 {
        tasks.push(add(&pool, &format!("task {i}"), None, None).await.1);
    }
    for i in 0..18 {
        add_task_tag(&pool, &tasks[i / 9], &format!("r{i}"), Some(NOW))
            .await
            .unwrap();
    }
    let before = totals(&pool).await;
    let r = add_task_tag(&pool, &tasks[2], "a/b/c", Some(NOW)).await;
    assert_eq!(code(&r), "tag_rate");
    let r = update_title(&pool, &tasks[2], "x #a/b/c", Some(NOW + 10)).await;
    assert_eq!(code(&r), "tag_rate");
    // Two names sharing a new parent: a, a/x, a/y = 3 new.
    let r = update_title(&pool, &tasks[2], "x #a/x #a/y", Some(NOW + 10)).await;
    assert_eq!(code(&r), "tag_rate");
    assert_eq!(totals(&pool).await, before);
    add_task_tag(&pool, &tasks[2], "a/b", Some(NOW + 20))
        .await
        .unwrap();
    assert_eq!(tag_count(&pool).await, 20);
    // The ancestors' creation time is the same clock: out of the window later.
    add_task_tag(&pool, &tasks[2], "a/b/c", Some(NOW + 81))
        .await
        .unwrap();
}

/// TA003: ten sub tags on one task are the most (`tag_count` counts links, not
/// ancestors); an eleventh is `tag_count`.
#[sqlx::test]
async fn tags_per_task_count_links_not_ancestors(pool: PgPool) {
    let title = (0..10).fold("t".to_owned(), |s, i| format!("{s} #k/s{i}"));
    let id = create_tagged(&pool, &title, "", None).await.unwrap();
    let h = super::handle_of(&pool, id).await;
    assert_eq!(names_on(&pool, &h).await.len(), 10);
    assert_eq!(tag_count(&pool).await, 11);
    let r = add_task_tag(&pool, &h, "k/s10", None).await;
    assert_eq!(code(&r), "tag_count");
}

/// TA003-A5: the database refuses a sub tag without a parent, a main tag with a
/// parent, names over 60 characters, and deleting a parent that has a sub tag
/// (deferred foreign key, at commit).
#[sqlx::test]
async fn database_constraints_hold(pool: PgPool) {
    let insert = |name: &str, parent: Option<i64>| {
        let (pool, name) = (pool.clone(), name.to_owned());
        async move {
            sqlx::query("INSERT INTO tags (name, name_key, parent_id) VALUES ($1, lower($1), $2)")
                .bind(name)
                .bind(parent)
                .execute(&pool)
                .await
        }
    };
    let constraint = |r: Result<_, sqlx::Error>| match r {
        Err(sqlx::Error::Database(db)) => db.constraint().map(str::to_owned),
        other => panic!("not refused: {other:?}"),
    };
    assert_eq!(
        constraint(insert("a/b", None).await).as_deref(),
        Some("tags_parent_check")
    );
    let a = insert_tag(&pool, "a").await.0;
    assert_eq!(
        constraint(insert("b", Some(a)).await).as_deref(),
        Some("tags_parent_check")
    );
    assert!(insert("a/b", Some(a)).await.is_ok());
    assert!(
        constraint(insert("a/c", Some(i64::MAX)).await).is_some(),
        "unknown parent"
    );
    let long = format!("{}/b", "a".repeat(60));
    assert_eq!(
        constraint(insert(&long, Some(a)).await).as_deref(),
        Some("tags_name_check")
    );
    // Deleting a parent with a sub tag fails (at commit; deferred).
    let r = sqlx::query("DELETE FROM tags WHERE id = $1")
        .bind(a)
        .execute(&pool)
        .await;
    assert!(r.is_err(), "parent deleted under its sub tag");
    assert_eq!(tag_names(&pool).await, ["a", "a/b"]);
    // In one transaction, the chain may be deleted parent first.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("DELETE FROM tags WHERE name = 'a'")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("DELETE FROM tags WHERE name = 'a/b'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(tag_count(&pool).await, 0);
}

/// TA003-A5: concurrent add of `#a/b` to one task and removal of the last
/// `#a/c` from another, many times: no server error and the tables stay
/// consistent (every sub tag has its parent, no orphan).
#[sqlx::test]
async fn concurrent_add_and_remove_keep_the_tables_consistent(pool: PgPool) {
    let mut pairs = Vec::new();
    for i in 0..12 {
        let (_, adder) = add(&pool, &format!("adder {i}"), None, None).await;
        let (_, remover) = tagged(&pool, &format!("remover {i}"), &["a/c"]).await;
        pairs.push((adder, remover));
    }
    let results = bounded(async {
        let mut joins = Vec::new();
        for (adder, remover) in pairs.clone() {
            let p = pool.clone();
            joins.push(tokio::spawn(async move {
                add_task_tag(&p, &adder, "a/b", None).await.map(|_| ())
            }));
            let p = pool.clone();
            joins.push(tokio::spawn(async move {
                let handle: Option<String> =
                    sqlx::query_scalar("SELECT public_id::text FROM tags WHERE name = 'a/c'")
                        .fetch_optional(&p)
                        .await
                        .unwrap();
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
        inconsistencies(&pool).await.is_empty(),
        "{:?}",
        inconsistencies(&pool).await
    );
    let names = tag_names(&pool).await;
    assert!(names.contains(&"a".to_owned()) && names.contains(&"a/b".to_owned()));
    // Then all of a/b goes and the chain with it.
    for (adder, _) in &pairs {
        let ab = tag_handle(&pool, "a/b").await;
        remove_task_tag(&pool, adder, &ab).await.unwrap();
    }
    for (_, remover) in &pairs {
        if let Ok(ac) =
            sqlx::query_scalar::<_, String>("SELECT public_id::text FROM tags WHERE name = 'a/c'")
                .fetch_one(&pool)
                .await
        {
            remove_task_tag(&pool, remover, &ac).await.unwrap();
        }
    }
    assert!(tag_names(&pool).await.is_empty());
}

/// TA003-A5: deleting a task with `#a/b` while others add `#a/b/c`: no server
/// error and the tables stay consistent.
#[sqlx::test]
async fn concurrent_delete_and_deeper_add_are_consistent(pool: PgPool) {
    let mut doomed = Vec::new();
    let mut adders = Vec::new();
    for i in 0..10 {
        doomed.push(tagged(&pool, &format!("doomed {i}"), &["a/b"]).await.1);
        adders.push(add(&pool, &format!("adder {i}"), None, None).await.1);
    }
    let results = bounded(async {
        let mut joins = Vec::new();
        for (d, a) in doomed.iter().zip(&adders) {
            let (p, d) = (pool.clone(), d.clone());
            joins.push(tokio::spawn(async move {
                delete_task(&p, &d).await.map(|_| ())
            }));
            let (p, a) = (pool.clone(), a.clone());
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
    assert_eq!(tag_names(&pool).await, ["a", "a/b", "a/b/c"]);
    assert!(inconsistencies(&pool).await.is_empty());
}

/// TA003-A5: undo of a deleted task with `#a/b/c` after the chain was cleaned
/// up brings back the tag with its id and re-creates the missing ancestors; at
/// the tag limit the ancestors count and nothing is created.
#[sqlx::test]
async fn undo_recreates_missing_ancestors(pool: PgPool) {
    let (_, h) = tagged(&pool, "one", &["a/b/c"]).await;
    let old = tag_handle(&pool, "a/b/c").await;
    let token = delete_task(&pool, &h).await.unwrap();
    assert!(tag_names(&pool).await.is_empty());
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(tag_names(&pool).await, ["a", "a/b", "a/b/c"]);
    assert_eq!(tag_handle(&pool, "a/b/c").await, old, "same id");
    assert_eq!(names_on(&pool, &h).await, ["a/b/c"]);
    assert!(inconsistencies(&pool).await.is_empty());
    // An existing parent of another spelling is reused on undo.
    let token = delete_task(&pool, &h).await.unwrap();
    create_tagged(&pool, "other #A", "", None).await.unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(tag_names(&pool).await, ["A", "a/b", "a/b/c"]);
    assert_eq!(parent_of(&pool, "a/b").await.as_deref(), Some("A"));
    // At 98 tags, undo of `#p/q/r` needs three: tag_limit, nothing created.
    let (_, h2) = tagged(&pool, "two", &["p/q/r"]).await;
    let token = delete_task(&pool, &h2).await.unwrap();
    let have = tag_count(&pool).await;
    seed_tags(&pool, 98 - have, "old").await;
    let before = totals(&pool).await;
    let r = undo_delete_task(&pool, &token, None).await;
    assert_eq!(code(&r), "tag_limit");
    assert_eq!(totals(&pool).await, before);
}

/// TA003-A1, A2: random titles with slashes, dots, lookalikes and long runs
/// never give a server error, and the tables stay consistent.
#[sqlx::test]
async fn fuzzed_slash_titles_never_give_a_server_error(pool: PgPool) {
    let parts = [
        "a", "B", "åka", "/", "//", "#", "\u{2215}", "\u{FF0F}", ".", "..", "\\", "x_y", "-", " ",
    ];
    let (_, h) = add(&pool, "t", None, None).await;
    let mut seed: u64 = 0x5eed;
    for i in 0..300 {
        let mut title = format!("t{i} #");
        for _ in 0..(seed % 9 + 1) {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            title.push_str(parts[(seed >> 33) as usize % parts.len()]);
        }
        let r = update_title(&pool, &h, &title, Some(NOW + 61 * i)).await;
        let c = code(&r);
        assert!(
            matches!(c.as_str(), "ok" | "tag_long" | "tag_depth" | "tag_count"),
            "{title:?}: {c}"
        );
        for name in tag_names(&pool).await {
            assert!(
                crate::tasks::tags::validate_tag_name(&name).is_ok(),
                "{title:?} made {name:?}"
            );
        }
        if i % 5 == 4 {
            assert!(inconsistencies(&pool).await.is_empty(), "{title:?}");
            sqlx::query("DELETE FROM task_tags")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("DELETE FROM tags")
                .execute(&pool)
                .await
                .unwrap();
        }
    }
    assert!(inconsistencies(&pool).await.is_empty());
}

/// TA003: a task with both `a` and `a/b` is listed once in the view of `a`, in a
/// custom view and in an event on `a`.
#[sqlx::test]
async fn a_task_with_a_tag_and_its_sub_tag_is_listed_once(pool: PgPool) {
    tagged(&pool, "both", &["a", "a/b", "a/b/c"]).await;
    let a = tag_handle(&pool, "a").await;
    let l = at_now(&pool, View::Tag(a.clone())).await;
    assert_eq!(sorted_titles(&l.active), ["both"]);
    let v = create_view(&pool, &view_form("v", "any", &a), Some(NOW))
        .await
        .unwrap();
    let l = at_now(&pool, View::Custom(v.id)).await;
    assert_eq!(sorted_titles(&l.active), ["both"]);
    let ev = create_event(&pool, &event_form("E", &a), Some(NOW + 61))
        .await
        .unwrap();
    let l = at_now(&pool, View::Event(ev.id)).await;
    assert_eq!(sorted_titles(&l.active), ["both"]);
}

/// TA003 ("the same rules apply to ... templates"): a task template with a
/// sub tag is saved and its use creates the ancestors; `#a/b/c/d` is
/// `tag_depth` and nothing is written.
#[sqlx::test]
async fn task_templates_follow_the_sub_tag_rules(pool: PgPool) {
    use crate::tasks::{template_store as ts, templates::TaskTemplateForm};
    let form = |text| TaskTemplateForm {
        text,
        ..Default::default()
    };
    let r = ts::save_task_template(&pool, "", &form("x #a/b/c/d"), Some(NOW)).await;
    assert_eq!(code(&r), "tag_depth");
    let long = format!("x #a/{}", "s".repeat(31));
    let r = ts::save_task_template(&pool, "", &form(&long), Some(NOW)).await;
    assert_eq!(code(&r), "tag_long");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM task_templates")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    let saved = ts::save_task_template(&pool, "", &form("Pack #trip/day1"), Some(NOW))
        .await
        .unwrap();
    let id = ts::create_task_from_template(&pool, &saved.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let h = super::handle_of(&pool, id).await;
    assert_eq!(names_on(&pool, &h).await, ["trip/day1"]);
    assert_eq!(tag_names(&pool).await, ["trip", "trip/day1"]);
    assert_eq!(parent_of(&pool, "trip/day1").await.as_deref(), Some("trip"));
}
