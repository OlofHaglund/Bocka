//! Pure rules: title and date validation (TK001), descriptions (TK005), handle
//! parsing (TK003-A6),
//! view parsing (VL001-A2) and time zone choice (VL001-A3). No database.

use std::collections::HashSet;

use crate::tasks::{
    error::TaskError,
    timezone::{candidate_from_cookies, pick},
    validation::{
        CalDate, DATE_MAX, DATE_MIN, DESCRIPTION_MAX, DateError, DescriptionError, TITLE_MAX,
        TitleError, parse_date, parse_handle, validate_dates, validate_description, validate_title,
    },
    views::View,
};

/// Shorthand for a calendar day.
fn d(year: i32, month: u32, day: u32) -> CalDate {
    CalDate { year, month, day }
}

// ------------------------------------------------------------------- titles

/// TK001 validation: `"  buy milk  "` is stored as `"buy milk"`, inner spaces kept.
#[test]
fn title_is_trimmed_and_inner_whitespace_kept() {
    assert_eq!(validate_title("  buy milk  ").unwrap(), "buy milk");
    assert_eq!(validate_title("a  b").unwrap(), "a  b");
    assert_eq!(validate_title("\u{00A0}x\u{2003}").unwrap(), "x");
}

/// TK001-A6: empty and whitespace-only titles give `title_empty`.
#[test]
fn empty_and_whitespace_only_titles_are_empty() {
    for raw in ["", "   ", "\t\n", "\u{00A0}"] {
        let err = validate_title(raw).unwrap_err();
        assert_eq!(err, TitleError::Empty, "{raw:?}");
        assert_eq!(TaskError::Title(err).code(), "title_empty");
    }
}

/// TK001-A6: 200 characters pass, 201 give `title_long`; the limit counts
/// characters, not bytes (AS-11).
#[test]
fn length_limit_counts_characters_not_bytes() {
    assert_eq!(TITLE_MAX, 200);
    assert!(validate_title(&"a".repeat(200)).is_ok());
    assert_eq!(validate_title(&"a".repeat(201)), Err(TitleError::TooLong));
    let wide = "å".repeat(200);
    assert!(wide.len() > 200);
    assert_eq!(validate_title(&wide).unwrap(), wide);
    let emoji = "😀".repeat(200);
    assert_eq!(validate_title(&emoji).unwrap(), emoji);
    assert_eq!(validate_title(&"😀".repeat(201)), Err(TitleError::TooLong));
    assert_eq!(
        validate_title(&"x".repeat(1_000_000)),
        Err(TitleError::TooLong)
    );
}

/// TK001-A6: control and format characters give `title_chars`.
#[test]
fn control_and_format_characters_are_rejected() {
    for raw in [
        "a\nb",
        "a\tb",
        "a\0b",
        "a\u{7F}b",
        "\u{200B}",
        "\u{202E}evil",
        "\u{2066}x",
        "a\rb",
        "a\u{85}b",
        "x\u{FEFF}",
    ] {
        let err = validate_title(raw).unwrap_err();
        assert_eq!(err, TitleError::BadChars, "{raw:?}");
        assert_eq!(TaskError::Title(err).code(), "title_chars");
    }
}

/// task-model.md "Joining characters": texts where U+200D or U+200C stands between
/// two visible characters outside ASCII. Also used for names (`views_unit`).
pub(super) const JOINED: [&str; 7] = [
    "\u{1F469}\u{200D}\u{1F4BB}",                               // 👩‍💻
    "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",              // 👨‍👩‍👧
    "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}",                       // 🏳️‍🌈
    "\u{1F469}\u{1F3FD}\u{200D}\u{1F4BB}",                      // 👩🏽‍💻
    "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0645}", // Persian "I want"
    "Call \u{1F469}\u{200D}\u{1F4BB}, then eat",
    "Say \u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0645} twice",
];

