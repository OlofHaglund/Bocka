//! Tests for editing a custom view (VL005). Expected values are the validation checks and
//! abuse cases of `user-stories/VL005-Edit-View.md` and `design/views.md` "Editing a
//! custom view". HTTP-level checks (session, Origin, status codes, headers,
//! rendering) are in `http/edit_view.rs`.

use super::{
    NOW, UNKNOWN, add, app,
    app::{
        add_task_tag, create_event, create_view, delete_view, get_view, list, remove_task_tag,
        save_event_as_template, update_view,
    },
    bounded, insert_tag, names_on, tag_handle, tag_names,
    views::{active, base, code, mk, refused_forms, task},
};
use crate::auth::tests::data::{look, remove_rows, seed_views, world};
use crate::{
    storage::file::Storage,
    tasks::{api::ViewDetail, custom_views::ViewForm, events::EventForm, views::View},
};

/// Everything stored about views and tags (every column of `views`, `view_tags` and
/// `tags`), to prove that nothing was written.
pub(super) async fn stored(storage: &Storage) -> String {
    world(storage).await
}

/// A form with a due-from date as its only condition.
fn dated(name: &str) -> ViewForm<'_> {
    ViewForm {
        due_from: "2026-11-01",
        ..base(name)
    }
}

/// The handles of a view's tags as `update_view` takes them.
fn handles(view: &ViewDetail) -> String {
    let ids: Vec<&str> = view.tags.iter().map(|t| t.id.as_str()).collect();
    ids.join(" ")
}

/// The form that saves `view` as it was read; `tags` is [`handles`] of it.
fn form_of<'a>(view: &'a ViewDetail, tags: &'a str) -> ViewForm<'a> {
    ViewForm {
        name: &view.name,
        match_mode: &view.match_mode,
        tags,
        start_from: &view.start_from,
        start_to: &view.start_to,
        due_from: &view.due_from,
        due_to: &view.due_to,
        window_basis: &view.window_basis,
        window_days: &view.window_days,
    }
}

/// Asserts that `get_view` returns the values of `form` and the tags named `tags`.
async fn assert_reads(storage: &Storage, handle: &str, form: &ViewForm<'_>, tags: &[&str]) {
    let got = get_view(storage, handle).await.unwrap();
    let names: Vec<&str> = got.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, tags, "{}", form.name);
    for tag in &got.tags {
        assert_eq!(tag.id, tag_handle(storage, &tag.name).await);
    }
    assert_eq!(got.id, handle);
    let sent = handles(&got);
    // The tags were compared by name above; every other field is compared here.
    assert_eq!(
        format!("{:?}", form_of(&got, &sent)),
        format!(
            "{:?}",
            ViewForm {
                tags: &sent,
                ..*form
            }
        )
    );
}

/// An event with the tag `tag` (a handle); returns its handle.
async fn event(storage: &Storage, name: &str, tag: &str) -> String {
    let form = EventForm {
        name,
        start: "2026-12-01",
        end: "2026-12-05",
        tags: tag,
        pauses: "",
    };
    create_event(storage, &form, Some(NOW)).await.unwrap().id
}

