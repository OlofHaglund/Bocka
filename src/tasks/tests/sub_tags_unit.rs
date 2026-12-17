//! Pure tests of the sub-tag syntax (TA003, `design/tags.md` "Sub tags"):
//! `tasks::tags` with `/` in names. No database. The expected values are the
//! validation checks of `user-stories/TA003-Sub-Tags.md` and abuse case A2.

use crate::tasks::{
    messages::task_error_message,
    tags::{
        TAG_DEPTH, TAG_MAX, TAG_NAME_MAX, TAG_SEPARATOR, TagError, TitleInputError, ancestor_names,
        is_tag_prefix, parent_name, parse_title, validate_tag_name,
    },
};

/// Splits a title and returns (title, tags) or the error.
fn split(raw: &str) -> Result<(String, Vec<String>), TitleInputError> {
    parse_title(raw).map(|p| (p.title, p.tags))
}

/// TA003: the documented limits and the separator.
#[test]
fn limits_are_the_documented_ones() {
    assert_eq!(TAG_MAX, 30);
    assert_eq!(TAG_NAME_MAX, 60);
    assert_eq!(TAG_DEPTH, 3);
    assert_eq!(TAG_SEPARATOR, '/');
}

/// TA003: the owner's example `#åka-iväg/hemkomst` is one tag, and the text
/// around it stays the title.
#[test]
fn owners_example_is_one_sub_tag() {
    assert_eq!(
        split("Boka taxi #åka-iväg/hemkomst").unwrap(),
        ("Boka taxi".into(), vec!["åka-iväg/hemkomst".to_owned()])
    );
    assert_eq!(
        validate_tag_name("åka-iväg/hemkomst").unwrap(),
        "åka-iväg/hemkomst"
    );
}

/// TA003: three segments are accepted, in a title and as a name.
#[test]
fn three_segments_are_accepted() {
    assert_eq!(
        split("x #a/b/c").unwrap(),
        ("x".into(), vec!["a/b/c".to_owned()])
    );
    assert_eq!(validate_tag_name("a/b/c").unwrap(), "a/b/c");
    assert_eq!(validate_tag_name("  a/b  ").unwrap(), "a/b");
}

/// TA003-A1: a fourth segment is `tag_depth`, in a title and as a name; many
/// segments within 60 characters too.
#[test]
fn four_segments_are_tag_depth() {
    assert_eq!(
        split("x #a/b/c/d").unwrap_err(),
        TitleInputError::Tag(TagError::Depth)
    );
    assert_eq!(validate_tag_name("a/b/c/d").unwrap_err(), TagError::Depth);
    let many = vec!["a"; 30].join("/");
    assert!(many.chars().count() <= 60);
    assert_eq!(validate_tag_name(&many).unwrap_err(), TagError::Depth);
    assert_eq!(TagError::Depth.code(), "tag_depth");
}

/// TA003-A1: a 31-character segment and a 61-character name are `tag_long`; 30
/// per segment and 60 in all are accepted.
#[test]
fn long_segments_and_names_are_tag_long() {
    let s30 = "s".repeat(30);
    let s31 = "s".repeat(31);
    // Segment boundaries, at each level.
    assert!(validate_tag_name(&s30).is_ok());
    assert_eq!(validate_tag_name(&s31).unwrap_err(), TagError::Long);
    assert!(validate_tag_name(&format!("a/{s30}")).is_ok());
    assert_eq!(
        validate_tag_name(&format!("a/{s31}")).unwrap_err(),
        TagError::Long
    );
    assert_eq!(
        validate_tag_name(&format!("{s31}/a")).unwrap_err(),
        TagError::Long
    );
    assert_eq!(
        split(&format!("x #a/{s31}")).unwrap_err(),
        TitleInputError::Tag(TagError::Long)
    );
    // Whole-name boundaries: 60 is fine, 61 is too long.
    let n60 = format!("{}/{}", "a".repeat(29), "b".repeat(30));
    assert_eq!(n60.chars().count(), 60);
    assert!(validate_tag_name(&n60).is_ok());
    assert!(split(&format!("x #{n60}")).is_ok());
    let n61 = format!("{}/{}", "a".repeat(30), "b".repeat(30));
    assert_eq!(n61.chars().count(), 61);
    assert_eq!(validate_tag_name(&n61).unwrap_err(), TagError::Long);
    assert_eq!(
        split(&format!("x #{n61}")).unwrap_err(),
        TitleInputError::Tag(TagError::Long)
    );
    // Three segments of 20 plus two separators: 62 characters, too long.
    let n62 = vec!["c".repeat(20); 3].join("/");
    assert_eq!(validate_tag_name(&n62).unwrap_err(), TagError::Long);
    // Characters, not bytes: 60 two-byte letters are fine.
    let wide = format!("{}/{}", "å".repeat(29), "ä".repeat(30));
    assert!(validate_tag_name(&wide).is_ok());
}

/// AS-67 (developer): the error order is name over 60 (`tag_long`), shape
/// (`tag_name`), depth (`tag_depth`), segment over 30 (`tag_long`).
#[test]
fn error_order_is_length_shape_depth_segment() {
    // Over 60 with a bad shape: tag_long first.
    assert_eq!(
        validate_tag_name(&format!("{}!", "a".repeat(61))).unwrap_err(),
        TagError::Long
    );
    assert_eq!(
        validate_tag_name(&"/".repeat(61)).unwrap_err(),
        TagError::Long
    );
    // Bad shape and four segments: tag_name before tag_depth.
    assert_eq!(validate_tag_name("a/b/c/d/").unwrap_err(), TagError::Name);
    assert_eq!(validate_tag_name("a//b/c/d").unwrap_err(), TagError::Name);
    // Four segments with a 31-character one (within 60): tag_depth before tag_long.
    let name = format!("a/b/c/{}", "d".repeat(31));
    assert!(name.chars().count() <= 60);
    assert_eq!(validate_tag_name(&name).unwrap_err(), TagError::Depth);
}