/// Texts that stay refused for titles, descriptions and names: a joiner in any other
/// place, and every other format character, also next to an emoji.
pub(super) fn hidden_texts() -> Vec<String> {
    let (woman, laptop) = ("\u{1F469}", "\u{1F4BB}");
    let mut out = Vec::new();
    for j in ["\u{200D}", "\u{200C}"] {
        out.extend([
            j.to_owned(),
            format!("{j}{laptop}"),
            format!("{woman}{j}"),
            format!("{woman}{j}{j}{laptop}"),
            format!("{woman}{j} {laptop}"),
            format!("{woman} {j}{laptop}"),
            format!("{woman}{j}\u{3000}{laptop}"),
            format!("{woman}{j}\n{laptop}"),
            format!("{woman}\n{j}{laptop}"),
            format!("pass{j}word"),
            format!("1{j}2"),
            format!("a{j}{laptop}"),
            format!("{woman}{j}a"),
            format!("{woman}{j}\u{200B}{laptop}"),
            format!("{woman}\u{2060}{j}{laptop}"),
            // A good joiner first does not excuse a bad one later.
            format!("{woman}{j}{laptop} a{j}b"),
        ]);
    }
    for c in [
        '\u{00AD}',
        '\u{200B}',
        '\u{200E}',
        '\u{202E}',
        '\u{2066}',
        '\u{FEFF}',
        '\u{E0067}',
    ] {
        out.extend([
            format!("a{c}b"),
            format!("{woman}{c}{laptop}"),
            format!("{woman}{c}"),
            format!("{c}{laptop}"),
        ]);
    }
    out
}

/// TK001, TK005, task-model.md "Joining characters": joined emoji and Persian words
/// are kept unchanged in titles and descriptions; a joiner anywhere else and every
/// other format character is refused.
#[test]
fn joiners_are_allowed_only_between_visible_non_ascii_characters() {
    for raw in JOINED {
        assert_eq!(validate_title(raw).as_deref(), Ok(raw), "{raw:?}");
        assert_eq!(validate_description(raw), Ok(Some(raw.to_owned())));
    }
    for raw in hidden_texts() {
        assert_eq!(validate_title(&raw), Err(TitleError::BadChars), "{raw:?}");
        assert_eq!(
            validate_description(&raw),
            Err(DescriptionError::BadChars),
            "{raw:?}"
        );
    }
}

/// task-model.md: rule order is trim, empty, long, characters.
#[test]
fn title_rule_order_is_empty_then_long_then_chars() {
    let long_and_bad = format!("{}\n", "a".repeat(201));
    // The trailing newline is trimmed, so the length rule decides.
    assert_eq!(validate_title(&long_and_bad), Err(TitleError::TooLong));
    let long_and_bad_inside = format!("{}\n{}", "a".repeat(150), "a".repeat(100));
    assert_eq!(
        validate_title(&long_and_bad_inside),
        Err(TitleError::TooLong)
    );
    assert_eq!(validate_title("abc\n").unwrap(), "abc");
    assert_eq!(validate_title("ab\nc"), Err(TitleError::BadChars));
}

/// TK001-A1, A5: markup and SQL text are valid titles, stored byte for byte.
#[test]
fn hostile_looking_titles_are_valid_and_unchanged() {
    for raw in [
        "<script>alert(1)</script>",
        "'); DROP TABLE tasks; --",
        "\"><img src=x onerror=1>",
        "javascript:alert(1)",
        " onfocus=alert(1) autofocus x=",
    ] {
        assert_eq!(validate_title(raw).unwrap(), raw.trim());
    }
}

// -------------------------------------------------------------------- dates

/// TK001 validation: empty and blank mean no date; ordinary dates and trimmed
/// dates are accepted; the range ends are accepted.
#[test]
fn dates_accept_blank_normal_and_range_ends() {
    assert_eq!(parse_date(""), Ok(None));
    assert_eq!(parse_date("  "), Ok(None));
    assert_eq!(parse_date("\t \n"), Ok(None));
    assert_eq!(parse_date("2026-11-08"), Ok(Some(d(2026, 11, 8))));
    assert_eq!(parse_date(" 2026-11-08 "), Ok(Some(d(2026, 11, 8))));
    assert_eq!(parse_date("2000-01-01"), Ok(Some(DATE_MIN)));
    assert_eq!(parse_date("2100-12-31"), Ok(Some(DATE_MAX)));
    assert_eq!(DATE_MIN, d(2000, 1, 1));
    assert_eq!(DATE_MAX, d(2100, 12, 31));
}

/// TK001-A10: just outside the range gives `date_range`.
#[test]
fn dates_outside_the_range_give_range_error() {
    assert_eq!(parse_date("1999-12-31"), Err(DateError::Range));
    assert_eq!(parse_date("2101-01-01"), Err(DateError::Range));
    assert_eq!(parse_date("0000-01-01"), Err(DateError::Range));
    assert_eq!(parse_date("9999-12-31"), Err(DateError::Range));
}

