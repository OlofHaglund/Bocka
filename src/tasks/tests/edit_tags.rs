//! Database tests for renaming and deleting tags (TA004), against `tag_edit`. Expected
//! values are the validation checks and abuse cases of `user-stories/TA004-Edit-Tags.md`
//! and `design/tags.md` "Renaming and deleting". HTTP-level checks (session, Origin,
//! status codes, headers, rendering) are in `http/edit_tags.rs`, the words in a text in
//! `tags_unit.rs`, backups in `backup/tests/edit_tags.rs`.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, bounded, complete_at, create_tagged, names_on, sorted_titles,
    sub_tags::{inconsistencies, parent_of},
    tag_handle, tag_names,
    templates::{et, save_et, save_tt, tt},
    views::{active, base, code, mk, task},
};
use crate::tasks::{
    api::PinnedItem,
    custom_views::ViewForm,
    delete::{delete_task, undo_delete_task},
    event_store::create_event,
    events::EventForm,
    list::list,
    pin_store::set_pinned,
    tag_api::{TagUsage, TagUser, TagUserKind},
    tag_edit::{delete_tag, rename_tag, tag_usage},
    tags::name_key,
    template_store,
    templates::TaskTemplateForm,
    view_store::{create_view, get_view},
    views::View,
};

/// Every row of the task area as text, to prove that nothing was written.
async fn everything(pool: &PgPool) -> String {
    sqlx::query_scalar(
        "SELECT string_agg(place || row, E'\\n' ORDER BY place, row) FROM (
            SELECT 'tags' AS place, to_jsonb(t)::text AS row FROM tags t
            UNION ALL SELECT 'task_tags', to_jsonb(t)::text FROM task_tags t
            UNION ALL SELECT 'tasks', to_jsonb(t)::text FROM tasks t
            UNION ALL SELECT 'views', to_jsonb(t)::text FROM views t
            UNION ALL SELECT 'view_tags', to_jsonb(t)::text FROM view_tags t
            UNION ALL SELECT 'events', to_jsonb(t)::text FROM events t
            UNION ALL SELECT 'event_tags', to_jsonb(t)::text FROM event_tags t
            UNION ALL SELECT 'templates', to_jsonb(t)::text FROM event_templates t
            UNION ALL SELECT 'template_tags', to_jsonb(t)::text FROM event_template_tags t
            UNION ALL SELECT 'lines', to_jsonb(t)::text FROM event_template_tasks t
            UNION ALL SELECT 'task_templates', to_jsonb(t)::text FROM task_templates t
            UNION ALL SELECT 'subtasks', to_jsonb(t)::text FROM task_template_subtasks t
         ) x",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Asserts the rules every rename and delete has to keep: sub tags hang under the tag
/// their name says, no tag is unused, `name_key` is the lowercase name, and no view is
/// without a condition, no event or event template without a tag.
async fn assert_consistent(pool: &PgPool) {
    assert_eq!(inconsistencies(pool).await, Vec::<String>::new());
    let keys: Vec<(String, String)> = sqlx::query_as("SELECT name, name_key FROM tags")
        .fetch_all(pool)
        .await
        .unwrap();
    for (name, key) in keys {
        assert_eq!(key, name_key(&name), "{name}");
    }
    let empty: Vec<String> = sqlx::query_scalar(
        "SELECT 'view ' || name FROM views v
          WHERE start_from IS NULL AND start_to IS NULL AND due_from IS NULL
            AND due_to IS NULL AND window_basis IS NULL
            AND NOT EXISTS (SELECT 1 FROM view_tags t WHERE t.view_id = v.id)
         UNION ALL SELECT 'event ' || name FROM events e
          WHERE NOT EXISTS (SELECT 1 FROM event_tags t WHERE t.event_id = e.id)
         UNION ALL SELECT 'template ' || name FROM event_templates e
          WHERE NOT EXISTS (SELECT 1 FROM event_template_tags t WHERE t.template_id = e.id)",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(empty, Vec::<String>::new());
}

/// An event over 2026-12-01..05 with tag handles; `k` keeps the creations apart.
async fn event(pool: &PgPool, name: &str, tags: &str, k: i64) -> String {
    let form = EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags,
        pauses: "",
    };
    create_event(pool, &form, Some(NOW + 100 * k))
        .await
        .unwrap()
        .id
}

/// An event template with tag handles and one task line.
async fn template(pool: &PgPool, name: &str, tags: &str) -> String {
    save_et(pool, et(name, "5", tags, "", "1\tPack"))
        .await
        .unwrap()
        .id
}

/// A view whose only conditions are tags.
async fn tag_view(pool: &PgPool, name: &str, tags: &str) -> String {
    mk(pool, &ViewForm { tags, ..base(name) }).await
}

/// The names of the views, events and event templates, as `view x`, sorted.
async fn users_left(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT u FROM (SELECT 'view ' || name AS u FROM views
                        UNION ALL SELECT 'event ' || name FROM events
                        UNION ALL SELECT 'template ' || name FROM event_templates) x ORDER BY u",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The texts of the task templates, their subtasks and the event template lines, sorted.
async fn texts(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT text FROM (SELECT text FROM task_templates
                           UNION ALL SELECT text FROM task_template_subtasks
                           UNION ALL SELECT text FROM event_template_tasks) x
          ORDER BY text COLLATE \"C\"",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The names of the pinned entries, which must all be tags.
fn pinned_tags(pinned: &[PinnedItem]) -> Vec<&str> {
    pinned
        .iter()
        .map(|item| match item {
            PinnedItem::Tag(tag) => tag.name.as_str(),
            other => panic!("not a tag: {other:?}"),
        })
        .collect()
}

/// What the dialog sends as `confirmed` for what it was shown.
fn confirmation(usage: &TagUsage) -> String {
    let subs = usage.sub_tags.iter().map(|tag| tag.id.as_str());
    let users = usage.deleted.iter().map(|user| user.id.as_str());
    subs.chain(users).collect::<Vec<_>>().join(" ")
}

/// Deletes the tag like the dialog does: read, then confirm what was shown.
async fn delete_confirmed(pool: &PgPool, handle: &str) -> Vec<String> {
    let usage = tag_usage(pool, handle).await.unwrap();
    delete_tag(pool, handle, &confirmation(&usage))
        .await
        .unwrap()
}

/// A list of users as (kind, name).
fn shown(users: &[TagUser]) -> Vec<(TagUserKind, &str)> {
    users.iter().map(|u| (u.kind, u.name.as_str())).collect()
}

/// TA004: a rename shows on tasks, views and events; handle, pin and links stay; the sub
/// tags at both levels follow and are still found through the tag.
#[sqlx::test]
async fn a_rename_shows_everywhere_and_sub_tags_follow(pool: PgPool) {
    let (_, main) = task(&pool, "main", None, None, &["work"]).await;
    let (_, mail) = task(&pool, "mail", None, None, &["work/Mail"]).await;
    let (_, deep) = task(&pool, "deep", None, None, &["work/Mail/old"]).await;
    let (_, other) = task(&pool, "other", None, None, &["workshop/x"]).await;
    let work = tag_handle(&pool, "work").await;
    let old = tag_handle(&pool, "work/Mail/old").await;
    let view = tag_view(&pool, "V", &work).await;
    let trip = event(&pool, "E", &work, 1).await;
    template(&pool, "T", &work).await;
    set_pinned(&pool, &View::Tag(work.clone()), true)
        .await
        .unwrap();
    let rows = "SELECT string_agg(concat_ws(' ', id, public_id, parent_id, pinned_at, created_at),
                       ',' ORDER BY id) FROM tags";
    let before: String = sqlx::query_scalar(rows).fetch_one(&pool).await.unwrap();

    rename_tag(&pool, &work, "  Job ").await.unwrap();

    let after: String = sqlx::query_scalar(rows).fetch_one(&pool).await.unwrap();
    assert_eq!(after, before, "only the names change");
    assert_consistent(&pool).await;
    assert_eq!(names_on(&pool, &main).await, ["Job"]);
    assert_eq!(names_on(&pool, &mail).await, ["Job/Mail"]);
    assert_eq!(names_on(&pool, &deep).await, ["Job/Mail/old"]);
    assert_eq!(names_on(&pool, &other).await, ["workshop/x"]);
    assert_eq!(tag_handle(&pool, "Job").await, work);
    assert_eq!(tag_handle(&pool, "Job/Mail/old").await, old);
    assert_eq!(get_view(&pool, &view).await.unwrap().tags[0].name, "Job");
    for shown in [
        View::Tag(work.clone()),
        View::Custom(view),
        View::Event(trip),
    ] {
        let l = list(&pool, shown, "UTC", Some(NOW)).await.unwrap();
        assert_eq!(sorted_titles(&l.active), ["deep", "mail", "main"]);
        assert_eq!(pinned_tags(&l.pinned), ["Job"]);
        let pane: Vec<&str> = l.tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(pane, ["Job", "workshop"]);
    }
    let usage = tag_usage(&pool, &work).await.unwrap();
    let subs: Vec<&str> = usage.sub_tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        (usage.name.as_str(), subs),
        ("Job", vec!["Job/Mail", "Job/Mail/old"])
    );
}

/// TA004: renaming a sub tag changes its own part only: the parent stays, and its own
/// sub tags follow.
#[sqlx::test]
async fn renaming_a_sub_tag_keeps_its_parent(pool: PgPool) {
    task(&pool, "t", None, None, &["Work/mail/old", "Work/home"]).await;
    rename_tag(&pool, &tag_handle(&pool, "Work/mail").await, "post")
        .await
        .unwrap();
    assert_eq!(
        tag_names(&pool).await.len(),
        4,
        "no tag was added or removed"
    );
    assert_eq!(parent_of(&pool, "Work/post").await.as_deref(), Some("Work"));
    assert_eq!(
        parent_of(&pool, "Work/post/old").await.as_deref(),
        Some("Work/post")
    );
    rename_tag(&pool, &tag_handle(&pool, "Work/post/old").await, "new")
        .await
        .unwrap();
    assert_eq!(
        parent_of(&pool, "Work/post/new").await.as_deref(),
        Some("Work/post")
    );
    assert_consistent(&pool).await;
}

/// TA004: the same name in another case (or exactly the same) is no conflict, also with
/// letters outside ASCII; the tag is still found in any case.
#[sqlx::test]
async fn another_case_of_the_same_name_works(pool: PgPool) {
    let (_, row) = task(&pool, "t", None, None, &["wörk/mail"]).await;
    let tag = tag_handle(&pool, "wörk").await;
    for name in ["WÖRK", "WÖRK", "Wörk"] {
        rename_tag(&pool, &tag, name).await.unwrap();
        assert_eq!(names_on(&pool, &row).await, [format!("{name}/mail")]);
        assert_consistent(&pool).await;
    }
    create_tagged(&pool, "x #wöRK/MAIL", "", Some(NOW))
        .await
        .unwrap();
    assert_eq!(tag_names(&pool).await.len(), 2);
}

/// TA004-A3: an empty name, characters that are not allowed, `/`, a name that is too long
/// (also only for a sub tag) and a taken name are refused and change nothing.
#[sqlx::test]
async fn refused_names_change_nothing(pool: PgPool) {
    let c27 = "c".repeat(27);
    let deep = format!("a/{}/{c27}", "b".repeat(30));
    task(
        &pool,
        "t",
        None,
        None,
        &[&deep, "work/mail", "work/home", "Home", "åsa"],
    )
    .await;
    save_tt(&pool, tt("x #work #a", "", "")).await.unwrap();
    let before = everything(&pool).await;
    let (n30, n31, n61) = ("n".repeat(30), "n".repeat(31), "n".repeat(61));
    let split = format!("x/{n30}");
    for (tag, name, want) in [
        ("work", "", "tag_name"),
        ("work", " \t ", "tag_name"),
        ("work", "two words", "tag_name"),
        ("work", "#job", "tag_name"),
        ("work", "job!", "tag_name"),
        ("work", "a\0b", "tag_name"),
        ("work", "<b>", "tag_name"),
        ("work", "zero\u{200b}width", "tag_name"),
        ("work", "job/x", "tag_name"),
        ("work", "/", "tag_name"),
        ("work", "/job", "tag_name"),
        ("work", "job/", "tag_name"),
        ("work/mail", "x/y", "tag_name"),
        ("work/mail", &split, "tag_name"),
        ("work", &n31, "tag_long"),
        ("work", &n61, "tag_long"),
        ("work/mail", &n31, "tag_long"),
        // `a/b{30}/c{27}` has 60 characters: one more is too long for the sub tag only.
        ("a", "aa", "tag_long"),
        ("work", "home", "tag_taken"),
        ("work", "HOME", "tag_taken"),
        ("work", "ÅSA", "tag_taken"),
        ("work/mail", "Home", "tag_taken"),
    ] {
        let handle = tag_handle(&pool, tag).await;
        let result = rename_tag(&pool, &handle, name).await;
        assert_eq!(code(&result), want, "{tag} -> {name:?}");
        assert_eq!(everything(&pool).await, before, "{tag} -> {name:?}");
    }
}

/// TA004: a name of 30 characters is accepted, and one only a sub tag has is free.
#[sqlx::test]
async fn the_longest_name_and_a_sub_tags_name_are_accepted(pool: PgPool) {
    task(&pool, "t", None, None, &["work/mail", "home"]).await;
    let name = "n".repeat(30);
    rename_tag(&pool, &tag_handle(&pool, "work").await, &name)
        .await
        .unwrap();
    rename_tag(&pool, &tag_handle(&pool, "home").await, "mail")
        .await
        .unwrap();
    let mut want = vec!["mail".to_owned(), format!("{name}/mail"), name];
    want.sort();
    assert_eq!(tag_names(&pool).await, want);
    assert_consistent(&pool).await;
}

/// TA004-A3: two tags renamed to one name (in two cases) at the same time: one wins, the
/// other is `tag_taken` and keeps its names.
#[sqlx::test]
async fn simultaneous_renames_to_one_name_have_one_winner(pool: PgPool) {
    task(&pool, "t", None, None, &["one/x", "two/x"]).await;
    let one = tag_handle(&pool, "one").await;
    let two = tag_handle(&pool, "two").await;
    for round in 0..5 {
        let (low, up) = (format!("same{round}"), format!("SAME{round}"));
        let (r1, r2) = bounded(async {
            tokio::join!(rename_tag(&pool, &one, &low), rename_tag(&pool, &two, &up))
        })
        .await;
        let mut codes = [code(&r1), code(&r2)];
        codes.sort();
        assert_eq!(codes, ["ok", "tag_taken"], "{round}");
        assert_consistent(&pool).await;
        assert_eq!(tag_names(&pool).await.len(), 4);
    }
}

/// TA004: the words of the tag and its sub tags change in task templates and event
/// template tasks, similar words do not; using the template then gives the renamed tag.
#[sqlx::test]
async fn a_rename_changes_the_words_in_templates(pool: PgPool) {
    task(&pool, "t", None, None, &["work/mail"]).await;
    let used = save_tt(&pool, tt("Reply #WORK/Mail  #home", "", ""))
        .await
        .unwrap();
    save_tt(&pool, tt("a#work b #workshop #home/work #work,", "", ""))
        .await
        .unwrap();
    let tag = tag_handle(&pool, "work").await;
    save_et(
        &pool,
        et("T", "5", &tag, "", "1\tPack #work\nbefore\t2\tNone"),
    )
    .await
    .unwrap();

    // Its line has the same position as the first one of the other template.
    template(&pool, "T2", &tag).await;

    rename_tag(&pool, &tag, "Job").await.unwrap();

    assert_eq!(
        texts(&pool).await,
        [
            "None",
            "Pack",
            "Pack #Job",
            "Reply #Job/Mail  #home",
            "a#work b #workshop #home/work #work,"
        ]
    );
    let id = template_store::create_task_from_template(&pool, &used.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let handle = super::handle_of(&pool, id).await;
    assert_eq!(names_on(&pool, &handle).await, ["Job/mail", "home"]);
    assert_eq!(tag_names(&pool).await, ["Job", "Job/mail", "home"]);

    // A sub tag alone: the words of its parent stay.
    rename_tag(&pool, &tag_handle(&pool, "Job/mail").await, "post")
        .await
        .unwrap();
    let after = texts(&pool).await;
    assert!(after.contains(&"Reply #Job/post  #home".to_owned()));
    assert!(after.contains(&"Pack #Job".to_owned()));
}

/// TA004-A3: a template text may get 200 characters long; over that, in a task template or
/// in an event template task, the rename is `tag_template` and nothing changes, also not
/// the texts before it.
#[sqlx::test]
async fn a_template_text_that_gets_too_long_stops_the_rename(pool: PgPool) {
    task(&pool, "t", None, None, &["work/mail"]).await;
    let tag = tag_handle(&pool, "work").await;
    save_tt(&pool, tt("short #work", "", "")).await.unwrap();
    // 200 characters in all with the tag `work1`.
    let long = format!("{} #work", "x".repeat(193));
    let task_template = save_tt(&pool, tt(&long, "", "")).await.unwrap();
    let before = everything(&pool).await;
    let result = rename_tag(&pool, &tag, "work12").await;
    assert_eq!(code(&result), "tag_template");
    assert_eq!(everything(&pool).await, before);
    rename_tag(&pool, &tag, "work1").await.unwrap();
    assert!(texts(&pool).await.contains(&format!("{long}1")));

    template_store::delete_template(&pool, &task_template.id)
        .await
        .unwrap();
    save_et(&pool, et("T", "5", &tag, "", &format!("1\t{long}1")))
        .await
        .unwrap();
    let before = everything(&pool).await;
    let result = rename_tag(&pool, &tag, "work12").await;
    assert_eq!(code(&result), "tag_template");
    assert_eq!(everything(&pool).await, before);
}

/// TA004, TK015: the words change in the subtasks of a task template too, each in its own
/// place, and similar words do not; using the template then gives the renamed tags.
#[sqlx::test]
async fn a_rename_changes_the_words_in_template_subtasks(pool: PgPool) {
    task(&pool, "t", None, None, &["work/mail"]).await;
    let form = TaskTemplateForm {
        subtasks: "None\nSend #WORK/Mail\nSort #work #workshop\nx#work",
        ..tt("Reply", "", "")
    };
    let used = save_tt(&pool, form).await.unwrap();
    // Its first subtask has the same position as the first one of the other template.
    let form = TaskTemplateForm {
        subtasks: "Call #work",
        ..tt("Other", "", "")
    };
    save_tt(&pool, form).await.unwrap();

    rename_tag(&pool, &tag_handle(&pool, "work").await, "Job")
        .await
        .unwrap();

    let list = template_store::list(&pool).await.unwrap();
    let subtasks: Vec<&[String]> = list.tasks.iter().map(|t| t.subtasks.as_slice()).collect();
    assert_eq!(
        subtasks,
        [
            &["Call #Job".to_owned()][..],
            &[
                "None".to_owned(),
                "Send #Job/Mail".to_owned(),
                "Sort #Job #workshop".to_owned(),
                "x#work".to_owned(),
            ],
        ]
    );
    template_store::create_task_from_template(&pool, &used.id, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(tag_names(&pool).await, ["Job", "Job/mail", "workshop"]);
}

/// TA004-A3, TK015: only the text of a subtask gets too long: the rename is `tag_template`
/// and nothing changes, also not the texts before it. At 200 characters it is accepted.
#[sqlx::test]
async fn a_template_subtask_that_gets_too_long_stops_the_rename(pool: PgPool) {
    task(&pool, "t", None, None, &["work/mail"]).await;
    let tag = tag_handle(&pool, "work").await;
    let long = format!("{} #work", "x".repeat(193));
    let subtasks = format!("short #work\n{long}");
    let form = TaskTemplateForm {
        subtasks: &subtasks,
        ..tt("text #work", "", "")
    };
    save_tt(&pool, form).await.unwrap();
    let before = everything(&pool).await;
    let result = rename_tag(&pool, &tag, "work12").await;
    assert_eq!(code(&result), "tag_template");
    assert_eq!(everything(&pool).await, before);
    rename_tag(&pool, &tag, "work1").await.unwrap();
    let expected = [
        "short #work1".to_owned(),
        "text #work1".to_owned(),
        format!("{long}1"),
    ];
    assert_eq!(texts(&pool).await, expected);
}

/// TA004: a task deleted before a rename comes back with the renamed tag, also when a new
/// tag has the old name.
#[sqlx::test]
async fn undo_after_a_rename_gives_the_renamed_tag(pool: PgPool) {
    task(&pool, "stays", None, None, &["work/mail"]).await;
    let (_, row) = task(&pool, "row", None, None, &["work/mail"]).await;
    let token = delete_task(&pool, &row).await.unwrap();
    rename_tag(&pool, &tag_handle(&pool, "work").await, "job")
        .await
        .unwrap();
    task(&pool, "new", None, None, &["work/mail"]).await;
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(names_on(&pool, &row).await, ["job/mail"]);
    assert_consistent(&pool).await;
}

/// TA004: the sub tag went with its only task and its parent was renamed meanwhile: the
/// undo still succeeds and leaves consistent tags.
#[sqlx::test]
async fn undo_of_a_cleaned_up_sub_tag_after_its_parent_was_renamed(pool: PgPool) {
    task(&pool, "stays", None, None, &["work"]).await;
    let (_, row) = task(&pool, "row", None, None, &["work/mail"]).await;
    let token = delete_task(&pool, &row).await.unwrap();
    rename_tag(&pool, &tag_handle(&pool, "work").await, "job")
        .await
        .unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(names_on(&pool, &row).await.len(), 1);
    assert_consistent(&pool).await;
}

/// TA004: one of the task's tags is deleted and another gets its name before the undo:
/// both are now the same tag, and the task comes back with it once.
#[sqlx::test]
async fn undo_when_two_old_tags_are_now_one(pool: PgPool) {
    task(&pool, "stays", None, None, &["one", "two"]).await;
    let (_, row) = task(&pool, "row", None, None, &["one", "two"]).await;
    let token = delete_task(&pool, &row).await.unwrap();
    delete_confirmed(&pool, &tag_handle(&pool, "one").await).await;
    rename_tag(&pool, &tag_handle(&pool, "two").await, "one")
        .await
        .unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(names_on(&pool, &row).await, ["one"]);
    assert_consistent(&pool).await;
}

/// TA004: a task deleted before its tag can still be undone; it gets its tags back.
#[sqlx::test]
async fn undo_after_the_tag_was_deleted(pool: PgPool) {
    let (_, stays) = task(&pool, "stays", None, None, &["work/mail"]).await;
    let (_, row) = task(&pool, "row", None, None, &["work/mail", "home"]).await;
    let token = delete_task(&pool, &row).await.unwrap();
    delete_confirmed(&pool, &tag_handle(&pool, "work").await).await;
    assert!(tag_names(&pool).await.is_empty());
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(names_on(&pool, &row).await, ["home", "work/mail"]);
    assert!(names_on(&pool, &stays).await.is_empty());
    assert_consistent(&pool).await;
}

/// TA004: each task counts once, completed ones included; every view, event and event
/// template is listed with what will happen to it; reading changes nothing.
#[sqlx::test]
async fn usage_counts_tasks_once_and_sorts_the_users(pool: PgPool) {
    task(&pool, "both", None, None, &["work", "work/mail"]).await;
    let (done, _) = task(&pool, "done", None, None, &["work/mail"]).await;
    complete_at(&pool, done, "2026-01-01").await;
    task(&pool, "other", None, None, &["home"]).await;
    let work = tag_handle(&pool, "work").await;
    let mail = tag_handle(&pool, "work/mail").await;
    let home = tag_handle(&pool, "home").await;
    let family = format!("{work} {mail}");
    let mixed = format!("{mail} {home}");
    tag_view(&pool, "z family", &family).await;
    tag_view(&pool, "A family", &mail).await;
    tag_view(&pool, "mixed", &mixed).await;
    tag_view(&pool, "unrelated", &home).await;
    let with = |name| ViewForm {
        tags: &work,
        ..base(name)
    };
    for form in [
        ViewForm {
            start_from: "2026-01-01",
            ..with("start from")
        },
        ViewForm {
            start_to: "2026-01-01",
            ..with("start to")
        },
        ViewForm {
            due_from: "2026-01-01",
            ..with("due from")
        },
        ViewForm {
            due_to: "2026-01-01",
            ..with("due to")
        },
        ViewForm {
            window_basis: "due",
            window_days: "7",
            ..with("window")
        },
    ] {
        mk(&pool, &form).await;
    }
    event(&pool, "E gone", &family, 1).await;
    event(&pool, "E kept", &mixed, 2).await;
    event(&pool, "E other", &home, 3).await;
    template(&pool, "T gone", &mail).await;
    template(&pool, "T kept", &mixed).await;

    let before = everything(&pool).await;
    let usage = tag_usage(&pool, &work).await.unwrap();
    assert_eq!(everything(&pool).await, before);
    use TagUserKind::{Event, EventTemplate, View};
    assert_eq!((usage.name.as_str(), usage.tasks), ("work", 2));
    let subs: Vec<&str> = usage.sub_tags.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(subs, [mail.as_str()]);
    assert_eq!(
        shown(&usage.deleted),
        [
            (View, "A family"),
            (View, "z family"),
            (Event, "E gone"),
            (EventTemplate, "T gone")
        ]
    );
    assert_eq!(
        shown(&usage.changed),
        [
            (View, "due from"),
            (View, "due to"),
            (View, "mixed"),
            (View, "start from"),
            (View, "start to"),
            (View, "window"),
            (Event, "E kept"),
            (EventTemplate, "T kept")
        ]
    );

    // For the sub tag alone the main tag is "another tag".
    let usage = tag_usage(&pool, &mail).await.unwrap();
    assert_eq!((usage.tasks, usage.sub_tags.len()), (2, 0));
    assert_eq!(
        shown(&usage.deleted),
        [(View, "A family"), (EventTemplate, "T gone")]
    );
    assert_eq!(
        shown(&usage.changed),
        [
            (View, "mixed"),
            (View, "z family"),
            (Event, "E gone"),
            (Event, "E kept"),
            (EventTemplate, "T kept")
        ]
    );

    // And deleting does what the dialog said.
    let all = tag_usage(&pool, &work).await.unwrap();
    let mut gone = delete_tag(&pool, &work, &confirmation(&all)).await.unwrap();
    gone.sort();
    let mut want = vec![work, mail];
    want.sort();
    assert_eq!(gone, want);
    assert_consistent(&pool).await;
    let mut left: Vec<String> = all
        .changed
        .iter()
        .map(|user| {
            let kind = match user.kind {
                View => "view",
                Event => "event",
                EventTemplate => "template",
            };
            format!("{kind} {}", user.name)
        })
        .chain(["view unrelated".into(), "event E other".into()])
        .collect();
    let mut found = users_left(&pool).await;
    left.sort();
    found.sort();
    assert_eq!(found, left);
}

/// TA004: the tasks stay as they are and only lose the tags; a pinned tag goes with its
/// pin, other pins stay; the words in templates stay and make the tag again.
#[sqlx::test]
async fn a_delete_keeps_the_tasks_and_the_template_words(pool: PgPool) {
    let (_, row) = task(&pool, "row", Some("2026-11-09"), None, &["work", "home"]).await;
    let (done, done_handle) = task(&pool, "done", None, None, &["work/mail/old"]).await;
    complete_at(&pool, done, "2026-01-01").await;
    let used = save_tt(&pool, tt("Reply #work/mail", "", ""))
        .await
        .unwrap();
    let work = tag_handle(&pool, "work").await;
    for name in ["work", "work/mail", "home"] {
        let pin = View::Tag(tag_handle(&pool, name).await);
        set_pinned(&pool, &pin, true).await.unwrap();
    }
    let tasks = "SELECT string_agg(to_jsonb(t)::text, ',' ORDER BY id) FROM tasks t";
    let before: String = sqlx::query_scalar(tasks).fetch_one(&pool).await.unwrap();

    assert_eq!(delete_confirmed(&pool, &work).await.len(), 3);

    let after: String = sqlx::query_scalar(tasks).fetch_one(&pool).await.unwrap();
    assert_eq!(after, before);
    assert_eq!(names_on(&pool, &row).await, ["home"]);
    assert!(names_on(&pool, &done_handle).await.is_empty());
    assert_eq!(tag_names(&pool).await, ["home"]);
    assert_consistent(&pool).await;
    let shown = list(&pool, View::Tag(work), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(shown.view, "today", "its view is gone");
    assert_eq!(pinned_tags(&shown.pinned), ["home"]);
    assert_eq!(texts(&pool).await, ["Reply #work/mail"]);
    template_store::create_task_from_template(&pool, &used.id, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(tag_names(&pool).await, ["home", "work", "work/mail"]);
}

/// TA004: deleting a sub tag also removes the parents nothing uses any more, up to the
/// main tag; a parent that a task, view or another sub tag uses stays.
#[sqlx::test]
async fn an_unused_parent_goes_and_a_used_one_stays(pool: PgPool) {
    task(&pool, "t", None, None, &["a/b/c"]).await;
    let gone = delete_confirmed(&pool, &tag_handle(&pool, "a/b/c").await).await;
    assert!(!gone.is_empty());
    assert!(tag_names(&pool).await.is_empty());

    task(&pool, "t", None, None, &["a/b/c", "a", "v/x", "s/x", "s/y"]).await;
    tag_view(&pool, "V", &tag_handle(&pool, "v").await).await;
    for name in ["a/b", "v/x", "s/x"] {
        delete_confirmed(&pool, &tag_handle(&pool, name).await).await;
        assert_consistent(&pool).await;
    }
    assert_eq!(tag_names(&pool).await, ["a", "s", "s/y", "v"]);
    assert_eq!(users_left(&pool).await, ["view V"]);
}

/// TA004: a view that loses a tag goes by its other conditions, with `any` and `all`.
#[sqlx::test]
async fn a_view_without_the_tag_goes_by_the_rest(pool: PgPool) {
    task(&pool, "work", None, None, &["work"]).await;
    task(&pool, "home", None, None, &["home"]).await;
    task(&pool, "both", None, None, &["work", "home"]).await;
    task(&pool, "dated", Some("2026-11-10"), None, &["work"]).await;
    let work = tag_handle(&pool, "work").await;
    let both = format!("{work} {}", tag_handle(&pool, "home").await);
    let tags = |name, match_mode| ViewForm {
        match_mode,
        tags: &both,
        ..base(name)
    };
    let any = mk(&pool, &tags("any", "any")).await;
    let all = mk(&pool, &tags("all", "all")).await;
    let dated = mk(
        &pool,
        &ViewForm {
            tags: &work,
            due_from: "2026-11-09",
            ..base("dated")
        },
    )
    .await;
    assert_eq!(active(&pool, &any).await, ["both", "dated", "home", "work"]);
    assert_eq!(active(&pool, &all).await, ["both"]);
    task(&pool, "dated plain", Some("2026-11-10"), None, &[]).await;
    assert_eq!(active(&pool, &dated).await, ["dated"]);

    delete_tag(&pool, &work, "").await.unwrap();

    assert_eq!(active(&pool, &any).await, ["both", "home"]);
    assert_eq!(active(&pool, &all).await, ["both", "home"]);
    assert_eq!(active(&pool, &dated).await, ["dated", "dated plain"]);
    assert_consistent(&pool).await;
}

/// TA004-A2: every sub tag, view, event and event template that would go has to be in the
/// confirmation, else it is `tag_confirm` and nothing changes; also when one was added
/// after the dialog read the list.
#[sqlx::test]
async fn a_delete_without_the_whole_confirmation_changes_nothing(pool: PgPool) {
    task(&pool, "t", None, None, &["work/mail", "home"]).await;
    let work = tag_handle(&pool, "work").await;
    let home = tag_handle(&pool, "home").await;
    tag_view(&pool, "V", &work).await;
    event(&pool, "E", &work, 1).await;
    template(&pool, "T", &work).await;
    let kept = tag_view(&pool, "kept", &format!("{work} {home}")).await;
    let full = confirmation(&tag_usage(&pool, &work).await.unwrap());
    let parts: Vec<&str> = full.split(' ').collect();
    assert_eq!(parts.len(), 4);
    let mut wrong: Vec<String> = (0..parts.len())
        .map(|left_out| {
            let mut some = parts.clone();
            some.remove(left_out);
            some.join(" ")
        })
        .collect();
    wrong.extend([
        String::new(),
        "all".into(),
        work.clone(),
        UNKNOWN.into(),
        full.replace(' ', ","),
        "' OR 1=1 --".into(),
    ]);
    let before = everything(&pool).await;
    for confirmed in &wrong {
        let result = delete_tag(&pool, &work, confirmed).await;
        assert_eq!(code(&result), "tag_confirm", "{confirmed:?}");
        assert_eq!(everything(&pool).await, before, "{confirmed:?}");
    }

    // Added on another device after the dialog was opened.
    let mut confirmed = full;
    for k in 0..4 {
        match k {
            0 => drop(tag_view(&pool, "late", &work).await),
            1 => drop(event(&pool, "late event", &work, 2).await),
            2 => drop(template(&pool, "late", &work).await),
            _ => drop(task(&pool, "late", None, None, &["work/late"]).await),
        }
        let before = everything(&pool).await;
        let result = delete_tag(&pool, &work, &confirmed).await;
        assert_eq!(code(&result), "tag_confirm", "{k}");
        assert_eq!(everything(&pool).await, before, "{k}");
        confirmed = confirmation(&tag_usage(&pool, &work).await.unwrap());
    }

    // A confirmation may name more; what is kept is not deleted because it is named.
    let more = format!("{confirmed} {kept} {home} {UNKNOWN} nonsense");
    delete_tag(&pool, &work, &more).await.unwrap();
    assert_eq!(users_left(&pool).await, ["view kept"]);
    assert_eq!(tag_names(&pool).await, ["home"]);
    assert_consistent(&pool).await;
}

/// TA004-A2: a view that was shown as deleted but has got a date meanwhile is kept.
#[sqlx::test]
async fn a_view_that_got_another_condition_meanwhile_is_kept(pool: PgPool) {
    task(&pool, "t", None, None, &["work"]).await;
    let work = tag_handle(&pool, "work").await;
    let view = tag_view(&pool, "V", &work).await;
    let confirmed = confirmation(&tag_usage(&pool, &work).await.unwrap());
    assert_eq!(confirmed, view);
    let dated = ViewForm {
        tags: &work,
        due_from: "2026-01-01",
        ..base("V")
    };
    crate::tasks::view_store::update_view(&pool, &view, &dated)
        .await
        .unwrap();
    delete_tag(&pool, &work, &confirmed).await.unwrap();
    let got = get_view(&pool, &view).await.unwrap();
    assert!(got.tags.is_empty() && got.due_from == "2026-01-01");
}

/// TA004: the handle of something else, an unknown one and a malformed one are `tag_gone`
/// for all three functions and change nothing.
#[sqlx::test]
async fn what_is_not_a_tag_is_tag_gone(pool: PgPool) {
    let (_, row) = task(&pool, "t", None, None, &["work", "old"]).await;
    let work = tag_handle(&pool, "work").await;
    let old = tag_handle(&pool, "old").await;
    let view = tag_view(&pool, "V", &work).await;
    let trip = event(&pool, "E", &work, 1).await;
    let plan = template(&pool, "T", &work).await;
    delete_tag(&pool, &old, "").await.unwrap();
    let before = everything(&pool).await;
    for handle in [
        &view,
        &trip,
        &plan,
        &row,
        &old,
        UNKNOWN,
        "",
        "work",
        "1",
        "a\0b",
        "x' OR 1=1 --",
    ] {
        let codes = [
            code(&tag_usage(&pool, handle).await),
            code(&rename_tag(&pool, handle, "job").await),
            code(&delete_tag(&pool, handle, &view).await),
        ];
        assert_eq!(codes, ["tag_gone"; 3], "{handle:?}");
    }
    assert_eq!(everything(&pool).await, before);
}

/// TA004-A2: a rename, a delete and a new task with the old name at the same time: no
/// server error, and the tags are consistent whatever came first.
#[sqlx::test]
async fn a_rename_racing_a_delete_and_a_new_task(pool: PgPool) {
    for round in 0..12 {
        let now = NOW + 1000 * round;
        let name = format!("work{round}");
        create_tagged(&pool, &format!("t #{name}/mail"), "", Some(now))
            .await
            .unwrap();
        let tag = tag_handle(&pool, &name).await;
        let confirmed = confirmation(&tag_usage(&pool, &tag).await.unwrap());
        let new_name = format!("job{round}");
        let title = format!("late #{name}/mail");
        let (renamed, deleted, created) = bounded(async {
            tokio::join!(
                rename_tag(&pool, &tag, &new_name),
                delete_tag(&pool, &tag, &confirmed),
                create_tagged(&pool, &title, "", Some(now + 500))
            )
        })
        .await;
        assert_eq!(code(&deleted), "ok", "{round}");
        assert!(
            ["ok", "tag_gone"].contains(&code(&renamed).as_str()),
            "{round}: {}",
            code(&renamed)
        );
        // The new task is there; it has its tag unless the delete took it.
        let late = super::handle_of(&pool, created.unwrap()).await;
        let on = names_on(&pool, &late).await;
        assert!(on.is_empty() || on == [format!("{name}/mail")], "{on:?}");
        assert_consistent(&pool).await;
        assert!(!tag_names(&pool).await.contains(&new_name));
    }
}

/// TA004-A2: a delete and the creation of a view with only that tag at the same time:
/// either the view is made and the tag stays, or the tag goes and there is no view.
#[sqlx::test]
async fn a_delete_racing_a_new_view(pool: PgPool) {
    for round in 0..12 {
        let name = format!("tag{round}");
        task(&pool, "t", None, None, &[]).await;
        create_tagged(&pool, &format!("t #{name}"), "", Some(NOW + 1000 * round))
            .await
            .unwrap();
        let tag = tag_handle(&pool, &name).await;
        let form = ViewForm {
            tags: &tag,
            ..base(&name)
        };
        let (made, deleted) = bounded(async {
            tokio::join!(
                create_view(&pool, &form, Some(NOW + 1000 * round)),
                delete_tag(&pool, &tag, "")
            )
        })
        .await;
        let codes = [code(&made), code(&deleted)];
        assert!(
            codes == ["ok", "tag_confirm"] || codes == ["tag_gone", "ok"],
            "{round}: {codes:?}"
        );
        assert_eq!(
            tag_names(&pool).await.contains(&name),
            made.is_ok(),
            "{round}"
        );
        assert_consistent(&pool).await;
    }
}
