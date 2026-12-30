//! Pure tests for event phases (EV001 update, `design/events.md` "Phases" and
//! `design/templates.md`): the phase words, the due dates that fit each phase
//! (at the boundaries), the due date of a template line per phase, the event
//! view's marker, and the phase field of event template task lines (parser,
//! `event_phase`, `template_offset` and the `during` limit of the length).

use crate::tasks::{
    error::TaskError,
    phases::{Phase, marker},
    templates::{
        EventTemplateForm, TemplateLine, check_line_lengths, parse_lines, validate_event_template,
        validate_line,
    },
    validation::CalDate,
};

/// The error code of a result, `"ok"` for success.
fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// A calendar date.
fn d(year: i32, month: u32, day: u32) -> CalDate {
    CalDate { year, month, day }
}

/// The due date of a line as text.
fn due(phase: Phase, days: Option<i32>, start: CalDate, end: CalDate) -> Option<String> {
    phase.line_due(days, start, end).map(|d| d.to_string())
}

/// events.md: the four exact lower-case words parse, in section order; every
/// other spelling (case, spaces, numbers, empty, long, look-alikes) is refused.
#[test]
fn only_the_four_exact_words_parse() {
    assert_eq!(
        Phase::ALL,
        [Phase::Before, Phase::StartDay, Phase::During, Phase::After]
    );
    for phase in Phase::ALL {
        assert_eq!(Phase::parse(phase.as_str()), Some(phase));
    }
    assert_eq!(
        Phase::ALL.map(Phase::as_str),
        ["before", "start_day", "during", "after"]
    );
    assert_eq!(
        Phase::ALL.map(Phase::label),
        ["Before", "On the start day", "During", "After"]
    );
    assert_eq!(Phase::default(), Phase::Before);
    let long = "d".repeat(10_000);
    for bad in [
        "",
        "DURING",
        "During",
        " during",
        "during ",
        "during\n",
        "1",
        "0",
        "start day",
        "start-day",
        "startday",
        "START_DAY",
        "befor",
        "beforee",
        "dur\u{0131}ng",
        "durіng", // Cyrillic i
        "during\0",
        "null",
        long.as_str(),
    ] {
        assert_eq!(Phase::parse(bad), None, "{bad:?}");
    }
}

/// events.md "Fits": before due < start; start_day due = start; during start ≤
/// due ≤ end; after due > end. Checked on the day before, of, and after each
/// boundary, for a one-day and a longer event.
#[test]
fn fits_at_every_boundary() {
    let (s, e) = ("2026-12-10", "2026-12-14");
    let cases = [
        // (due, before, start_day, during, after)
        ("2026-12-09", true, false, false, false),
        ("2026-12-10", false, true, true, false),
        ("2026-12-11", false, false, true, false),
        ("2026-12-14", false, false, true, false),
        ("2026-12-15", false, false, false, true),
        ("2000-01-01", true, false, false, false),
        ("2100-12-31", false, false, false, true),
    ];
    for (due, before, start_day, during, after) in cases {
        assert_eq!(Phase::Before.fits(due, s, e), before, "before {due}");
        assert_eq!(Phase::StartDay.fits(due, s, e), start_day, "start {due}");
        assert_eq!(Phase::During.fits(due, s, e), during, "during {due}");
        assert_eq!(Phase::After.fits(due, s, e), after, "after {due}");
    }
    // A one-day event: the start is both the start day and the only day.
    let one = "2026-12-10";
    assert!(Phase::StartDay.fits(one, one, one));
    assert!(Phase::During.fits(one, one, one));
    assert!(!Phase::Before.fits(one, one, one));
    assert!(!Phase::After.fits(one, one, one));
    assert!(Phase::After.fits("2026-12-11", one, one));
    // Year and month boundaries compare as dates.
    assert!(Phase::Before.fits("2026-12-31", "2027-01-01", "2027-01-03"));
    assert!(Phase::After.fits("2027-03-01", "2027-02-20", "2027-02-28"));
}

