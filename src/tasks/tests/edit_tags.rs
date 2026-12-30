//! Tests for renaming and deleting tags (TA004). Expected
//! values are the validation checks and abuse cases of `user-stories/TA004-Edit-Tags.md`
//! and `design/tags.md` "Renaming and deleting". HTTP-level checks (session, Origin,
//! status codes, headers, rendering) are in `http/edit_tags.rs`, the words in a text in
//! `tags_unit.rs`, backups in `backup/tests/edit_tags.rs`.

use super::{
    NOW, UNKNOWN, app,
    app::{
        create_event, create_view, delete_tag, delete_task, get_view, list, rename_tag, set_pinned,
        tag_usage, undo_delete_task,
    },
    bounded, complete_at, create_tagged, names_on, sorted_titles,
    sub_tags::{inconsistencies, parent_of},
    tag_handle, tag_names,
    templates::{et, save_et, save_tt, tt},
    views::{active, base, code, mk, task},
};
use crate::auth::tests::data::{look, tasks, world};
use crate::tasks::{book::records::Tag, custom_views::DateRange};
use crate::{
    storage::file::Storage,
    tasks::{
        api::PinnedItem,
        custom_views::ViewForm,
        events::EventForm,
        tag_api::{TagUsage, TagUser, TagUserKind},
        templates::TaskTemplateForm,
        views::View,
    },
};

/// Everything stored, as text, to prove that nothing was written.
async fn everything(storage: &Storage) -> String {
    world(storage).await
}

/// Asserts the rules every rename and delete has to keep: sub tags hang under the tag
/// their name says, no tag is unused, and no view is
/// without a condition, no event or event template without a tag.
async fn assert_consistent(storage: &Storage) {
    assert_eq!(inconsistencies(storage).await, Vec::<String>::new());
    let empty = look(storage, |book| {
        let mut empty = Vec::new();
        for (_, view) in book.views.iter() {
            let no_dates = [view.start, view.due]
                .iter()
                .all(|r| *r == DateRange::default());
            if no_dates && view.window.is_none() && view.tags.is_empty() {
                empty.push(format!("view {}", view.name));
            }
        }
        for (_, event) in book.events.iter() {
            if event.tags.is_empty() {
                empty.push(format!("event {}", event.name));
            }
        }
        for (_, template) in book.event_templates.iter() {
            if template.tags.is_empty() {
                empty.push(format!("template {}", template.name));
            }
        }
        empty
    })
    .await;
    assert_eq!(empty, Vec::<String>::new());
}

/// An event over 2026-12-01..05 with tag handles; `k` keeps the creations apart.
async fn event(storage: &Storage, name: &str, tags: &str, k: i64) -> String {
    let form = EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags,
        pauses: "",
    };
    create_event(storage, &form, Some(NOW + 100 * k))
        .await
        .unwrap()
        .id
}

/// An event template with tag handles and one task line.
async fn template(storage: &Storage, name: &str, tags: &str) -> String {
    save_et(storage, et(name, "5", tags, "", "1\tPack"))
        .await
        .unwrap()
        .id
}

/// A view whose only conditions are tags.
async fn tag_view(storage: &Storage, name: &str, tags: &str) -> String {
    mk(storage, &ViewForm { tags, ..base(name) }).await
}

/// The names of the views, events and event templates, as `view x`, sorted.
async fn users_left(storage: &Storage) -> Vec<String> {
    look(storage, |book| {
        let views = book
            .views
            .iter()
            .map(|(_, row)| format!("view {}", row.name));
        let events = book
            .events
            .iter()
            .map(|(_, row)| format!("event {}", row.name));
        let templates = book.event_templates.iter();
        let templates = templates.map(|(_, row)| format!("template {}", row.name));
        let mut all: Vec<String> = views.chain(events).chain(templates).collect();
        all.sort();
        all
    })
    .await
}