/// VL005: for every kind of condition `get_view` returns exactly what was stored
/// (tags sorted by name), and saving those values changes nothing.
#[tokio::test]
async fn saving_what_was_read_changes_nothing() {
    let storage = Storage::in_memory();
    let work = insert_tag(&storage, "Work").await;
    let home = insert_tag(&storage, "home").await;
    let both = format!("{work} {home}");
    let cases: Vec<(ViewForm<'_>, Vec<&str>)> = vec![
        (
            ViewForm {
                tags: &work,
                ..base("one tag")
            },
            vec!["Work"],
        ),
        (
            ViewForm {
                tags: &both,
                match_mode: "any",
                ..base("two tags")
            },
            vec!["home", "Work"],
        ),
        (
            ViewForm {
                start_from: "2026-11-01",
                ..base("start from")
            },
            vec![],
        ),
        (
            ViewForm {
                start_to: "2026-11-30",
                ..base("start to")
            },
            vec![],
        ),
        (
            ViewForm {
                due_from: "2000-01-01",
                ..base("due from")
            },
            vec![],
        ),
        (
            ViewForm {
                due_to: "2100-12-31",
                ..base("due to")
            },
            vec![],
        ),
        (
            ViewForm {
                window_basis: "due",
                window_days: "365",
                ..base("window due")
            },
            vec![],
        ),
        (
            ViewForm {
                window_basis: "start",
                window_days: "1",
                ..base("window start")
            },
            vec![],
        ),
        (
            ViewForm {
                match_mode: "any",
                tags: &both,
                start_from: "2026-11-01",
                start_to: "2026-11-02",
                due_from: "2026-11-03",
                due_to: "2026-11-04",
                window_basis: "start",
                window_days: "14",
                ..base("Everything \"<b>\" ' \u{00C5}")
            },
            vec!["home", "Work"],
        ),
    ];
    let mut views = Vec::new();
    for (form, _) in &cases {
        views.push(mk(&storage, form).await);
    }
    let before = stored(&storage).await;
    for ((form, tags), view) in cases.iter().zip(&views) {
        assert_reads(&storage, view, form, tags).await;
        let read = get_view(&storage, view).await.unwrap();
        let sent = handles(&read);
        let link = update_view(&storage, view, &form_of(&read, &sent))
            .await
            .unwrap();
        assert_eq!((&link.id, &link.name), (view, &read.name));
        assert_eq!(stored(&storage).await, before, "{}", form.name);
    }
}