/// The event view marker: no due date is "No due date" in every phase; a due date
/// that does not fit is "Due date outside this phase"; a fitting one has none.
/// The four cases of the story: Before with due = start, On the start day with
/// due ≠ start, During outside the period, After with due ≤ end.
#[test]
fn markers_per_phase() {
    let (s, e) = ("2026-12-10", "2026-12-14");
    let out = Some("Due date outside this phase");
    for phase in Phase::ALL {
        assert_eq!(marker(phase, None, s, e), Some("No due date"), "{phase:?}");
    }
    let cases = [
        (Phase::Before, "2026-12-10", out),
        (Phase::Before, "2026-12-20", out),
        (Phase::Before, "2026-12-09", None),
        (Phase::StartDay, "2026-12-09", out),
        (Phase::StartDay, "2026-12-11", out),
        (Phase::StartDay, "2026-12-10", None),
        (Phase::During, "2026-12-09", out),
        (Phase::During, "2026-12-15", out),
        (Phase::During, "2026-12-10", None),
        (Phase::During, "2026-12-14", None),
        (Phase::After, "2026-12-14", out),
        (Phase::After, "2026-12-01", out),
        (Phase::After, "2026-12-15", None),
    ];
    for (phase, due, want) in cases {
        assert_eq!(marker(phase, Some(due), s, e), want, "{phase:?} {due}");
    }
}

/// templates.md: before start − N, start_day the start, during start + N (at
/// most the end), after end + 1 + N (0 = the day after the end); no number is no due date.
#[test]
fn line_due_per_phase() {
    let (s, e) = (d(2027, 1, 10), d(2027, 1, 16));
    assert_eq!(
        due(Phase::Before, Some(3), s, e).as_deref(),
        Some("2027-01-07")
    );
    assert_eq!(
        due(Phase::Before, Some(0), s, e).as_deref(),
        Some("2027-01-10")
    );
    assert_eq!(
        due(Phase::StartDay, Some(0), s, e).as_deref(),
        Some("2027-01-10")
    );
    assert_eq!(
        due(Phase::During, Some(0), s, e).as_deref(),
        Some("2027-01-10")
    );
    assert_eq!(
        due(Phase::During, Some(2), s, e).as_deref(),
        Some("2027-01-12")
    );
    assert_eq!(
        due(Phase::During, Some(6), s, e).as_deref(),
        Some("2027-01-16")
    );
    assert_eq!(
        due(Phase::After, Some(0), s, e).as_deref(),
        Some("2027-01-17")
    );
    assert_eq!(
        due(Phase::After, Some(365), s, e).as_deref(),
        Some("2028-01-17")
    );
    for phase in Phase::ALL {
        assert_eq!(due(phase, None, s, e), None, "{phase:?}");
    }
    // Month, year and leap-day boundaries.
    let (s, e) = (d(2028, 3, 1), d(2028, 3, 1));
    assert_eq!(
        due(Phase::Before, Some(1), s, e).as_deref(),
        Some("2028-02-29")
    );
    let (s, e) = (d(2027, 12, 30), d(2027, 12, 31));
    assert_eq!(
        due(Phase::After, Some(0), s, e).as_deref(),
        Some("2028-01-01")
    );
    assert_eq!(
        due(Phase::During, Some(1), s, e).as_deref(),
        Some("2027-12-31")
    );
    // The last date the task model accepts and one past it (the store then
    // refuses it with `date_range`; the arithmetic itself does not stop there).
    let (s, e) = (d(2100, 12, 30), d(2100, 12, 30));
    assert_eq!(
        due(Phase::After, Some(0), s, e).as_deref(),
        Some("2100-12-31")
    );
    let past = due(Phase::After, Some(1), s, e);
    assert!(
        past.is_none() || past.as_deref() > Some("2100-12-31"),
        "{past:?}"
    );
    // A due date that fits its phase, for each phase and number.
    let (s, e) = (d(2027, 1, 10), d(2027, 1, 16));
    let (st, en) = (s.to_string(), e.to_string());
    for n in 0..7 {
        for phase in [Phase::Before, Phase::During, Phase::After] {
            if phase == Phase::Before && n == 0 {
                continue; // 0 days before the start is the start: not "before".
            }
            let due = phase.line_due(Some(n), s, e).unwrap().to_string();
            assert!(phase.fits(&due, &st, &en), "{phase:?} {n} {due}");
        }
    }
}