/// The texts of the task templates, their subtasks and the event template lines, sorted.
async fn texts(storage: &Storage) -> Vec<String> {
    look(storage, |book| {
        let mut all = Vec::new();
        for (_, template) in book.task_templates.iter() {
            all.push(template.text.clone());
            all.extend(template.subtasks.iter().cloned());
        }
        for (_, template) in book.event_templates.iter() {
            all.extend(template.lines.iter().map(|line| line.text.clone()));
        }
        all.sort();
        all
    })
    .await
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
async fn delete_confirmed(storage: &Storage, handle: &str) -> Vec<String> {
    let usage = tag_usage(storage, handle).await.unwrap();
    delete_tag(storage, handle, &confirmation(&usage))
        .await
        .unwrap()
}

/// A list of users as (kind, name).
fn shown(users: &[TagUser]) -> Vec<(TagUserKind, &str)> {
    users.iter().map(|u| (u.kind, u.name.as_str())).collect()
}

/// TA004: a rename shows on tasks, views and events; handle, pin and links stay; the sub
/// tags at both levels follow and are still found through the tag.
#[tokio::test]
async fn a_rename_shows_everywhere_and_sub_tags_follow() {
    let storage = Storage::in_memory();
    let main = task(&storage, "main", None, None, &["work"]).await;
    let mail = task(&storage, "mail", None, None, &["work/Mail"]).await;
    let deep = task(&storage, "deep", None, None, &["work/Mail/old"]).await;
    let other = task(&storage, "other", None, None, &["workshop/x"]).await;
    let work = tag_handle(&storage, "work").await;
    let old = tag_handle(&storage, "work/Mail/old").await;
    let view = tag_view(&storage, "V", &work).await;
    let trip = event(&storage, "E", &work, 1).await;
    template(&storage, "T", &work).await;
    set_pinned(&storage, &View::Tag(work.clone()), true)
        .await
        .unwrap();
    let rows = async || {
        look(&storage, |book| {
            let tags = book.tags.iter();
            let row = |(id, tag): (&str, &Tag)| (id.to_owned(), tag.pinned_at, tag.created_at);
            tags.map(row).collect::<Vec<_>>()
        })
        .await
    };
    let before = rows().await;

    rename_tag(&storage, &work, "  Job ").await.unwrap();

    let after = rows().await;
    assert_eq!(after, before, "only the names change");
    assert_consistent(&storage).await;
    assert_eq!(names_on(&storage, &main).await, ["Job"]);
    assert_eq!(names_on(&storage, &mail).await, ["Job/Mail"]);
    assert_eq!(names_on(&storage, &deep).await, ["Job/Mail/old"]);
    assert_eq!(names_on(&storage, &other).await, ["workshop/x"]);
    assert_eq!(tag_handle(&storage, "Job").await, work);
    assert_eq!(tag_handle(&storage, "Job/Mail/old").await, old);
    assert_eq!(get_view(&storage, &view).await.unwrap().tags[0].name, "Job");
    for shown in [
        View::Tag(work.clone()),
        View::Custom(view),
        View::Event(trip),
    ] {
        let l = list(&storage, shown, "UTC", Some(NOW)).await.unwrap();
        assert_eq!(sorted_titles(&l.active), ["deep", "mail", "main"]);
        assert_eq!(pinned_tags(&l.pinned), ["Job"]);
        let pane: Vec<&str> = l.tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(pane, ["Job", "workshop"]);
    }
    let usage = tag_usage(&storage, &work).await.unwrap();
    let subs: Vec<&str> = usage.sub_tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        (usage.name.as_str(), subs),
        ("Job", vec!["Job/Mail", "Job/Mail/old"])
    );
}

/// TA004: renaming a sub tag changes its own part only: the parent stays, and its own
/// sub tags follow.
#[tokio::test]
async fn renaming_a_sub_tag_keeps_its_parent() {
    let storage = Storage::in_memory();
    task(&storage, "t", None, None, &["Work/mail/old", "Work/home"]).await;
    rename_tag(&storage, &tag_handle(&storage, "Work/mail").await, "post")
        .await
        .unwrap();
    assert_eq!(
        tag_names(&storage).await.len(),
        4,
        "no tag was added or removed"
    );
    assert_eq!(
        parent_of(&storage, "Work/post").await.as_deref(),
        Some("Work")
    );
    assert_eq!(
        parent_of(&storage, "Work/post/old").await.as_deref(),
        Some("Work/post")
    );
    rename_tag(
        &storage,
        &tag_handle(&storage, "Work/post/old").await,
        "new",
    )
    .await
    .unwrap();
    assert_eq!(
        parent_of(&storage, "Work/post/new").await.as_deref(),
        Some("Work/post")
    );
    assert_consistent(&storage).await;
}