/// TK001-A9: malformed, hostile and non-existing dates give `date_invalid`,
/// never a panic, also for a 1 MB string.
#[test]
fn hostile_and_malformed_dates_are_invalid() {
    let huge = "9".repeat(1_000_000);
    let cases = [
        "2026-02-30",
        "2026-02-29",
        "2026-13-01",
        "2026-00-10",
        "2026-01-00",
        "2026-04-31",
        "2026-1-5",
        "26-01-01",
        "2026/01/01",
        "20260101",
        "٢٠٢٦-٠١-٠١",
        "+2026-01-01",
        "-2026-01-01",
        "99999-01-01",
        "2026-01-01T00:00",
        "2026-01-01 25:00",
        "2026-01-01\0",
        "2026-01-01 2026-01-02",
        "<script>",
        "'; DROP TABLE tasks;--",
        "a",
        "０２６-01-01",
        "2026-01-01\u{00A0}",
        huge.as_str(),
    ];
    for raw in cases {
        assert_eq!(
            parse_date(raw),
            Err(DateError::Invalid),
            "{:?}",
            raw.chars().take(30).collect::<String>()
        );
    }
}

/// task-model.md: real calendar days, including leap years (2000 and 2028 are
/// leap years; 2100 and 2027 are not).
#[test]
fn leap_days_are_checked() {
    assert_eq!(parse_date("2028-02-29"), Ok(Some(d(2028, 2, 29))));
    assert_eq!(parse_date("2000-02-29"), Ok(Some(d(2000, 2, 29))));
    assert_eq!(parse_date("2100-02-29"), Err(DateError::Invalid));
    assert_eq!(parse_date("2027-02-29"), Err(DateError::Invalid));
}

/// TK001 validation: start after due gives `date_order`; equal, start only and
/// due only are accepted.
#[test]
fn start_after_due_is_an_order_error() {
    assert_eq!(
        validate_dates("2026-11-08", "2026-11-09"),
        Err(DateError::Order)
    );
    assert_eq!(
        validate_dates("2026-11-08", "2026-11-08"),
        Ok((Some(d(2026, 11, 8)), Some(d(2026, 11, 8))))
    );
    assert_eq!(
        validate_dates("2026-11-08", "2026-11-01"),
        Ok((Some(d(2026, 11, 8)), Some(d(2026, 11, 1))))
    );
    assert_eq!(
        validate_dates("", "2026-11-08"),
        Ok((None, Some(d(2026, 11, 8))))
    );
    assert_eq!(
        validate_dates("2026-11-08", ""),
        Ok((Some(d(2026, 11, 8)), None))
    );
    assert_eq!(validate_dates("", " "), Ok((None, None)));
    // A start date in 2100 with no due date is valid (TK001-A10).
    assert_eq!(
        validate_dates("", "2100-01-01"),
        Ok((None, Some(d(2100, 1, 1))))
    );
}

/// TK001 validation: the first failing rule is reported; the due date is
/// checked before the start date.
#[test]
fn first_failing_date_rule_wins() {
    assert_eq!(validate_dates("bad", "also bad"), Err(DateError::Invalid));
    assert_eq!(validate_dates("1999-01-01", "bad"), Err(DateError::Range));
    assert_eq!(validate_dates("bad", "1999-01-01"), Err(DateError::Invalid));
    assert_eq!(validate_dates("2026-11-08", "bad"), Err(DateError::Invalid));
    // Invalid or out of range start wins over order.
    assert_eq!(
        validate_dates("2026-11-08", "1999-01-01"),
        Err(DateError::Range)
    );
}

/// `CalDate` prints as `YYYY-MM-DD` and orders chronologically.
#[test]
fn caldate_display_and_order() {
    assert_eq!(d(2026, 1, 5).to_string(), "2026-01-05");
    assert_eq!(d(2000, 12, 31).to_string(), "2000-12-31");
    assert!(d(2026, 11, 8) < d(2026, 11, 9));
    assert!(d(2026, 12, 1) > d(2026, 11, 30));
    assert!(d(2027, 1, 1) > d(2026, 12, 31));
}

/// Date error codes map to the documented `?error=` codes.
#[test]
fn date_error_codes_match_the_specification() {
    assert_eq!(TaskError::Date(DateError::Invalid).code(), "date_invalid");
    assert_eq!(TaskError::Date(DateError::Range).code(), "date_range");
    assert_eq!(TaskError::Date(DateError::Order).code(), "date_order");
}

// ------------------------------------------------------------------ handles