/// templates.md "Using an event template": a During line is due on start + N but at
/// most on the event's last day, because the event may be shorter than the
/// template; no number is still no due date, and the other phases do not change.
#[test]
fn line_due_in_an_event_shorter_than_the_template() {
    let start = d(2027, 1, 30);
    let (three, one) = (d(2027, 2, 1), start);
    let cases = [
        // Before, exactly on and past the end of a three-day event.
        (Phase::During, Some(1), three, Some("2027-01-31")),
        (Phase::During, Some(2), three, Some("2027-02-01")),
        (Phase::During, Some(3), three, Some("2027-02-01")),
        (Phase::During, Some(365), three, Some("2027-02-01")),
        (Phase::During, None, three, None),
        // A one-day event.
        (Phase::During, Some(0), one, Some("2027-01-30")),
        (Phase::During, Some(1), one, Some("2027-01-30")),
        (Phase::During, None, one, None),
        // The other phases, with numbers larger than the event is long.
        (Phase::Before, Some(6), one, Some("2027-01-24")),
        (Phase::StartDay, Some(0), one, Some("2027-01-30")),
        (Phase::After, Some(0), one, Some("2027-01-31")),
        (Phase::After, Some(6), three, Some("2027-02-08")),
    ];
    for (phase, days, end, want) in cases {
        let got = due(phase, days, start, end);
        assert_eq!(got.as_deref(), want, "{phase:?} {days:?} until {end}");
    }
}

/// templates.md task lines: `[phase\t]days\ttext`. A first field of digits (or
/// empty) is the days; otherwise it is the phase; no phase is `before`.
#[test]
fn task_lines_with_phases_are_parsed() {
    let lines = parse_lines(
        "during\t2\tSwim\nstart_day\t0\tArrive\nstart_day\t\tCheck in\nafter\t0\tUnpack #home\nbefore\t3\tPack\n5\tOld style\n\tNo date\nPlain",
    )
    .unwrap();
    let want = [
        ("Swim", Some(2), Phase::During),
        ("Arrive", Some(0), Phase::StartDay),
        ("Check in", None, Phase::StartDay),
        ("Unpack #home", Some(0), Phase::After),
        ("Pack", Some(3), Phase::Before),
        ("Old style", Some(5), Phase::Before),
        ("No date", None, Phase::Before),
        ("Plain", None, Phase::Before),
    ];
    assert_eq!(lines.len(), want.len());
    for (line, (text, days, phase)) in lines.iter().zip(want) {
        assert_eq!(
            line,
            &TemplateLine {
                text: text.into(),
                days_before: days,
                phase,
                subtask: false,
            }
        );
    }
}

/// A phase word other than the four (case, numbers, look-alikes, long) is
/// `event_phase`; a `start_day` line with N other than empty or 0 is
/// `template_offset`; days outside 0–365 are `template_offset` in every phase.
#[test]
fn bad_phases_and_days_in_lines() {
    let long = format!("{}\t1\tSwim", "x".repeat(10_000));
    for (raw, want) in [
        ("DURING\t2\tSwim", "event_phase"),
        ("During\t2\tSwim", "event_phase"),
        ("start day\t0\tSwim", "event_phase"),
        ("x\t1\tSwim", "event_phase"),
        (long.as_str(), "event_phase"),
        ("start_day\t1\tSwim", "template_offset"),
        ("start_day\t365\tSwim", "template_offset"),
        ("during\t-1\tSwim", "template_offset"),
        ("after\t366\tSwim", "template_offset"),
        ("before\t366\tSwim", "template_offset"),
        ("during\tx\tSwim", "template_offset"),
        ("after\t１\tSwim", "template_offset"),
    ] {
        assert_eq!(code(&parse_lines(raw)), want, "{raw:?}");
    }
    assert_eq!(code(&validate_line("Swim", "DURING", "2")), "event_phase");
    assert_eq!(code(&validate_line("Swim", "", "2")), "ok");
    assert_eq!(code(&validate_line("Swim", "after", "365")), "ok");
    assert_eq!(code(&validate_line("Swim", "start_day", "0")), "ok");
    assert_eq!(code(&validate_line("Swim", "start_day", "")), "ok");
}

/// templates.md: a `during` line's days are 0 to length − 1; N ≥ length is
/// `template_offset` (at save and through the template validation). Other
/// phases do not depend on the length, and without a length any number fits (EV002).
#[test]
fn during_days_are_limited_by_the_length() {
    let line = |phase, days| TemplateLine {
        text: "t".into(),
        days_before: Some(days),
        phase,
        subtask: false,
    };
    assert!(check_line_lengths(&[line(Phase::During, 6)], Some(7)).is_ok());
    assert!(check_line_lengths(&[line(Phase::During, 0)], Some(1)).is_ok());
    assert!(check_line_lengths(&[line(Phase::During, 7)], Some(7)).is_err());
    assert!(check_line_lengths(&[line(Phase::During, 1)], Some(1)).is_err());
    assert!(
        check_line_lengths(
            &[line(Phase::After, 300), line(Phase::Before, 300)],
            Some(1)
        )
        .is_ok()
    );
    assert!(check_line_lengths(&[line(Phase::During, 365)], None).is_ok());
    let tag = "00000000-0000-4000-8000-000000000001";
    let form = |tasks| EventTemplateForm {
        name: "Trip",
        length: "3",
        tags: tag,
        pauses: "",
        tasks,
    };
    assert_eq!(
        code(&validate_event_template(&form("during\t2\tLast day"))),
        "ok"
    );
    assert_eq!(
        code(&validate_event_template(&form("during\t3\tToo late"))),
        "template_offset"
    );
    assert_eq!(
        code(&validate_event_template(&form("ok\nduring\t3\tToo late"))),
        "template_offset"
    );
}