/// TA004: the same name in another case (or exactly the same) is no conflict, also with
/// letters outside ASCII; the tag is still found in any case.
#[tokio::test]
async fn another_case_of_the_same_name_works() {
    let storage = Storage::in_memory();
    let row = task(&storage, "t", None, None, &["wörk/mail"]).await;
    let tag = tag_handle(&storage, "wörk").await;
    for name in ["WÖRK", "WÖRK", "Wörk"] {
        rename_tag(&storage, &tag, name).await.unwrap();
        assert_eq!(names_on(&storage, &row).await, [format!("{name}/mail")]);
        assert_consistent(&storage).await;
    }
    create_tagged(&storage, "x #wöRK/MAIL", "", Some(NOW))
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await.len(), 2);
}

/// TA004-A3: an empty name, characters that are not allowed, `/`, a name that is too long
/// (also only for a sub tag) and a taken name are refused and change nothing.
#[tokio::test]
async fn refused_names_change_nothing() {
    let storage = Storage::in_memory();
    let c27 = "c".repeat(27);
    let deep = format!("a/{}/{c27}", "b".repeat(30));
    task(
        &storage,
        "t",
        None,
        None,
        &[&deep, "work/mail", "work/home", "Home", "åsa"],
    )
    .await;
    save_tt(&storage, tt("x #work #a", "", "")).await.unwrap();
    let before = everything(&storage).await;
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
        let handle = tag_handle(&storage, tag).await;
        let result = rename_tag(&storage, &handle, name).await;
        assert_eq!(code(&result), want, "{tag} -> {name:?}");
        assert_eq!(everything(&storage).await, before, "{tag} -> {name:?}");
    }
}

/// TA004: a name of 30 characters is accepted, and one only a sub tag has is free.
#[tokio::test]
async fn the_longest_name_and_a_sub_tags_name_are_accepted() {
    let storage = Storage::in_memory();
    task(&storage, "t", None, None, &["work/mail", "home"]).await;
    let name = "n".repeat(30);
    rename_tag(&storage, &tag_handle(&storage, "work").await, &name)
        .await
        .unwrap();
    rename_tag(&storage, &tag_handle(&storage, "home").await, "mail")
        .await
        .unwrap();
    let mut want = vec!["mail".to_owned(), format!("{name}/mail"), name];
    want.sort();
    assert_eq!(tag_names(&storage).await, want);
    assert_consistent(&storage).await;
}

/// TA004-A3: two tags renamed to one name (in two cases) at the same time: one wins, the
/// other is `tag_taken` and keeps its names.
#[tokio::test]
async fn simultaneous_renames_to_one_name_have_one_winner() {
    let storage = Storage::in_memory();
    task(&storage, "t", None, None, &["one/x", "two/x"]).await;
    let one = tag_handle(&storage, "one").await;
    let two = tag_handle(&storage, "two").await;
    for round in 0..5 {
        let (low, up) = (format!("same{round}"), format!("SAME{round}"));
        let (r1, r2) = bounded(async {
            tokio::join!(
                rename_tag(&storage, &one, &low),
                rename_tag(&storage, &two, &up)
            )
        })
        .await;
        let mut codes = [code(&r1), code(&r2)];
        codes.sort();
        assert_eq!(codes, ["ok", "tag_taken"], "{round}");
        assert_consistent(&storage).await;
        assert_eq!(tag_names(&storage).await.len(), 4);
    }
}