/// VL005: every field can be changed and removed, the view lists the matching tasks
/// after each save, and the handle, pin, creation time and place in the pane stay.
/// Other views do not change.
#[tokio::test]
async fn every_field_can_be_changed_and_removed() {
    let storage = Storage::in_memory();
    task(
        &storage,
        "a",
        Some("2026-11-09"),
        Some("2026-11-02"),
        &["A", "B"],
    )
    .await;
    task(&storage, "b", Some("2026-11-20"), None, &["B"]).await;
    task(&storage, "c", None, Some("2026-11-10"), &["C"]).await;
    task(&storage, "plain", None, None, &[]).await;
    let (a, b, c) = (
        tag_handle(&storage, "A").await,
        tag_handle(&storage, "B").await,
        tag_handle(&storage, "C").await,
    );
    let (ab, bc) = (format!("{a} {b}"), format!("{b} {c}"));
    let first = mk(
        &storage,
        &ViewForm {
            tags: &b,
            ..base("first")
        },
    )
    .await;
    let full = ViewForm {
        tags: &ab,
        start_from: "2026-11-01",
        start_to: "2026-11-03",
        due_from: "2026-11-08",
        due_to: "2026-11-10",
        window_basis: "due",
        window_days: "7",
        ..base("edited")
    };
    let view = mk(&storage, &full).await;
    let last = mk(
        &storage,
        &ViewForm {
            tags: &c,
            ..base("last")
        },
    )
    .await;
    for v in [&view, &first] {
        app::set_pinned(&storage, &View::Custom(v.clone()), true)
            .await
            .unwrap();
    }
    let kept = || async {
        let id = view.clone();
        look(&storage, move |book| {
            let view = book.views.get(&id).unwrap();
            (view.created_at, view.pinned_at)
        })
        .await
    };
    let others = || async {
        (
            get_view(&storage, &first).await.unwrap(),
            get_view(&storage, &last).await.unwrap(),
        )
    };
    let (row, untouched) = (kept().await, others().await);
    assert!(row.1.is_some());
    assert_eq!(active(&storage, &view).await, ["a"]);

    let steps: Vec<(ViewForm<'_>, Vec<&str>, Vec<&str>)> = vec![
        // Each condition changed.
        (
            ViewForm {
                name: "renamed",
                ..full
            },
            vec!["A", "B"],
            vec!["a"],
        ),
        (
            ViewForm {
                match_mode: "any",
                ..full
            },
            vec!["A", "B"],
            vec!["a", "b"],
        ),
        (
            ViewForm {
                match_mode: "any",
                tags: &bc,
                ..full
            },
            vec!["B", "C"],
            vec!["a", "b", "c"],
        ),
        (
            ViewForm {
                due_from: "2026-11-10",
                ..full
            },
            vec!["A", "B"],
            vec![],
        ),
        (
            ViewForm {
                due_to: "2026-11-08",
                ..full
            },
            vec!["A", "B"],
            vec![],
        ),
        (
            ViewForm {
                start_from: "2026-11-03",
                ..full
            },
            vec!["A", "B"],
            vec![],
        ),
        (
            ViewForm {
                start_to: "2026-11-01",
                ..full
            },
            vec!["A", "B"],
            vec![],
        ),
        (
            ViewForm {
                window_basis: "start",
                ..full
            },
            vec!["A", "B"],
            vec![],
        ),
        // The conditions removed one after another, down to each one alone.
        (
            ViewForm {
                window_basis: "",
                window_days: "",
                ..full
            },
            vec!["A", "B"],
            vec!["a"],
        ),
        (
            ViewForm {
                tags: "",
                window_basis: "",
                window_days: "",
                start_from: "",
                start_to: "",
                due_to: "",
                ..full
            },
            vec![],
            vec!["a", "b"],
        ),
        (
            ViewForm {
                due_to: "2026-11-19",
                ..base("edited")
            },
            vec![],
            vec!["a"],
        ),
        (
            ViewForm {
                start_from: "2026-11-03",
                ..base("edited")
            },
            vec![],
            vec!["c"],
        ),
        (
            ViewForm {
                start_to: "2026-11-30",
                ..base("edited")
            },
            vec![],
            vec!["a", "c"],
        ),
        (
            ViewForm {
                window_basis: "due",
                window_days: "30",
                ..base("edited")
            },
            vec![],
            vec!["a", "b"],
        ),
        (
            ViewForm {
                window_basis: "due",
                window_days: "1",
                ..base("edited")
            },
            vec![],
            vec!["a"],
        ),
        (
            ViewForm {
                tags: &c,
                ..base("edited")
            },
            vec!["C"],
            vec!["c"],
        ),
        // And all of them back.
        (full, vec!["A", "B"], vec!["a"]),
    ];
    for (i, (form, tags, tasks)) in steps.iter().enumerate() {
        let link = update_view(&storage, &view, form).await.unwrap();
        assert_eq!((&link.id, link.name.as_str()), (&view, form.name), "{i}");
        assert_reads(&storage, &view, form, tags).await;
        assert_eq!(active(&storage, &view).await, *tasks, "step {i}");
        assert_eq!(kept().await, row, "step {i}");
        let l = list(&storage, View::All, "UTC", Some(NOW)).await.unwrap();
        let pane: Vec<&str> = l.views.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(pane, ["first", form.name, "last"], "step {i}");
        assert_eq!(l.pinned.len(), 2, "step {i}");
    }
    assert_eq!(others().await, untouched);
}

/// VL005: the name is trimmed, and stays free for the view itself, also in another
/// case; the name of another view or of an event, in any case, is `view_name_taken`
/// and changes nothing. A name given up by a rename can be used again.
#[tokio::test]
async fn only_names_of_others_are_taken() {
    let storage = Storage::in_memory();
    let tag = insert_tag(&storage, "T").await;
    event(&storage, "Trip", &tag).await;
    let named = |name| ViewForm {
        tags: &tag,
        ..base(name)
    };
    let view = mk(&storage, &named("Mine")).await;
    mk(&storage, &named("Other")).await;
    for name in ["Mine", "MINE", "  mine  "] {
        let link = update_view(&storage, &view, &named(name)).await.unwrap();
        assert_eq!(link.name, name.trim());
        assert_eq!(get_view(&storage, &view).await.unwrap().name, name.trim());
    }
    let before = stored(&storage).await;
    for name in ["Other", "other", " OTHER ", "Trip", "tRIP"] {
        let form = ViewForm {
            match_mode: "any",
            due_from: "2026-11-01",
            ..base(name)
        };
        let r = update_view(&storage, &view, &form).await;
        assert_eq!(code(&r), "view_name_taken", "{name}");
        assert_eq!(stored(&storage).await, before, "{name}");
    }
    update_view(&storage, &view, &named("New name"))
        .await
        .unwrap();
    // The key moved with the name.
    let r = create_view(&storage, &named("NEW NAME"), Some(NOW)).await;
    assert_eq!(code(&r), "view_name_taken");
    let r = create_view(&storage, &named("Mine"), Some(NOW)).await;
    assert_eq!(code(&r), "ok");
}