/// EV002 update (`design/templates.md` "Listing the task lines"): with an end date
/// the dialog's due date of a line is exactly the date `create_event` gives the
/// task ([`Phase::line_due`]), for every phase, every number of days 0–20 and no
/// number, every start over two months across a year end and a leap day, and every
/// event length 1–12 days (so During lines longer than the event are included).
#[test]
fn line_due_preview_equals_line_due_when_the_end_is_known() {
    use crate::tasks::recurrence::add_days;
    let first = d(2027, 12, 20);
    let mut checked = 0;
    for offset in 0..75 {
        let start = add_days(first, offset).unwrap();
        for length in 1..=12 {
            let end = add_days(start, length - 1).unwrap();
            for phase in Phase::ALL {
                for days in std::iter::once(None).chain((0..=20).map(Some)) {
                    assert_eq!(
                        phase.line_due_preview(days, start, Some(end)),
                        phase.line_due(days, start, end),
                        "{phase:?} {days:?} {start} {end}"
                    );
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 75 * 12 * 4 * 22);
    // Around the leap day of 2028 and at the calendar's ends.
    for (start, end) in [
        (d(2028, 2, 27), d(2028, 3, 1)),
        (d(2000, 1, 1), d(2000, 1, 3)),
        (d(2100, 12, 20), d(2100, 12, 31)),
    ] {
        for phase in Phase::ALL {
            for days in [None, Some(0), Some(1), Some(2), Some(365)] {
                assert_eq!(
                    phase.line_due_preview(days, start, Some(end)),
                    phase.line_due(days, start, end),
                    "{phase:?} {days:?} {start} {end}"
                );
            }
        }
    }
}

/// EV002 update: before an end date is chosen, Before and On the start day show
/// their date already, During start + N without the cap (the end is not known),
/// After nothing; a line without days shows nothing in every phase.
#[test]
fn line_due_preview_without_an_end() {
    let start = d(2027, 1, 30);
    let preview = |phase: Phase, days| {
        phase
            .line_due_preview(days, start, None)
            .map(|d| d.to_string())
    };
    assert_eq!(
        preview(Phase::Before, Some(3)).as_deref(),
        Some("2027-01-27")
    );
    assert_eq!(
        preview(Phase::Before, Some(0)).as_deref(),
        Some("2027-01-30")
    );
    assert_eq!(
        preview(Phase::Before, Some(365)).as_deref(),
        Some("2026-01-30")
    );
    assert_eq!(
        preview(Phase::StartDay, Some(0)).as_deref(),
        Some("2027-01-30")
    );
    assert_eq!(
        preview(Phase::During, Some(0)).as_deref(),
        Some("2027-01-30")
    );
    assert_eq!(
        preview(Phase::During, Some(2)).as_deref(),
        Some("2027-02-01")
    );
    assert_eq!(
        preview(Phase::During, Some(200)).as_deref(),
        Some("2027-08-18")
    );
    assert_eq!(
        preview(Phase::During, Some(365)).as_deref(),
        Some("2028-01-30")
    );
    for days in [Some(0), Some(1), Some(365)] {
        assert_eq!(preview(Phase::After, days), None, "{days:?}");
    }
    for phase in Phase::ALL {
        assert_eq!(preview(phase, None), None, "{phase:?}");
        assert_eq!(
            phase.line_due_preview(None, start, Some(d(2027, 2, 2))),
            None,
            "{phase:?} with an end"
        );
    }
    // Once the end is chosen, During is capped at it.
    assert_eq!(
        Phase::During
            .line_due_preview(Some(200), start, Some(d(2027, 2, 1)))
            .map(|d| d.to_string())
            .as_deref(),
        Some("2027-02-01")
    );
}