/// TA004: the words of the tag and its sub tags change in task templates and event
/// template tasks, similar words do not; using the template then gives the renamed tag.
#[tokio::test]
async fn a_rename_changes_the_words_in_templates() {
    let storage = Storage::in_memory();
    task(&storage, "t", None, None, &["work/mail"]).await;
    let used = save_tt(&storage, tt("Reply #WORK/Mail  #home", "", ""))
        .await
        .unwrap();
    save_tt(&storage, tt("a#work b #workshop #home/work #work,", "", ""))
        .await
        .unwrap();
    let tag = tag_handle(&storage, "work").await;
    save_et(
        &storage,
        et("T", "5", &tag, "", "1\tPack #work\nbefore\t2\tNone"),
    )
    .await
    .unwrap();

    // Its line has the same position as the first one of the other template.
    template(&storage, "T2", &tag).await;

    rename_tag(&storage, &tag, "Job").await.unwrap();

    assert_eq!(
        texts(&storage).await,
        [
            "None",
            "Pack",
            "Pack #Job",
            "Reply #Job/Mail  #home",
            "a#work b #workshop #home/work #work,"
        ]
    );
    let id = app::create_task_from_template(&storage, &used.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let handle = id;
    assert_eq!(names_on(&storage, &handle).await, ["Job/mail", "home"]);
    assert_eq!(tag_names(&storage).await, ["Job", "Job/mail", "home"]);

    // A sub tag alone: the words of its parent stay.
    rename_tag(&storage, &tag_handle(&storage, "Job/mail").await, "post")
        .await
        .unwrap();
    let after = texts(&storage).await;
    assert!(after.contains(&"Reply #Job/post  #home".to_owned()));
    assert!(after.contains(&"Pack #Job".to_owned()));
}

/// TA004-A3: a template text may get 200 characters long; over that, in a task template or
/// in an event template task, the rename is `tag_template` and nothing changes, also not
/// the texts before it.
#[tokio::test]
async fn a_template_text_that_gets_too_long_stops_the_rename() {
    let storage = Storage::in_memory();
    task(&storage, "t", None, None, &["work/mail"]).await;
    let tag = tag_handle(&storage, "work").await;
    save_tt(&storage, tt("short #work", "", "")).await.unwrap();
    // 200 characters in all with the tag `work1`.
    let long = format!("{} #work", "x".repeat(193));
    let task_template = save_tt(&storage, tt(&long, "", "")).await.unwrap();
    let before = everything(&storage).await;
    let result = rename_tag(&storage, &tag, "work12").await;
    assert_eq!(code(&result), "tag_template");
    assert_eq!(everything(&storage).await, before);
    rename_tag(&storage, &tag, "work1").await.unwrap();
    assert!(texts(&storage).await.contains(&format!("{long}1")));

    app::delete_template(&storage, &task_template.id)
        .await
        .unwrap();
    save_et(&storage, et("T", "5", &tag, "", &format!("1\t{long}1")))
        .await
        .unwrap();
    let before = everything(&storage).await;
    let result = rename_tag(&storage, &tag, "work12").await;
    assert_eq!(code(&result), "tag_template");
    assert_eq!(everything(&storage).await, before);
}

/// TA004, TK015: the words change in the subtasks of a task template too, each in its own
/// place, and similar words do not; using the template then gives the renamed tags.
#[tokio::test]
async fn a_rename_changes_the_words_in_template_subtasks() {
    let storage = Storage::in_memory();
    task(&storage, "t", None, None, &["work/mail"]).await;
    let form = TaskTemplateForm {
        subtasks: "None\nSend #WORK/Mail\nSort #work #workshop\nx#work",
        ..tt("Reply", "", "")
    };
    let used = save_tt(&storage, form).await.unwrap();
    // Its first subtask has the same position as the first one of the other template.
    let form = TaskTemplateForm {
        subtasks: "Call #work",
        ..tt("Other", "", "")
    };
    save_tt(&storage, form).await.unwrap();

    rename_tag(&storage, &tag_handle(&storage, "work").await, "Job")
        .await
        .unwrap();

    let list = app::templates(&storage).await.unwrap();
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
    app::create_task_from_template(&storage, &used.id, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await, ["Job", "Job/mail", "workshop"]);
}

/// TA004-A3, TK015: only the text of a subtask gets too long: the rename is `tag_template`
/// and nothing changes, also not the texts before it. At 200 characters it is accepted.
#[tokio::test]
async fn a_template_subtask_that_gets_too_long_stops_the_rename() {
    let storage = Storage::in_memory();
    task(&storage, "t", None, None, &["work/mail"]).await;
    let tag = tag_handle(&storage, "work").await;
    let long = format!("{} #work", "x".repeat(193));
    let subtasks = format!("short #work\n{long}");
    let form = TaskTemplateForm {
        subtasks: &subtasks,
        ..tt("text #work", "", "")
    };
    save_tt(&storage, form).await.unwrap();
    let before = everything(&storage).await;
    let result = rename_tag(&storage, &tag, "work12").await;
    assert_eq!(code(&result), "tag_template");
    assert_eq!(everything(&storage).await, before);
    rename_tag(&storage, &tag, "work1").await.unwrap();
    let expected = [
        "short #work1".to_owned(),
        "text #work1".to_owned(),
        format!("{long}1"),
    ];
    assert_eq!(texts(&storage).await, expected);
}

/// TA004: a task deleted before a rename comes back with the renamed tag, also when a new
/// tag has the old name.
#[tokio::test]
async fn undo_after_a_rename_gives_the_renamed_tag() {
    let storage = Storage::in_memory();
    task(&storage, "stays", None, None, &["work/mail"]).await;
    let row = task(&storage, "row", None, None, &["work/mail"]).await;
    let token = delete_task(&storage, &row).await.unwrap();
    rename_tag(&storage, &tag_handle(&storage, "work").await, "job")
        .await
        .unwrap();
    task(&storage, "new", None, None, &["work/mail"]).await;
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(names_on(&storage, &row).await, ["job/mail"]);
    assert_consistent(&storage).await;
}

/// TA004: the sub tag went with its only task and its parent was renamed meanwhile: the
/// undo still succeeds and leaves consistent tags.
#[tokio::test]
async fn undo_of_a_cleaned_up_sub_tag_after_its_parent_was_renamed() {
    let storage = Storage::in_memory();
    task(&storage, "stays", None, None, &["work"]).await;
    let row = task(&storage, "row", None, None, &["work/mail"]).await;
    let token = delete_task(&storage, &row).await.unwrap();
    rename_tag(&storage, &tag_handle(&storage, "work").await, "job")
        .await
        .unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(names_on(&storage, &row).await.len(), 1);
    assert_consistent(&storage).await;
}

/// TA004: one of the task's tags is deleted and another gets its name before the undo:
/// both are now the same tag, and the task comes back with it once.
#[tokio::test]
async fn undo_when_two_old_tags_are_now_one() {
    let storage = Storage::in_memory();
    task(&storage, "stays", None, None, &["one", "two"]).await;
    let row = task(&storage, "row", None, None, &["one", "two"]).await;
    let token = delete_task(&storage, &row).await.unwrap();
    delete_confirmed(&storage, &tag_handle(&storage, "one").await).await;
    rename_tag(&storage, &tag_handle(&storage, "two").await, "one")
        .await
        .unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(names_on(&storage, &row).await, ["one"]);
    assert_consistent(&storage).await;
}

/// TA004: a task deleted before its tag can still be undone; it gets its tags back.
#[tokio::test]
async fn undo_after_the_tag_was_deleted() {
    let storage = Storage::in_memory();
    let stays = task(&storage, "stays", None, None, &["work/mail"]).await;
    let row = task(&storage, "row", None, None, &["work/mail", "home"]).await;
    let token = delete_task(&storage, &row).await.unwrap();
    delete_confirmed(&storage, &tag_handle(&storage, "work").await).await;
    assert!(tag_names(&storage).await.is_empty());
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(names_on(&storage, &row).await, ["home", "work/mail"]);
    assert!(names_on(&storage, &stays).await.is_empty());
    assert_consistent(&storage).await;
}

/// TA004: each task counts once, completed ones included; every view, event and event
/// template is listed with what will happen to it; reading changes nothing.
#[tokio::test]
async fn usage_counts_tasks_once_and_sorts_the_users() {
    let storage = Storage::in_memory();
    task(&storage, "both", None, None, &["work", "work/mail"]).await;
    let done = task(&storage, "done", None, None, &["work/mail"]).await;
    complete_at(&storage, done, "2026-01-01 00:00Z").await;
    task(&storage, "other", None, None, &["home"]).await;
    let work = tag_handle(&storage, "work").await;
    let mail = tag_handle(&storage, "work/mail").await;
    let home = tag_handle(&storage, "home").await;
    let family = format!("{work} {mail}");
    let mixed = format!("{mail} {home}");
    tag_view(&storage, "z family", &family).await;
    tag_view(&storage, "A family", &mail).await;
    tag_view(&storage, "mixed", &mixed).await;
    tag_view(&storage, "unrelated", &home).await;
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
        mk(&storage, &form).await;
    }
    event(&storage, "E gone", &family, 1).await;
    event(&storage, "E kept", &mixed, 2).await;
    event(&storage, "E other", &home, 3).await;
    template(&storage, "T gone", &mail).await;
    template(&storage, "T kept", &mixed).await;

    let before = everything(&storage).await;
    let usage = tag_usage(&storage, &work).await.unwrap();
    assert_eq!(everything(&storage).await, before);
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
    let usage = tag_usage(&storage, &mail).await.unwrap();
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
    let all = tag_usage(&storage, &work).await.unwrap();
    let mut gone = delete_tag(&storage, &work, &confirmation(&all))
        .await
        .unwrap();
    gone.sort();
    let mut want = vec![work, mail];
    want.sort();
    assert_eq!(gone, want);
    assert_consistent(&storage).await;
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
    let mut found = users_left(&storage).await;
    left.sort();
    found.sort();
    assert_eq!(found, left);
}