/// VL005-A3: whatever `create_view` refuses, `update_view` refuses with the same
/// code, and the view, its tags and all others stay as they were.
#[tokio::test]
async fn every_rule_of_creating_holds_for_an_edit() {
    let storage = Storage::in_memory();
    let t = insert_tag(&storage, "T").await;
    let view = mk(
        &storage,
        &ViewForm {
            tags: &t,
            due_from: "2026-11-01",
            ..base("Kept")
        },
    )
    .await;
    let before = stored(&storage).await;
    let long_name = "n".repeat(51);
    let eleven: String = (1..=11)
        .map(|i| format!("00000000-0000-4000-8000-{i:012x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let one_gone = format!("{t} {UNKNOWN}");
    let mut cases = refused_forms(&t, &long_name, &eleven);
    for tags in [UNKNOWN, &one_gone, &view] {
        cases.push((ViewForm { tags, ..base("t") }, "tag_gone"));
    }
    for (form, want) in &cases {
        let created = create_view(&storage, form, Some(NOW)).await;
        let changed = update_view(&storage, &view, form).await;
        assert_eq!(code(&created), *want, "{form:?}");
        assert_eq!(code(&changed), *want, "{form:?}");
        assert_eq!(stored(&storage).await, before, "{form:?}");
    }
}

/// VL005: the limits on creating do not apply: a view can be edited when there are 20
/// views, many times within a minute, and right after the creation rate was used up.
/// Editing does not use up the creation rate either.
#[tokio::test]
async fn editing_is_not_limited_like_creating() {
    let storage = Storage::in_memory();
    seed_views(&storage, 14).await;
    let mut view = String::new();
    for name in ["n1", "n2", "n3", "n4", "n5"] {
        view = create_view(&storage, &dated(name), None).await.unwrap().id;
    }
    let r = create_view(&storage, &dated("n6"), None).await;
    assert_eq!(code(&r), "view_rate");
    for i in 0..10 {
        let name = format!("edit {i}");
        update_view(&storage, &view, &dated(&name)).await.unwrap();
    }
    seed_views(&storage, 1).await;
    let total = look(&storage, |book| book.views.len()).await;
    assert_eq!(total, 20);
    let r = create_view(&storage, &dated("21st"), None).await;
    assert_eq!(code(&r), "view_limit");
    update_view(&storage, &view, &dated("at the limit"))
        .await
        .unwrap();
    assert_eq!(
        get_view(&storage, &view).await.unwrap().name,
        "at the limit"
    );

    // Edits of old views leave the whole rate for creating.
    remove_rows(&storage, |book| &mut book.views, |_| true).await;
    let old = create_view(&storage, &dated("old"), Some(NOW - 3600))
        .await
        .unwrap()
        .id;
    for i in 0..6 {
        let name = format!("old {i}");
        update_view(&storage, &old, &dated(&name)).await.unwrap();
    }
    for i in 0..5 {
        let name = format!("new {i}");
        let r = create_view(&storage, &dated(&name), None).await;
        assert_eq!(code(&r), "ok", "{i}");
    }
}

/// VL005-A4: a tag that only the edited view used is deleted when the view drops it;
/// one that a task, another view, an event or an event template uses stays, and so
/// does one the view keeps. A refused save deletes no tag.
#[tokio::test]
async fn only_tags_nothing_else_uses_are_deleted() {
    let storage = Storage::in_memory();
    let task_handle = add(&storage, "row", None, None).await;
    add_task_tag(&storage, &task_handle, "by-task", None)
        .await
        .unwrap();
    for name in ["alone", "kept", "by-view", "by-event", "by-template"] {
        insert_tag(&storage, name).await;
    }
    event(&storage, "E", &tag_handle(&storage, "by-event").await).await;
    let source = event(
        &storage,
        "Source",
        &tag_handle(&storage, "by-template").await,
    )
    .await;
    save_event_as_template(&storage, &source, None)
        .await
        .unwrap();
    app::delete_event(&storage, &source).await.unwrap();
    let by_view = tag_handle(&storage, "by-view").await;
    mk(
        &storage,
        &ViewForm {
            tags: &by_view,
            ..base("other")
        },
    )
    .await;
    let mut all = Vec::new();
    for name in tag_names(&storage).await {
        all.push(tag_handle(&storage, &name).await);
    }
    assert_eq!(all.len(), 6);
    let all = all.join(" ");
    let view = mk(
        &storage,
        &ViewForm {
            tags: &all,
            ..base("edited")
        },
    )
    .await;

    let before = stored(&storage).await;
    let refused = ViewForm {
        due_from: "2026-11-01",
        ..base("other")
    };
    let r = update_view(&storage, &view, &refused).await;
    assert_eq!(code(&r), "view_name_taken");
    assert_eq!(stored(&storage).await, before);

    let kept = tag_handle(&storage, "kept").await;
    let form = ViewForm {
        tags: &kept,
        ..base("edited")
    };
    update_view(&storage, &view, &form).await.unwrap();
    assert_reads(&storage, &view, &form, &["kept"]).await;
    assert_eq!(
        tag_names(&storage).await,
        ["by-event", "by-task", "by-template", "by-view", "kept"]
    );
    assert_eq!(names_on(&storage, &task_handle).await, ["by-task"]);
}

/// VL005-A4 with sub tags (TA003): dropping the last use of a sub tag deletes it and
/// its main tag when nothing uses that either; the main tag stays when the view, a
/// task or another sub tag uses it.
#[tokio::test]
async fn dropping_a_sub_tag_cleans_up_its_main_tag() {
    let storage = Storage::in_memory();
    let row = add(&storage, "row", None, None).await;
    for name in ["solo/sub", "own/sub", "busy/sub", "busy", "two/x", "two/y"] {
        add_task_tag(&storage, &row, name, None).await.unwrap();
    }
    let mut subs = Vec::new();
    for name in ["solo/sub", "own/sub", "busy/sub", "two/x"] {
        subs.push(tag_handle(&storage, name).await);
    }
    let subs = subs.join(" ");
    let view = mk(
        &storage,
        &ViewForm {
            tags: &subs,
            ..base("v")
        },
    )
    .await;
    for name in ["solo/sub", "own/sub", "busy/sub", "two/x"] {
        let tag = tag_handle(&storage, name).await;
        remove_task_tag(&storage, &row, &tag).await.unwrap();
    }
    assert_eq!(
        tag_names(&storage).await.len(),
        9,
        "the view keeps them all"
    );

    // From `own/sub` to its main tag `own`, the others dropped.
    let own = tag_handle(&storage, "own").await;
    let form = ViewForm {
        tags: &own,
        ..base("v")
    };
    update_view(&storage, &view, &form).await.unwrap();
    assert_reads(&storage, &view, &form, &["own"]).await;
    assert_eq!(
        tag_names(&storage).await,
        ["busy", "own", "two", "two/y"],
        "solo went with solo/sub"
    );

    // A main tag and its sub tag dropped together.
    let (busy, y) = (
        tag_handle(&storage, "busy").await,
        tag_handle(&storage, "two/y").await,
    );
    let two = format!("{} {y}", tag_handle(&storage, "two").await);
    update_view(&storage, &view, &ViewForm { tags: &two, ..form })
        .await
        .unwrap();
    for tag in [&busy, &y] {
        remove_task_tag(&storage, &row, tag).await.unwrap();
    }
    assert_eq!(tag_names(&storage).await, ["two", "two/y"]);
    let dated = ViewForm {
        due_from: "2026-11-01",
        ..base("v")
    };
    update_view(&storage, &view, &dated).await.unwrap();
    assert!(tag_names(&storage).await.is_empty());
}

/// VL005-A3: only a custom view can be read or changed: the handle of an event, tag or
/// task, a default view, a deleted view and unknown or malformed values are
/// `view_gone` for both functions, and nothing is written.
#[tokio::test]
async fn anything_but_a_custom_view_is_gone() {
    let storage = Storage::in_memory();
    let task_handle = task(&storage, "row", None, None, &["T"]).await;
    let tag = tag_handle(&storage, "T").await;
    let event = event(&storage, "E", &tag).await;
    let dated = ViewForm {
        due_from: "2026-11-01",
        ..base("v")
    };
    let view = mk(&storage, &dated).await;
    let deleted = mk(
        &storage,
        &ViewForm {
            name: "deleted",
            ..dated
        },
    )
    .await;
    delete_view(&storage, &deleted).await.unwrap();

    let before = stored(&storage).await;
    let change = ViewForm {
        tags: &tag,
        ..base("changed")
    };
    for handle in [
        event,
        tag.clone(),
        task_handle,
        deleted,
        UNKNOWN.to_owned(),
        view[1..].to_owned(),
        format!("custom:{view}"),
        format!("{{{view}}}"),
        format!(" {view}"),
        format!("{view}\0"),
        format!("{view}' OR '1'='1"),
        view.replace('-', ""),
        "today".to_owned(),
        "tomorrow".to_owned(),
        "all".to_owned(),
        String::new(),
        "%".to_owned(),
        "a".repeat(10_000),
    ] {
        let read = get_view(&storage, &handle).await;
        assert_eq!(code(&read), "view_gone", "{handle:.60}");
        let changed = update_view(&storage, &handle, &change).await;
        assert_eq!(code(&changed), "view_gone", "{handle:.60}");
    }
    assert_eq!(stored(&storage).await, before);
}

/// Two versions of one view that differ in every field: name, mode, tags, dates and
/// window. `a` and `b` are lists of tag handles.
fn versions<'a>(a: &'a str, b: &'a str) -> [ViewForm<'a>; 2] {
    [
        ViewForm {
            tags: a,
            start_from: "2026-01-01",
            due_from: "2026-01-02",
            window_basis: "due",
            window_days: "1",
            ..base("Version A")
        },
        ViewForm {
            match_mode: "any",
            tags: b,
            start_to: "2026-02-01",
            due_to: "2026-02-02",
            window_basis: "start",
            window_days: "2",
            ..base("Version B")
        },
    ]
}

/// Whether `got` is `form` in every field, tags included (in any order).
fn is_version(got: &ViewDetail, form: &ViewForm<'_>) -> bool {
    let sent = handles(got);
    let (mut have, mut want): (Vec<&str>, Vec<&str>) =
        (sent.split(' ').collect(), form.tags.split(' ').collect());
    have.sort_unstable();
    want.sort_unstable();
    have == want
        && format!("{:?}", form_of(got, "")) == format!("{:?}", ViewForm { tags: "", ..*form })
}

/// Four tags that a task uses, as two lists of two handles.
async fn two_tag_lists(storage: &Storage) -> (String, String) {
    task(storage, "row", None, None, &["a1", "a2", "b1", "b2"]).await;
    let mut h = Vec::new();
    for name in ["a1", "a2", "b1", "b2"] {
        h.push(tag_handle(storage, name).await);
    }
    (format!("{} {}", h[0], h[1]), format!("{} {}", h[2], h[3]))
}

/// VL005-A4: simultaneous saves of one view all succeed and leave one of the two
/// versions, complete.
#[tokio::test]
async fn simultaneous_saves_leave_one_complete_version() {
    let storage = Storage::in_memory();
    let (a, b) = two_tag_lists(&storage).await;
    let view = mk(&storage, &versions(&a, &b)[0]).await;
    for round in 0..5 {
        let results = bounded(async {
            let mut joins = Vec::new();
            for i in 0..10 {
                let (storage, view, a, b) = (storage.clone(), view.clone(), a.clone(), b.clone());
                joins.push(tokio::spawn(async move {
                    code(&update_view(&storage, &view, &versions(&a, &b)[i % 2]).await)
                }));
            }
            let mut out = Vec::new();
            for j in joins {
                out.push(j.await.unwrap());
            }
            out
        })
        .await;
        assert!(results.iter().all(|c| c == "ok"), "{round}: {results:?}");
        let got = get_view(&storage, &view).await.unwrap();
        assert!(
            versions(&a, &b).iter().any(|v| is_version(&got, v)),
            "{round}: mixed {got:?}"
        );
    }
}

/// VL005-A4: reading a view while it is being saved gives one of the versions,
/// complete: a mixed one would be stored by the next save from that dialog.
#[tokio::test]
async fn reading_during_a_save_gives_one_complete_version() {
    let storage = Storage::in_memory();
    let (a, b) = two_tag_lists(&storage).await;
    let view = mk(&storage, &versions(&a, &b)[0]).await;
    let writer = tokio::spawn({
        let (storage, view, a, b) = (storage.clone(), view.clone(), a.clone(), b.clone());
        async move {
            for i in 0..300 {
                update_view(&storage, &view, &versions(&a, &b)[i % 2])
                    .await
                    .unwrap();
            }
        }
    });
    bounded(async {
        while !writer.is_finished() {
            let got = get_view(&storage, &view).await.unwrap();
            assert!(
                versions(&a, &b).iter().any(|v| is_version(&got, v)),
                "mixed {got:?}"
            );
        }
        writer.await.unwrap();
    })
    .await;
}

/// VL005-A4: two views renamed to one name at the same time: one gets it, the other is
/// `view_name_taken` (no server error) and keeps its old version.
#[tokio::test]
async fn simultaneous_renames_to_one_name_have_one_winner() {
    let storage = Storage::in_memory();
    let one = mk(&storage, &dated("one")).await;
    let two = mk(&storage, &dated("two")).await;
    let (x, y) = (dated("Same"), dated("SAME"));
    let (r1, r2) = bounded(async {
        tokio::join!(
            update_view(&storage, &one, &x),
            update_view(&storage, &two, &y)
        )
    })
    .await;
    let mut codes = [code(&r1), code(&r2)];
    codes.sort();
    assert_eq!(codes, ["ok", "view_name_taken"]);
    let (loser, name) = if r1.is_err() {
        (&one, "one")
    } else {
        (&two, "two")
    };
    assert_eq!(get_view(&storage, loser).await.unwrap().name, name);
}

/// VL005-A4: an edit drops the last use of a tag while a task gets that tag: both
/// succeed, and the task has the tag afterwards.
#[tokio::test]
async fn a_tag_given_to_a_task_during_the_edit_survives() {
    let storage = Storage::in_memory();
    let row = add(&storage, "row", None, None).await;
    let dated = ViewForm {
        due_from: "2026-11-01",
        ..base("v")
    };
    let view = mk(&storage, &dated).await;
    for round in 0..10 {
        let name = format!("tag{round}");
        let tag = insert_tag(&storage, &name).await;
        let tagged = ViewForm {
            tags: &tag,
            ..dated
        };
        update_view(&storage, &view, &tagged).await.unwrap();
        let (edit, add) = bounded(async {
            tokio::join!(
                update_view(&storage, &view, &dated),
                add_task_tag(&storage, &row, &name, Some(NOW + 100 * round))
            )
        })
        .await;
        assert_eq!((code(&edit), code(&add)), ("ok".into(), "ok".into()));
        assert_eq!(names_on(&storage, &row).await, [name.as_str()], "{round}");
        let tag = tag_handle(&storage, &name).await;
        remove_task_tag(&storage, &row, &tag).await.unwrap();
        assert!(tag_names(&storage).await.is_empty());
    }
}