/// TA003-A1: 1000 segments and 10 000 characters are rejected quickly, never
/// accepted, in a title too.
#[test]
fn huge_names_are_rejected() {
    let thousand = vec!["a"; 1000].join("/");
    assert_eq!(validate_tag_name(&thousand).unwrap_err(), TagError::Long);
    let ten_k = "a".repeat(10_000);
    assert_eq!(validate_tag_name(&ten_k).unwrap_err(), TagError::Long);
    let deep_ten_k = vec!["ab"; 3334].join("/");
    assert_eq!(validate_tag_name(&deep_ten_k).unwrap_err(), TagError::Long);
    assert!(split(&format!("x #{thousand}")).is_err());
    assert!(split(&format!("x #{ten_k}")).is_err());
    assert!(!is_tag_prefix(&thousand));
    assert!(!is_tag_prefix(&ten_k));
}

/// TA003-A2: a leading, trailing or doubled `/`, a backslash, dots and lookalike
/// slashes (U+2215, U+FF0F, U+2044) are not tags: the word stays in the title.
#[test]
fn malformed_slashes_stay_plain_text() {
    for word in [
        "#/a",
        "#a/",
        "#a//b",
        "#a/b/",
        "#a\\b",
        "#a\u{2215}b",
        "#a\u{FF0F}b",
        "#a\u{2044}b",
        "#a/../b",
        "#a/./b",
        "#/",
        "#//",
        "#a/b//c",
        "#a/ b",
        "#a/#b",
    ] {
        let raw = format!("x {word}");
        let (title, tags) = split(&raw).unwrap();
        assert!(tags.is_empty(), "{word:?} made tags {tags:?}");
        assert_eq!(title, raw, "{word:?}");
    }
}

/// TA003-A2: the same inputs given as a name (the "+" list, restore) are
/// `tag_name`, never accepted.
#[test]
fn malformed_slashes_as_names_are_tag_name() {
    for name in [
        "/a",
        "a/",
        "a//b",
        "a/b/",
        "a\\b",
        "a\u{2215}b",
        "a\u{FF0F}b",
        "a/../b",
        "/",
        "a/ /b",
        "a/\u{200b}/b",
    ] {
        assert_eq!(validate_tag_name(name), Err(TagError::Name), "{name:?}");
    }
}

/// TA003-A2: `#ÅKA/x` and `#åka/x` in one title are one tag in the first
/// spelling.
#[test]
fn case_variants_of_a_sub_tag_collapse() {
    assert_eq!(
        split("x #ÅKA/x #åka/x #Åka/X").unwrap(),
        ("x".into(), vec!["ÅKA/x".to_owned()])
    );
    // A sub tag and its parent are two different tags.
    assert_eq!(
        split("x #a #a/b").unwrap(),
        ("x".into(), vec!["a".to_owned(), "a/b".to_owned()])
    );
}

/// TA003: a title that is only sub tags is empty afterwards.
#[test]
fn a_title_of_only_sub_tags_is_empty() {
    assert!(matches!(
        split("#a/b #c/d/e").unwrap_err(),
        TitleInputError::Title(_)
    ));
}

/// TA003: the parent and the ancestors of a name.
#[test]
fn parent_and_ancestor_names() {
    assert_eq!(parent_name("a"), None);
    assert_eq!(parent_name("a/b"), Some("a"));
    assert_eq!(parent_name("a/b/c"), Some("a/b"));
    assert_eq!(ancestor_names("a"), Vec::<&str>::new());
    assert_eq!(ancestor_names("a/b"), ["a"]);
    assert_eq!(ancestor_names("a/b/c"), ["a", "a/b"]);
    assert_eq!(
        ancestor_names("åka-iväg/hemkomst/Taxi"),
        ["åka-iväg", "åka-iväg/hemkomst"]
    );
}

/// TA003: what may be typed while autocompleting: `a/` is a prefix, a fourth
/// segment, a 31-character segment, 61 characters and other characters are not.
#[test]
fn search_prefixes() {
    for ok in ["", "a", "a/", "a/b", "a/b/", "a/b/c", "åka-iväg/"] {
        assert!(is_tag_prefix(ok), "{ok:?}");
    }
    let s31 = "s".repeat(31);
    for bad in [
        "a/b/c/",
        "a/b/c/d",
        s31.as_str(),
        "a\u{2215}b",
        "a\\b",
        "a%",
        "a b",
        "#a",
    ] {
        assert!(!is_tag_prefix(bad), "{bad:?}");
    }
    let n61 = format!("{}/{}", "a".repeat(30), "b".repeat(30));
    assert!(!is_tag_prefix(&n61));
}

/// TA003: the new code has a message, and the changed ones mention the levels.
#[test]
fn messages_for_the_sub_tag_codes() {
    let depth = task_error_message("tag_depth");
    assert!(depth.contains('3'), "{depth}");
    let long = task_error_message("tag_long");
    assert!(long.contains("30") && long.contains("60"), "{long}");
    assert_ne!(depth, task_error_message("no_such_code"));
}