/// TA004: the tasks stay as they are and only lose the tags; a pinned tag goes with its
/// pin, other pins stay; the words in templates stay and make the tag again.
#[tokio::test]
async fn a_delete_keeps_the_tasks_and_the_template_words() {
    let storage = Storage::in_memory();
    let row = task(&storage, "row", Some("2026-11-09"), None, &["work", "home"]).await;
    let done_handle = task(&storage, "done", None, None, &["work/mail/old"]).await;
    complete_at(&storage, &done_handle, "2026-01-01 00:00Z").await;
    let used = save_tt(&storage, tt("Reply #work/mail", "", ""))
        .await
        .unwrap();
    let work = tag_handle(&storage, "work").await;
    for name in ["work", "work/mail", "home"] {
        let pin = View::Tag(tag_handle(&storage, name).await);
        set_pinned(&storage, &pin, true).await.unwrap();
    }
    let rows = async || {
        let mut all = tasks(&storage).await;
        for (_, task) in &mut all {
            task.tags.clear();
        }
        all
    };
    let before = rows().await;

    assert_eq!(delete_confirmed(&storage, &work).await.len(), 3);

    let after = rows().await;
    assert_eq!(after, before);
    assert_eq!(names_on(&storage, &row).await, ["home"]);
    assert!(names_on(&storage, &done_handle).await.is_empty());
    assert_eq!(tag_names(&storage).await, ["home"]);
    assert_consistent(&storage).await;
    let shown = list(&storage, View::Tag(work), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(shown.view, "today", "its view is gone");
    assert_eq!(pinned_tags(&shown.pinned), ["home"]);
    assert_eq!(texts(&storage).await, ["Reply #work/mail"]);
    app::create_task_from_template(&storage, &used.id, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await, ["home", "work", "work/mail"]);
}

/// TA004: deleting a sub tag also removes the parents nothing uses any more, up to the
/// main tag; a parent that a task, view or another sub tag uses stays.
#[tokio::test]
async fn an_unused_parent_goes_and_a_used_one_stays() {
    let storage = Storage::in_memory();
    task(&storage, "t", None, None, &["a/b/c"]).await;
    let gone = delete_confirmed(&storage, &tag_handle(&storage, "a/b/c").await).await;
    assert!(!gone.is_empty());
    assert!(tag_names(&storage).await.is_empty());

    task(
        &storage,
        "t",
        None,
        None,
        &["a/b/c", "a", "v/x", "s/x", "s/y"],
    )
    .await;
    tag_view(&storage, "V", &tag_handle(&storage, "v").await).await;
    for name in ["a/b", "v/x", "s/x"] {
        delete_confirmed(&storage, &tag_handle(&storage, name).await).await;
        assert_consistent(&storage).await;
    }
    assert_eq!(tag_names(&storage).await, ["a", "s", "s/y", "v"]);
    assert_eq!(users_left(&storage).await, ["view V"]);
}

/// TA004: a view that loses a tag goes by its other conditions, with `any` and `all`.
#[tokio::test]
async fn a_view_without_the_tag_goes_by_the_rest() {
    let storage = Storage::in_memory();
    task(&storage, "work", None, None, &["work"]).await;
    task(&storage, "home", None, None, &["home"]).await;
    task(&storage, "both", None, None, &["work", "home"]).await;
    task(&storage, "dated", Some("2026-11-10"), None, &["work"]).await;
    let work = tag_handle(&storage, "work").await;
    let both = format!("{work} {}", tag_handle(&storage, "home").await);
    let tags = |name, match_mode| ViewForm {
        match_mode,
        tags: &both,
        ..base(name)
    };
    let any = mk(&storage, &tags("any", "any")).await;
    let all = mk(&storage, &tags("all", "all")).await;
    let dated = mk(
        &storage,
        &ViewForm {
            tags: &work,
            due_from: "2026-11-09",
            ..base("dated")
        },
    )
    .await;
    assert_eq!(
        active(&storage, &any).await,
        ["both", "dated", "home", "work"]
    );
    assert_eq!(active(&storage, &all).await, ["both"]);
    task(&storage, "dated plain", Some("2026-11-10"), None, &[]).await;
    assert_eq!(active(&storage, &dated).await, ["dated"]);

    delete_tag(&storage, &work, "").await.unwrap();

    assert_eq!(active(&storage, &any).await, ["both", "home"]);
    assert_eq!(active(&storage, &all).await, ["both", "home"]);
    assert_eq!(active(&storage, &dated).await, ["dated", "dated plain"]);
    assert_consistent(&storage).await;
}

/// TA004-A2: every sub tag, view, event and event template that would go has to be in the
/// confirmation, else it is `tag_confirm` and nothing changes; also when one was added
/// after the dialog read the list.
#[tokio::test]
async fn a_delete_without_the_whole_confirmation_changes_nothing() {
    let storage = Storage::in_memory();
    task(&storage, "t", None, None, &["work/mail", "home"]).await;
    let work = tag_handle(&storage, "work").await;
    let home = tag_handle(&storage, "home").await;
    tag_view(&storage, "V", &work).await;
    event(&storage, "E", &work, 1).await;
    template(&storage, "T", &work).await;
    let kept = tag_view(&storage, "kept", &format!("{work} {home}")).await;
    let full = confirmation(&tag_usage(&storage, &work).await.unwrap());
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
    let before = everything(&storage).await;
    for confirmed in &wrong {
        let result = delete_tag(&storage, &work, confirmed).await;
        assert_eq!(code(&result), "tag_confirm", "{confirmed:?}");
        assert_eq!(everything(&storage).await, before, "{confirmed:?}");
    }

    // Added on another device after the dialog was opened.
    let mut confirmed = full;
    for k in 0..4 {
        match k {
            0 => drop(tag_view(&storage, "late", &work).await),
            1 => drop(event(&storage, "late event", &work, 2).await),
            2 => drop(template(&storage, "late", &work).await),
            _ => drop(task(&storage, "late", None, None, &["work/late"]).await),
        }
        let before = everything(&storage).await;
        let result = delete_tag(&storage, &work, &confirmed).await;
        assert_eq!(code(&result), "tag_confirm", "{k}");
        assert_eq!(everything(&storage).await, before, "{k}");
        confirmed = confirmation(&tag_usage(&storage, &work).await.unwrap());
    }

    // A confirmation may name more; what is kept is not deleted because it is named.
    let more = format!("{confirmed} {kept} {home} {UNKNOWN} nonsense");
    delete_tag(&storage, &work, &more).await.unwrap();
    assert_eq!(users_left(&storage).await, ["view kept"]);
    assert_eq!(tag_names(&storage).await, ["home"]);
    assert_consistent(&storage).await;
}

/// TA004-A2: a view that was shown as deleted but has got a date meanwhile is kept.
#[tokio::test]
async fn a_view_that_got_another_condition_meanwhile_is_kept() {
    let storage = Storage::in_memory();
    task(&storage, "t", None, None, &["work"]).await;
    let work = tag_handle(&storage, "work").await;
    let view = tag_view(&storage, "V", &work).await;
    let confirmed = confirmation(&tag_usage(&storage, &work).await.unwrap());
    assert_eq!(confirmed, view);
    let dated = ViewForm {
        tags: &work,
        due_from: "2026-01-01",
        ..base("V")
    };
    app::update_view(&storage, &view, &dated).await.unwrap();
    delete_tag(&storage, &work, &confirmed).await.unwrap();
    let got = get_view(&storage, &view).await.unwrap();
    assert!(got.tags.is_empty() && got.due_from == "2026-01-01");
}

/// TA004: the handle of something else, an unknown one and a malformed one are `tag_gone`
/// for all three functions and change nothing.
#[tokio::test]
async fn what_is_not_a_tag_is_tag_gone() {
    let storage = Storage::in_memory();
    let row = task(&storage, "t", None, None, &["work", "old"]).await;
    let work = tag_handle(&storage, "work").await;
    let old = tag_handle(&storage, "old").await;
    let view = tag_view(&storage, "V", &work).await;
    let trip = event(&storage, "E", &work, 1).await;
    let plan = template(&storage, "T", &work).await;
    delete_tag(&storage, &old, "").await.unwrap();
    let before = everything(&storage).await;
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
            code(&tag_usage(&storage, handle).await),
            code(&rename_tag(&storage, handle, "job").await),
            code(&delete_tag(&storage, handle, &view).await),
        ];
        assert_eq!(codes, ["tag_gone"; 3], "{handle:?}");
    }
    assert_eq!(everything(&storage).await, before);
}