/// TK003-A6: a handle is a UUID in `8-4-4-4-12` form, either case, nothing else;
/// the result is lowercase.
#[test]
fn handle_parsing_is_strict_and_case_insensitive() {
    let lower = "123e4567-e89b-12d3-a456-426614174000";
    assert_eq!(parse_handle(lower).as_deref(), Some(lower));
    assert_eq!(parse_handle(&lower.to_uppercase()).as_deref(), Some(lower));
    let huge = "a".repeat(1_000_000);
    for bad in [
        "",
        "x",
        "1",
        "123",
        "'; DROP TABLE tasks;--",
        "{123e4567-e89b-12d3-a456-426614174000}",
        "123e4567e89b12d3a456426614174000",
        "123e4567-e89b-12d3-a456-426614174000\0",
        "123e4567-e89b-12d3-a456-42661417400",
        "123e4567-e89b-12d3-a456-4266141740000",
        " 123e4567-e89b-12d3-a456-426614174000",
        "123e4567-e89b-12d3-a456-426614174000 ",
        "g23e4567-e89b-12d3-a456-426614174000",
        "urn:uuid:123e4567-e89b-12d3-a456-426614174000",
        huge.as_str(),
    ] {
        assert_eq!(parse_handle(bad), None, "{:?}", bad.len());
    }
}

// -------------------------------------------------------------------- views

/// VL001: the three exact lowercase values select their views; everything else
/// is Today.
#[test]
fn view_parse_is_an_exact_whitelist() {
    assert_eq!(View::parse("today"), View::Today);
    assert_eq!(View::parse("tomorrow"), View::Tomorrow);
    assert_eq!(View::parse("all"), View::All);
    let huge = "all".repeat(400_000);
    for raw in [
        "Today",
        "ALL",
        "Tomorrow",
        " all",
        "all ",
        "all OR 1=1",
        "user:5",
        "../..",
        "\0",
        "all\0",
        "<script>",
        "",
        "http://evil.example/",
        huge.as_str(),
    ] {
        assert_eq!(View::parse(raw), View::Today, "{:?}", raw.len());
    }
}

/// VL001: canonical values, labels and the pane order.
#[test]
fn view_values_labels_and_order() {
    assert_eq!(View::DEFAULTS, [View::Today, View::Tomorrow, View::All]);
    assert_eq!(
        View::DEFAULTS.each_ref().map(View::to_value),
        ["today", "tomorrow", "all"]
    );
    assert_eq!(
        View::DEFAULTS.each_ref().map(View::label),
        [Some("Today"), Some("Tomorrow"), Some("All")]
    );
    for v in View::DEFAULTS {
        assert_eq!(View::parse(&v.to_value()), v);
    }
}

// ---------------------------------------------------------------- time zone

/// VL001-A3: the zone is accepted only if it is in the allow-list, at most 64
/// characters, exact case; everything else is UTC.
#[test]
fn zone_pick_uses_the_allow_list_only() {
    let known: HashSet<String> = ["Pacific/Auckland", "America/Los_Angeles", "UTC", "EST5EDT"]
        .into_iter()
        .map(String::from)
        .collect();
    assert_eq!(pick(&known, Some("Pacific/Auckland")), "Pacific/Auckland");
    assert_eq!(
        pick(&known, Some("America/Los_Angeles")),
        "America/Los_Angeles"
    );
    let long = "A".repeat(4096);
    for bad in [
        None,
        Some(""),
        Some("Europe/Nowhere"),
        Some("'; DROP TABLE tasks;--"),
        Some("EST5EDT,M3.2.0,M11.1.0"),
        Some("+99:00"),
        Some("pacific/auckland"),
        Some("PACIFIC/AUCKLAND"),
        Some(" Pacific/Auckland"),
        Some("Pacific/Auckland\0"),
        Some(long.as_str()),
    ] {
        assert_eq!(pick(&known, bad), "UTC", "{bad:?}");
    }
    // A known name longer than 64 characters is still refused.
    let long_name = "A".repeat(65);
    let mut with_long = known.clone();
    with_long.insert(long_name.clone());
    assert_eq!(pick(&with_long, Some(&long_name)), "UTC");
}

