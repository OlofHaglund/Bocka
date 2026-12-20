//! Pure tests of custom views (VL002, `design/views.md`): `tasks::custom_views`,
//! and the `tag:` and `custom:` values of `View::parse` (TA002, VL002). No
//! database.

use super::validation::{JOINED, hidden_texts};
use crate::tasks::{
    custom_views::{
        MatchMode, ViewError, ViewForm, WindowBasis, parse_mode, parse_range, parse_tag_handles,
        parse_window, validate_name, validate_view,
    },
    validation::DateError,
    views::View,
};

/// A well-formed handle, number `n`.
fn handle(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

/// A form with a name, mode `all`, and nothing else set.
fn form(name: &str) -> ViewForm<'_> {
    ViewForm {
        name,
        match_mode: "all",
        tags: "",
        start_from: "",
        start_to: "",
        due_from: "",
        due_to: "",
        window_basis: "",
        window_days: "",
    }
}

/// The error code of validating `f`, or `"ok"`.
fn code(f: &ViewForm<'_>) -> String {
    validate_view(f).map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// VL002: names are trimmed, 1 to 50 characters, no control or format
/// characters.
#[test]
fn view_names() {
    for raw in ["", " ", "\t\n", "\u{3000}"] {
        assert_eq!(validate_name(raw), Err(ViewError::NameEmpty), "{raw:?}");
    }
    assert_eq!(validate_name(&"n".repeat(51)), Err(ViewError::NameLong));
    assert_eq!(
        validate_name(&"\u{1F642}".repeat(51)),
        Err(ViewError::NameLong)
    );
    for raw in [
        "a\nb",
        "a\0b",
        "a\u{202E}b",
        "a\u{200B}b",
        "a\tb",
        "a\u{007F}b",
    ] {
        assert_eq!(validate_name(raw), Err(ViewError::NameChars), "{raw:?}");
    }
    assert_eq!(validate_name(&"n".repeat(50)), Ok("n".repeat(50)));
    assert_eq!(
        validate_name(&"\u{1F642}".repeat(50))
            .unwrap()
            .chars()
            .count(),
        50
    );
    assert_eq!(
        validate_name("  padded name \n"),
        Ok("padded name".to_owned())
    );
    // Hostile text is a valid name (it is only ever shown as text).
    for raw in [
        "<script>alert(1)</script>",
        "\" onmouseover=x x=\"",
        "javascript:alert(1)",
        "'; DROP TABLE views;--",
        "../../login",
    ] {
        assert_eq!(validate_name(raw), Ok(raw.to_owned()));
    }
}

/// task-model.md "Joining characters": names of views, events and templates follow
/// the same rule as titles.
#[test]
fn names_allow_joiners_only_between_visible_non_ascii_characters() {
    for raw in JOINED {
        assert_eq!(validate_name(raw).as_deref(), Ok(raw), "{raw:?}");
    }
    for raw in hidden_texts() {
        assert_eq!(validate_name(&raw), Err(ViewError::NameChars), "{raw:?}");
    }
}

/// VL002-A4, A9: the rolling window: basis `due` or `start` (exact lowercase) and
/// 1 to 365 days as ASCII digits, both or neither.
#[test]
fn window_values() {
    assert_eq!(parse_window("", ""), Ok(None));
    assert_eq!(parse_window("due", "1"), Ok(Some((WindowBasis::Due, 1))));
    assert_eq!(parse_window("due", "7"), Ok(Some((WindowBasis::Due, 7))));
    assert_eq!(
        parse_window("start", "365"),
        Ok(Some((WindowBasis::Start, 365)))
    );
    for days in [
        "",
        "0",
        "-1",
        "+7",
        "366",
        "1e3",
        "\u{FF11}\u{FF10}",
        "7 ",
        " 7",
        "2147483647",
        "99999999999",
        "'; select pg_sleep(60)",
        "7.0",
        "0x10",
        "seven",
        "1\0",
        "\u{0667}",
    ] {
        assert_eq!(
            parse_window("due", days),
            Err(ViewError::Window),
            "days {days:?}"
        );
    }
    for basis in [
        "Due", "DUE", "x", "due; --", " due", "due ", "start\0", "both",
    ] {
        assert_eq!(
            parse_window(basis, "7"),
            Err(ViewError::Window),
            "basis {basis:?}"
        );
    }
    // Days without a basis, and a basis without days.
    assert_eq!(parse_window("", "7"), Err(ViewError::Window));
    assert_eq!(parse_window("due", ""), Err(ViewError::Window));
    assert_eq!(parse_window("start", ""), Err(ViewError::Window));
}

/// VL002: the combination setting is exactly `all` or `any`.
#[test]
fn match_modes() {
    assert_eq!(parse_mode("all"), Ok(MatchMode::All));
    assert_eq!(parse_mode("any"), Ok(MatchMode::Any));
    for raw in [
        "ALL",
        "Any",
        "xor",
        "all OR 1=1",
        "",
        " all",
        "all ",
        "all\0",
        "and",
        "or",
    ] {
        assert_eq!(parse_mode(raw), Err(ViewError::Mode), "{raw:?}");
    }
}

/// VL002: a range is a condition when at least one end is set; from after to is
/// `date_order`; both ends may be equal; each end follows the date rules.
#[test]
fn date_ranges() {
    let r = parse_range("", "").unwrap();
    assert!(!r.is_set());
    assert!(parse_range("2026-11-10", "").unwrap().is_set());
    assert!(parse_range("", "2026-11-10").unwrap().is_set());
    assert!(parse_range("2026-11-10", "2026-11-10").unwrap().is_set());
    assert!(parse_range("2026-11-09", "2026-11-10").is_ok());
    assert_eq!(
        parse_range("2026-11-11", "2026-11-10"),
        Err(DateError::Order)
    );
    assert_eq!(parse_range("2026-02-30", ""), Err(DateError::Invalid));
    assert_eq!(parse_range("", "2026-1-5"), Err(DateError::Invalid));
    assert_eq!(parse_range("1999-12-31", ""), Err(DateError::Range));
    assert_eq!(parse_range("", "2101-01-01"), Err(DateError::Range));
    assert!(parse_range("2000-01-01", "2100-12-31").is_ok());
}

/// VL002: tag handles are separated by whitespace; a malformed one is `tag_gone`;
/// duplicates count once (also in another case); 10 are accepted and 11 are
/// `view_tags`.
#[test]
fn tag_handle_lists() {
    assert_eq!(parse_tag_handles("").unwrap(), Vec::<String>::new());
    assert_eq!(parse_tag_handles("  \t ").unwrap(), Vec::<String>::new());
    let (a, b) = (handle(1), handle(2));
    assert_eq!(
        parse_tag_handles(&format!("{a} {b}\n{a}")).unwrap(),
        [a.clone(), b.clone()]
    );
    assert_eq!(
        parse_tag_handles(&a.to_uppercase()).unwrap(),
        std::slice::from_ref(&a),
        "handles are canonicalised to lowercase"
    );
    assert_eq!(
        parse_tag_handles(&format!("{a} {}", a.to_uppercase()))
            .unwrap()
            .len(),
        1
    );
    for bad in [
        "x",
        "1",
        "{00000000-0000-4000-8000-000000000001}",
        "'; DROP TABLE tags;--",
        "00000000-0000-4000-8000-00000000000g",
    ] {
        let err = parse_tag_handles(&format!("{a} {bad}")).unwrap_err();
        assert_eq!(err.code(), "tag_gone", "{bad:?}");
    }
    let ten: Vec<String> = (1..=10).map(handle).collect();
    assert_eq!(parse_tag_handles(&ten.join(" ")).unwrap().len(), 10);
    let eleven: Vec<String> = (1..=11).map(handle).collect();
    assert_eq!(
        parse_tag_handles(&eleven.join(" ")).unwrap_err().code(),
        "view_tags"
    );
    // Eleven words but only ten distinct handles are fine.
    let repeated = format!("{} {}", ten.join(" "), ten[0]);
    assert_eq!(parse_tag_handles(&repeated).unwrap().len(), 10);
}

/// VL002-A9: no condition at all is `view_empty`; each kind of condition alone is
/// enough; an unknown mode, a bad window, bad dates and bad names fail with their
/// codes.
#[test]
fn whole_form_validation() {
    assert_eq!(code(&form("v")), "view_empty");
    let h = handle(1);
    assert_eq!(
        code(&ViewForm {
            tags: &h,
            ..form("v")
        }),
        "ok"
    );
    assert_eq!(
        code(&ViewForm {
            due_from: "2026-11-08",
            ..form("v")
        }),
        "ok"
    );
    assert_eq!(
        code(&ViewForm {
            due_to: "2026-11-08",
            ..form("v")
        }),
        "ok"
    );
    assert_eq!(
        code(&ViewForm {
            start_from: "2026-11-08",
            ..form("v")
        }),
        "ok"
    );
    assert_eq!(
        code(&ViewForm {
            start_to: "2026-11-08",
            ..form("v")
        }),
        "ok"
    );
    assert_eq!(
        code(&ViewForm {
            window_basis: "start",
            window_days: "30",
            ..form("v")
        }),
        "ok"
    );
    assert_eq!(
        code(&ViewForm {
            match_mode: "any",
            tags: &h,
            ..form("v")
        }),
        "ok"
    );
    assert_eq!(
        code(&ViewForm {
            match_mode: "xor",
            tags: &h,
            ..form("v")
        }),
        "view_mode"
    );
    assert_eq!(
        code(&ViewForm {
            match_mode: "",
            tags: &h,
            ..form("v")
        }),
        "view_mode"
    );
    assert_eq!(code(&form(" ")), "view_name_empty");
    assert_eq!(
        code(&ViewForm {
            tags: &h,
            ..form(&"n".repeat(51))
        }),
        "view_name_long"
    );
    assert_eq!(
        code(&ViewForm {
            tags: &h,
            ..form("a\nb")
        }),
        "view_name_chars"
    );
    assert_eq!(
        code(&ViewForm {
            window_basis: "due",
            ..form("v")
        }),
        "view_window"
    );
    assert_eq!(
        code(&ViewForm {
            window_days: "7",
            tags: &h,
            ..form("v")
        }),
        "view_window"
    );
    assert_eq!(
        code(&ViewForm {
            due_from: "2026-11-09",
            due_to: "2026-11-08",
            ..form("v")
        }),
        "date_order"
    );
    assert_eq!(
        code(&ViewForm {
            start_from: "2026-11-09",
            start_to: "2026-11-08",
            ..form("v")
        }),
        "date_order"
    );
    for (text, want) in [
        ("2026-02-30", "date_invalid"),
        ("1999-12-31", "date_range"),
        ("2101-01-01", "date_range"),
        ("2026-11-08'; --", "date_invalid"),
    ] {
        for f in [
            ViewForm {
                due_from: text,
                ..form("v")
            },
            ViewForm {
                due_to: text,
                ..form("v")
            },
            ViewForm {
                start_from: text,
                ..form("v")
            },
            ViewForm {
                start_to: text,
                ..form("v")
            },
        ] {
            assert_eq!(code(&f), want, "{text}");
        }
    }
    // The two ranges are checked each on its own (AS-40): a start range after the
    // due range is allowed.
    assert_eq!(
        code(&ViewForm {
            start_from: "2026-11-20",
            due_to: "2026-11-10",
            ..form("v")
        }),
        "ok"
    );
    // Hostile values elsewhere are rejected with their codes (VL002-A4).
    assert_eq!(
        code(&ViewForm {
            window_basis: "due; DROP TABLE tasks",
            window_days: "7",
            ..form("v")
        }),
        "view_window"
    );
    assert_eq!(
        code(&ViewForm {
            window_basis: "due",
            window_days: "1; select pg_sleep(60)",
            ..form("v")
        }),
        "view_window"
    );
    assert_eq!(
        code(&ViewForm {
            match_mode: "all OR 1=1",
            tags: &h,
            ..form("v")
        }),
        "view_mode"
    );
}

/// VL002: the validated view carries the trimmed name, its lowercase key, the
/// canonical handles and the parsed conditions.
#[test]
fn validated_view_values() {
    let (a, b) = (handle(1), handle(2));
    let tags = format!("{} {b} {a}", a.to_uppercase());
    let f = ViewForm {
        match_mode: "any",
        tags: &tags,
        start_from: "2026-11-01",
        due_to: "2026-12-31",
        window_basis: "due",
        window_days: "14",
        ..form("  Work  Stuff ")
    };
    let v = validate_view(&f).unwrap();
    assert_eq!(v.name, "Work  Stuff");
    assert_eq!(v.name_key, "work  stuff");
    assert_eq!(v.mode, MatchMode::Any);
    assert_eq!(v.tags, [a, b]);
    assert_eq!(v.window, Some((WindowBasis::Due, 14)));
    assert!(v.start.from.is_some() && v.start.to.is_none());
    assert!(v.due.from.is_none() && v.due.to.is_some());
}

/// TA002, VL002: `tag:` and `custom:` values parse only for the exact lowercase
/// prefix and a hyphenated UUID; the handle is written out in lowercase; every
/// other value is Today.
#[test]
fn view_values_with_handles() {
    let h = handle(0xabc);
    assert_eq!(View::parse(&format!("tag:{h}")), View::Tag(h.clone()));
    assert_eq!(View::parse(&format!("custom:{h}")), View::Custom(h.clone()));
    assert_eq!(
        View::parse(&format!("tag:{}", h.to_uppercase())),
        View::Tag(h.clone()),
        "the handle is re-formatted in lowercase"
    );
    assert_eq!(View::Tag(h.clone()).to_value(), format!("tag:{h}"));
    assert_eq!(View::Custom(h.clone()).to_value(), format!("custom:{h}"));
    let huge = format!("tag:{}", "a".repeat(1 << 20));
    for raw in [
        format!("TAG:{h}"),
        format!("Tag:{h}"),
        format!("CUSTOM:{h}"),
        format!("tag:{{{h}}}"),
        format!("custom:{{{h}}}"),
        format!("tag:{h} "),
        format!(" tag:{h}"),
        format!("tag:{h}/../.."),
        format!("tag:{h}&user_id=1"),
        format!("tag:{h}\0"),
        format!("tag: {h}"),
        format!("tag:{}", h.replace('-', "")),
        "tag:1".to_owned(),
        "tag:".to_owned(),
        "custom:".to_owned(),
        "custom:1".to_owned(),
        "tag:<script>".to_owned(),
        "tag:'; DROP TABLE tags;--".to_owned(),
        "custom:'; DROP TABLE views;--".to_owned(),
        "tag:\0".to_owned(),
        "https://evil".to_owned(),
        "view[]=".to_owned(),
        format!("tags:{h}"),
        h.clone(),
        huge,
    ] {
        assert_eq!(View::parse(&raw), View::Today, "{:?}", raw.len());
    }
    // Round trip of the defaults and handles.
    for v in [
        View::Today,
        View::Tomorrow,
        View::All,
        View::Tag(h.clone()),
        View::Custom(h),
    ] {
        assert_eq!(View::parse(&v.to_value()), v);
    }
}