/// TA004-A2: a rename, a delete and a new task with the old name at the same time: no
/// server error, and the tags are consistent whatever came first.
#[tokio::test]
async fn a_rename_racing_a_delete_and_a_new_task() {
    let storage = Storage::in_memory();
    for round in 0..12 {
        let now = NOW + 1000 * round;
        let name = format!("work{round}");
        create_tagged(&storage, &format!("t #{name}/mail"), "", Some(now))
            .await
            .unwrap();
        let tag = tag_handle(&storage, &name).await;
        let confirmed = confirmation(&tag_usage(&storage, &tag).await.unwrap());
        let new_name = format!("job{round}");
        let title = format!("late #{name}/mail");
        let (renamed, deleted, created) = bounded(async {
            tokio::join!(
                rename_tag(&storage, &tag, &new_name),
                delete_tag(&storage, &tag, &confirmed),
                create_tagged(&storage, &title, "", Some(now + 500))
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
        let late = created.unwrap();
        let on = names_on(&storage, &late).await;
        assert!(on.is_empty() || on == [format!("{name}/mail")], "{on:?}");
        assert_consistent(&storage).await;
        assert!(!tag_names(&storage).await.contains(&new_name));
    }
}

/// TA004-A2: a delete and the creation of a view with only that tag at the same time:
/// either the view is made and the tag stays, or the tag goes and there is no view.
#[tokio::test]
async fn a_delete_racing_a_new_view() {
    let storage = Storage::in_memory();
    for round in 0..12 {
        let name = format!("tag{round}");
        task(&storage, "t", None, None, &[]).await;
        create_tagged(
            &storage,
            &format!("t #{name}"),
            "",
            Some(NOW + 1000 * round),
        )
        .await
        .unwrap();
        let tag = tag_handle(&storage, &name).await;
        let form = ViewForm {
            tags: &tag,
            ..base(&name)
        };
        let (made, deleted) = bounded(async {
            tokio::join!(
                create_view(&storage, &form, Some(NOW + 1000 * round)),
                delete_tag(&storage, &tag, "")
            )
        })
        .await;
        let codes = [code(&made), code(&deleted)];
        assert!(
            codes == ["ok", "tag_confirm"] || codes == ["tag_gone", "ok"],
            "{round}: {codes:?}"
        );
        assert_eq!(
            tag_names(&storage).await.contains(&name),
            made.is_ok(),
            "{round}"
        );
        assert_consistent(&storage).await;
    }
}