/// VL001-A3: with two `tz` cookies (in one header or in two headers) the first
/// is used and nothing panics; other cookies are ignored.
#[test]
fn zone_cookie_extraction() {
    assert_eq!(
        candidate_from_cookies(["tz=Europe/Stockholm"]),
        Some("Europe/Stockholm")
    );
    assert_eq!(
        candidate_from_cookies(["session=abc; tz=Europe/Stockholm; other=1"]),
        Some("Europe/Stockholm")
    );
    assert_eq!(
        candidate_from_cookies(["tz=Europe/Stockholm; tz=Asia/Tokyo"]),
        Some("Europe/Stockholm")
    );
    assert_eq!(
        candidate_from_cookies(["tz=Europe/Stockholm", "tz=Asia/Tokyo"]),
        Some("Europe/Stockholm")
    );
    assert_eq!(candidate_from_cookies(["session=abc"]), None);
    assert_eq!(candidate_from_cookies(std::iter::empty::<&str>()), None);
    assert_eq!(candidate_from_cookies(["tz="]), Some(""));
    assert_eq!(candidate_from_cookies(["xtz=Asia/Tokyo"]), None);
}

// ------------------------------------------------------------- descriptions

/// TK005: empty and whitespace-only text means "no description", not an error.
#[test]
fn empty_description_means_none() {
    for raw in ["", " ", "\n", "\r\n", " \t\n\u{3000} "] {
        assert_eq!(validate_description(raw), Ok(None), "{raw:?}");
    }
}

/// TK005: 2000 characters are accepted, 2001 are `description_long`; four-byte
/// characters count as one each.
#[test]
fn description_limit_counts_characters() {
    assert_eq!(DESCRIPTION_MAX, 2000);
    let exact = "x".repeat(2000);
    assert_eq!(validate_description(&exact), Ok(Some(exact.clone())));
    assert_eq!(
        validate_description(&"x".repeat(2001)),
        Err(DescriptionError::TooLong)
    );
    let emoji = "\u{1F642}".repeat(2000);
    assert_eq!(validate_description(&emoji), Ok(Some(emoji.clone())));
    assert_eq!(
        validate_description(&"\u{1F642}".repeat(2001)),
        Err(DescriptionError::TooLong)
    );
    // The limit is checked after the line breaks are normalised: 1000 CRLF are
    // 1000 characters, not 2000.
    let crlf = "x".to_owned() + &"\r\n".repeat(999) + "x";
    let want = "x".to_owned() + &"\n".repeat(999) + "x";
    assert_eq!(validate_description(&crlf), Ok(Some(want)));
    // A huge text is only an error value, never a panic or an allocation of copies.
    assert_eq!(
        validate_description(&"x".repeat(1 << 20)),
        Err(DescriptionError::TooLong)
    );
}

/// TK005: `\r\n` and `\r` become `\n`; newline and tab are kept.
#[test]
fn description_line_breaks_are_normalised_and_tabs_kept() {
    assert_eq!(
        validate_description("a\r\nb\rc\nd"),
        Ok(Some("a\nb\nc\nd".to_owned()))
    );
    assert_eq!(
        validate_description("a\tb\n\tc"),
        Ok(Some("a\tb\n\tc".to_owned()))
    );
    assert_eq!(
        validate_description("a\n\n\nb"),
        Ok(Some("a\n\n\nb".to_owned()))
    );
}

/// TK005: NUL, other control characters, DEL, bidi and zero-width characters are
/// `description_chars`.
#[test]
fn description_rejects_control_and_format_characters() {
    for raw in [
        "a\0b",
        "\0",
        "a\u{0007}b",
        "a\u{001B}b",
        "a\u{007F}b",
        "a\u{0085}b",
        "a\u{202E}b",
        "a\u{200B}b",
        "a\u{2066}b",
        "a\u{FEFF}b",
    ] {
        assert_eq!(
            validate_description(raw),
            Err(DescriptionError::BadChars),
            "{raw:?}"
        );
    }
}

/// TK005: leading and trailing whitespace is trimmed, inner whitespace is kept;
/// markup, links and Markdown are plain text.
#[test]
fn description_is_trimmed_and_otherwise_stored_as_typed() {
    assert_eq!(
        validate_description(" \n\t  a  b \n c \n\u{3000}"),
        Ok(Some("a  b \n c".to_owned()))
    );
    for text in [
        "</textarea><script>alert(1)</script>",
        "<img src=x onerror=alert(1)>",
        "\" autofocus onfocus=alert(1) x=\"",
        "[a](javascript:alert(1))",
        "<a href=\"javascript:alert(1)\">x</a>",
        "'; DROP TABLE tasks;--",
    ] {
        assert_eq!(validate_description(text), Ok(Some(text.to_owned())));
    }
    // The order is: trim, then length, then characters.
    assert_eq!(
        validate_description(&format!("  {}\0", "x".repeat(1999))),
        Err(DescriptionError::BadChars)
    );
    assert_eq!(
        validate_description(&format!("{}\0", "x".repeat(2001))),
        Err(DescriptionError::TooLong)
    );
}
