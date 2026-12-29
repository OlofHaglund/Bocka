//! Pure tests of the recurrence rules (TK001-A11, A12, TK003; `design/recurrence.md`):
//! `tasks::recurrence`. No database. The expected dates come from the specification
//! and from a calendar, not from the code.

use std::time::Instant;

use crate::tasks::{
    recurrence::{
        Pause, RecurError, RecurFields, RecurSpec, RecurText, Rule, Unit, Weekdays, next_due,
        next_due_until, parse_recurrence, parse_until, settled_due, shifted_start, skip_pauses,
        weekday_of,
    },
    validation::{CalDate, DATE_MAX},
};

/// A calendar day.
fn d(year: i32, month: u32, day: u32) -> CalDate {
    CalDate { year, month, day }
}

/// `YYYY-MM-DD` of an optional date, for readable assertion failures.
fn t(date: Option<CalDate>) -> String {
    date.map_or_else(|| "ended".to_owned(), |d| d.to_string())
}

/// The next due date of `rule` with the anchor equal to `due`, no pauses.
fn next(rule: Rule, due: CalDate, today: CalDate) -> String {
    t(next_due(rule, due, due, today, &[]))
}

/// The weekly rule on the weekdays `days` (text form, 1 is Monday).
fn weekly(days: &str) -> Rule {
    Rule::Weekly {
        weekdays: Weekdays::parse(days).unwrap(),
    }
}

/// A past day, so that `today` never limits the result.
const LONG_AGO: CalDate = CalDate {
    year: 2000,
    month: 1,
    day: 1,
};

#[test]
fn weekly_goes_to_the_next_weekday_strictly_after() {
    // 2026-11-09 is a Monday.
    assert_eq!(weekday_of(d(2026, 11, 9)), 1);
    let monday = weekly("1");
    assert_eq!(next(monday, d(2026, 11, 9), LONG_AGO), "2026-11-16");
    // Due on a Wednesday: the next Monday.
    assert_eq!(next(monday, d(2026, 11, 11), LONG_AGO), "2026-11-16");
    // Due on Sunday: the next day.
    assert_eq!(next(monday, d(2026, 11, 15), LONG_AGO), "2026-11-16");
    let sunday = weekly("7");
    assert_eq!(next(sunday, d(2026, 11, 9), LONG_AGO), "2026-11-15");
    assert_eq!(next(sunday, d(2026, 11, 15), LONG_AGO), "2026-11-22");
}

#[test]
fn monthly_day_clamps_to_the_end_of_short_months() {
    let r = Rule::MonthlyDay { day: 31 };
    assert_eq!(next(r, d(2027, 1, 31), LONG_AGO), "2027-02-28");
    assert_eq!(next(r, d(2027, 2, 28), LONG_AGO), "2027-03-31");
    assert_eq!(next(r, d(2027, 3, 31), LONG_AGO), "2027-04-30");
    assert_eq!(next(r, d(2028, 1, 31), LONG_AGO), "2028-02-29");
    assert_eq!(next(r, d(2028, 2, 29), LONG_AGO), "2028-03-31");
    assert_eq!(next(r, d(2026, 12, 31), LONG_AGO), "2027-01-31");
    let r = Rule::MonthlyDay { day: 30 };
    assert_eq!(next(r, d(2027, 1, 30), LONG_AGO), "2027-02-28");
    let r = Rule::MonthlyDay { day: 15 };
    assert_eq!(next(r, d(2026, 11, 3), LONG_AGO), "2026-11-15");
    assert_eq!(next(r, d(2026, 11, 15), LONG_AGO), "2026-12-15");
    assert_eq!(next(r, d(2026, 12, 20), LONG_AGO), "2027-01-15");
}

#[test]
fn monthly_first_and_last() {
    let first = Rule::MonthlyFirst;
    assert_eq!(next(first, d(2026, 11, 1), LONG_AGO), "2026-12-01");
    assert_eq!(next(first, d(2026, 11, 20), LONG_AGO), "2026-12-01");
    assert_eq!(next(first, d(2026, 12, 31), LONG_AGO), "2027-01-01");
    let last = Rule::MonthlyLast;
    assert_eq!(next(last, d(2026, 11, 5), LONG_AGO), "2026-11-30");
    assert_eq!(next(last, d(2026, 11, 30), LONG_AGO), "2026-12-31");
    assert_eq!(next(last, d(2027, 1, 31), LONG_AGO), "2027-02-28");
    assert_eq!(next(last, d(2028, 1, 31), LONG_AGO), "2028-02-29");
    assert_eq!(next(last, d(2028, 2, 29), LONG_AGO), "2028-03-31");
}

#[test]
fn yearly_feb_29_means_feb_28_in_other_years() {
    let r = Rule::Yearly { month: 2, day: 29 };
    assert_eq!(next(r, d(2028, 2, 29), LONG_AGO), "2029-02-28");
    assert_eq!(next(r, d(2029, 2, 28), LONG_AGO), "2030-02-28");
    assert_eq!(next(r, d(2031, 2, 28), LONG_AGO), "2032-02-29");
    assert_eq!(next(r, d(2027, 1, 10), LONG_AGO), "2027-02-28");
    let r = Rule::Yearly { month: 11, day: 8 };
    assert_eq!(next(r, d(2026, 11, 8), LONG_AGO), "2027-11-08");
    assert_eq!(next(r, d(2026, 11, 7), LONG_AGO), "2026-11-08");
    assert_eq!(next(r, d(2026, 12, 25), LONG_AGO), "2027-11-08");
}

#[test]
fn interval_months_are_counted_from_the_anchor_without_drift() {
    let r = Rule::Interval {
        n: 1,
        unit: Unit::Month,
    };
    let anchor = d(2027, 1, 31);
    // Walk it: each step uses the previous result as `due`, the anchor stays.
    let mut due = anchor;
    let mut seen = Vec::new();
    for _ in 0..4 {
        due = next_due(r, anchor, due, LONG_AGO, &[]).unwrap();
        seen.push(due.to_string());
    }
    assert_eq!(
        seen,
        ["2027-02-28", "2027-03-31", "2027-04-30", "2027-05-31"]
    );
    let two = Rule::Interval {
        n: 2,
        unit: Unit::Month,
    };
    let mut due = anchor;
    let mut seen = Vec::new();
    for _ in 0..3 {
        due = next_due(two, anchor, due, LONG_AGO, &[]).unwrap();
        seen.push(due.to_string());
    }
    assert_eq!(seen, ["2027-03-31", "2027-05-31", "2027-07-31"]);
    let twelve = Rule::Interval {
        n: 12,
        unit: Unit::Month,
    };
    assert_eq!(
        t(next_due(
            twelve,
            d(2028, 2, 29),
            d(2028, 2, 29),
            LONG_AGO,
            &[]
        )),
        "2029-02-28"
    );
}

#[test]
fn interval_days_and_weeks() {
    let days = Rule::Interval {
        n: 3,
        unit: Unit::Day,
    };
    assert_eq!(next(days, d(2026, 11, 8), LONG_AGO), "2026-11-11");
    assert_eq!(next(days, d(2026, 12, 30), LONG_AGO), "2027-01-02");
    let weeks = Rule::Interval {
        n: 2,
        unit: Unit::Week,
    };
    assert_eq!(next(weeks, d(2026, 11, 8), LONG_AGO), "2026-11-22");
    let one = Rule::Interval {
        n: 365,
        unit: Unit::Day,
    };
    assert_eq!(next(one, d(2027, 1, 1), LONG_AGO), "2028-01-01");
    assert_eq!(next(one, d(2028, 1, 1), LONG_AGO), "2028-12-31");
}

#[test]
fn interval_stays_on_the_anchor_grid_when_the_due_date_was_edited() {
    // Anchor 2026-11-01 every 7 days: the grid is 11-08, 11-15, ...
    let r = Rule::Interval {
        n: 7,
        unit: Unit::Day,
    };
    let anchor = d(2026, 11, 1);
    assert_eq!(
        t(next_due(r, anchor, d(2026, 11, 10), LONG_AGO, &[])),
        "2026-11-15"
    );
}

#[test]
fn after_done_counts_from_today_not_from_the_due_date() {
    let r = Rule::AfterDone {
        n: 3,
        unit: Unit::Day,
    };
    let due = d(2026, 11, 1);
    assert_eq!(t(next_due(r, due, due, d(2026, 11, 8), &[])), "2026-11-11");
    // Completed early: still today + N.
    let due = d(2026, 12, 1);
    assert_eq!(t(next_due(r, due, due, d(2026, 11, 8), &[])), "2026-11-11");
    let weeks = Rule::AfterDone {
        n: 2,
        unit: Unit::Week,
    };
    assert_eq!(
        t(next_due(weeks, due, due, d(2026, 11, 8), &[])),
        "2026-11-22"
    );
    let months = Rule::AfterDone {
        n: 1,
        unit: Unit::Month,
    };
    assert_eq!(
        t(next_due(months, due, due, d(2026, 1, 31), &[])),
        "2026-02-28"
    );
}

#[test]
fn missed_occurrences_are_skipped() {
    // Weekly Monday, due three weeks ago, checked on Sunday 2026-11-08.
    let r = weekly("1");
    let due = d(2026, 10, 19);
    assert_eq!(t(next_due(r, due, due, d(2026, 11, 8), &[])), "2026-11-09");
    // Checked on the Monday itself: the next one is the following Monday.
    assert_eq!(t(next_due(r, due, due, d(2026, 11, 9), &[])), "2026-11-16");
    // Daily, due long ago: tomorrow.
    let daily = Rule::Interval {
        n: 1,
        unit: Unit::Day,
    };
    let anchor = d(2026, 1, 1);
    assert_eq!(
        t(next_due(daily, anchor, d(2026, 1, 5), d(2026, 11, 8), &[])),
        "2026-11-09"
    );
    // Monthly day 5, overdue.
    let m = Rule::MonthlyDay { day: 5 };
    assert_eq!(
        t(next_due(
            m,
            d(2026, 1, 5),
            d(2026, 1, 5),
            d(2026, 11, 8),
            &[]
        )),
        "2026-12-05"
    );
}

#[test]
fn completing_early_still_moves_past_the_due_date() {
    let r = weekly("1");
    let due = d(2026, 12, 7);
    assert_eq!(t(next_due(r, due, due, d(2026, 11, 8), &[])), "2026-12-14");
    let m = Rule::MonthlyLast;
    let due = d(2026, 12, 31);
    assert_eq!(t(next_due(m, due, due, d(2026, 11, 8), &[])), "2027-01-31");
}

#[test]
fn pauses_push_the_date_after_the_pause() {
    let r = weekly("1");
    let due = d(2026, 11, 2);
    let today = d(2026, 11, 2);
    // Next would be 11-09; paused 11-05 .. 11-20: the first Monday after 11-20.
    let pause = Pause {
        from: d(2026, 11, 5),
        to: d(2026, 11, 20),
    };
    assert_eq!(t(next_due(r, due, due, today, &[pause])), "2026-11-23");
    // A pause that ends on a Monday: that Monday is paused, the next is later.
    let pause = Pause {
        from: d(2026, 11, 9),
        to: d(2026, 11, 16),
    };
    assert_eq!(t(next_due(r, due, due, today, &[pause])), "2026-11-23");
    // A pause that does not cover the date changes nothing.
    let pause = Pause {
        from: d(2026, 11, 10),
        to: d(2026, 11, 20),
    };
    assert_eq!(t(next_due(r, due, due, today, &[pause])), "2026-11-09");
}

#[test]
fn several_pauses_are_followed_in_any_order() {
    let r = weekly("1");
    let due = d(2026, 11, 2);
    let a = Pause {
        from: d(2026, 11, 8),
        to: d(2026, 11, 12),
    };
    let b = Pause {
        from: d(2026, 11, 16),
        to: d(2026, 11, 18),
    };
    let c = Pause {
        from: d(2026, 11, 20),
        to: d(2026, 11, 29),
    };
    // 11-09 in a, 11-16 in b, 11-23 in c, 11-30 free.
    for pauses in [[a, b, c], [c, b, a], [b, a, c]] {
        assert_eq!(t(next_due(r, due, due, due, &pauses)), "2026-11-30");
    }
    // Overlapping pauses.
    let x = Pause {
        from: d(2026, 11, 8),
        to: d(2026, 11, 20),
    };
    let y = Pause {
        from: d(2026, 11, 18),
        to: d(2026, 12, 3),
    };
    assert_eq!(t(next_due(r, due, due, due, &[x, y])), "2026-12-07");
}

#[test]
fn after_done_with_a_pause_goes_to_the_day_after_the_end() {
    let r = Rule::AfterDone {
        n: 3,
        unit: Unit::Day,
    };
    let today = d(2026, 11, 8);
    let pause = Pause {
        from: d(2026, 11, 10),
        to: d(2026, 11, 20),
    };
    assert_eq!(t(next_due(r, today, today, today, &[pause])), "2026-11-21");
    // Two chained pauses.
    let second = Pause {
        from: d(2026, 11, 21),
        to: d(2026, 11, 25),
    };
    assert_eq!(
        t(next_due(r, today, today, today, &[pause, second])),
        "2026-11-26"
    );
}

#[test]
fn a_result_after_2100_ends_the_rule() {
    let yearly = Rule::Yearly { month: 6, day: 1 };
    assert_eq!(next(yearly, d(2100, 6, 1), LONG_AGO), "ended");
    assert_eq!(next(yearly, d(2099, 6, 1), LONG_AGO), "2100-06-01");
    let monthly = Rule::MonthlyLast;
    assert_eq!(next(monthly, d(2100, 12, 31), LONG_AGO), "ended");
    assert_eq!(next(monthly, d(2100, 11, 30), LONG_AGO), "2100-12-31");
    // The last accepted day is allowed.
    let friday = weekly("5");
    assert_eq!(weekly_weekday(d(2100, 12, 31)), 5);
    assert_eq!(next(friday, d(2100, 12, 24), LONG_AGO), "2100-12-31");
    assert_eq!(next(friday, d(2100, 12, 31), LONG_AGO), "ended");
    let after = Rule::AfterDone {
        n: 1,
        unit: Unit::Day,
    };
    assert_eq!(
        t(next_due(
            after,
            d(2100, 12, 31),
            d(2100, 12, 31),
            d(2100, 12, 31),
            &[]
        )),
        "ended"
    );
    // A pause that pushes the date beyond the range ends it too.
    let pause = Pause {
        from: d(2100, 1, 1),
        to: d(2100, 12, 31),
    };
    let r = weekly("1");
    assert_eq!(
        t(next_due(
            r,
            d(2100, 6, 1),
            d(2100, 6, 1),
            d(2100, 6, 1),
            &[pause]
        )),
        "ended"
    );
    // Today past the range.
    assert_eq!(
        t(next_due(
            r,
            d(2100, 6, 1),
            d(2100, 6, 1),
            d(2101, 3, 1),
            &[]
        )),
        "ended"
    );
}

fn weekly_weekday(date: CalDate) -> u32 {
    weekday_of(date)
}

#[test]
fn a_2000_anchor_with_today_in_2100_is_fast() {
    let anchor = d(2000, 1, 1);
    let rules = [
        Rule::Interval {
            n: 1,
            unit: Unit::Day,
        },
        Rule::Interval {
            n: 1,
            unit: Unit::Month,
        },
        Rule::Interval {
            n: 365,
            unit: Unit::Day,
        },
        weekly("3"),
        Rule::MonthlyDay { day: 31 },
        Rule::Yearly { month: 2, day: 29 },
        Rule::AfterDone {
            n: 1,
            unit: Unit::Day,
        },
    ];
    let started = Instant::now();
    for rule in rules {
        let got = next_due(rule, anchor, anchor, d(2100, 12, 30), &[]);
        assert!(
            got.is_none_or(|g| g > d(2100, 12, 30) && g <= DATE_MAX),
            "{rule:?}"
        );
    }
    let daily = Rule::Interval {
        n: 1,
        unit: Unit::Day,
    };
    assert_eq!(
        t(next_due(daily, anchor, anchor, d(2100, 12, 30), &[])),
        "2100-12-31"
    );
    assert_eq!(
        t(next_due(daily, anchor, anchor, d(2100, 12, 31), &[])),
        "ended"
    );
    assert!(
        started.elapsed().as_millis() < 50,
        "took {:?}",
        started.elapsed()
    );
}

/// All the rule shapes the exhaustive loops use.
fn sample_rules() -> Vec<Rule> {
    let mut rules = vec![Rule::MonthlyFirst, Rule::MonthlyLast];
    rules.extend(["1", "2", "3", "4", "5", "6", "7"].map(weekly));
    rules.extend(["17", "135", "67", "12345", "1234567"].map(weekly));
    rules.extend([1, 15, 28, 29, 30, 31].map(|day| Rule::MonthlyDay { day }));
    rules.extend(
        [(1, 1), (2, 29), (2, 28), (12, 31), (4, 30)]
            .map(|(month, day)| Rule::Yearly { month, day }),
    );
    for unit in [Unit::Day, Unit::Week, Unit::Month] {
        for n in [1, 2, 7, 30, 31, 364, 365] {
            rules.push(Rule::Interval { n, unit });
            rules.push(Rule::AfterDone { n, unit });
        }
    }
    rules
}

#[test]
fn next_is_always_after_due_and_today_and_in_range_or_ended() {
    let days = [
        d(2000, 1, 1),
        d(2000, 2, 29),
        d(2024, 2, 29),
        d(2026, 11, 8),
        d(2027, 1, 31),
        d(2028, 2, 29),
        d(2050, 6, 15),
        d(2099, 12, 31),
        d(2100, 2, 28),
        d(2100, 12, 30),
        d(2100, 12, 31),
        d(2101, 1, 1),
    ];
    let mut checked = 0;
    for rule in sample_rules() {
        for anchor in days {
            for due in days {
                for today in days {
                    let pause = [Pause {
                        from: d(2026, 12, 1),
                        to: d(2027, 2, 1),
                    }];
                    for pauses in [&[][..], &pause[..]] {
                        let got = next_due(rule, anchor, due, today, pauses);
                        if let Some(n) = got {
                            let is_after_done = matches!(rule, Rule::AfterDone { .. });
                            assert!(n > today, "{rule:?} {anchor} {due} {today} -> {n}");
                            if !is_after_done {
                                assert!(n > due, "{rule:?} {anchor} {due} {today} -> {n}");
                            }
                            assert!(n <= DATE_MAX, "{rule:?} -> {n}");
                            assert!(
                                pauses.iter().all(|p| !(p.from <= n && n <= p.to)),
                                "{rule:?} {due} {today} -> {n} inside a pause"
                            );
                            assert!(n.month >= 1 && n.month <= 12 && n.day >= 1 && n.day <= 31);
                        }
                        checked += 1;
                    }
                }
            }
        }
    }
    assert!(checked > 100_000);
}

#[test]
fn walking_a_rule_forward_never_repeats_or_goes_back() {
    for rule in sample_rules() {
        let anchor = d(2026, 11, 8);
        let mut due = anchor;
        let mut today = anchor;
        for step in 0..60 {
            let Some(n) = next_due(rule, anchor, due, today, &[]) else {
                break;
            };
            assert!(n > due, "{rule:?} step {step}: {due} -> {n}");
            due = n;
            // Check on the due date itself (the common case).
            today = n;
        }
    }
}

#[test]
fn shifted_start_keeps_the_distance() {
    assert_eq!(
        shifted_start(d(2026, 11, 10), Some(d(2026, 11, 7)), d(2026, 11, 17)),
        Some(d(2026, 11, 14))
    );
    assert_eq!(
        shifted_start(d(2026, 11, 10), Some(d(2026, 11, 10)), d(2026, 12, 1)),
        Some(d(2026, 12, 1))
    );
    assert_eq!(shifted_start(d(2026, 11, 10), None, d(2026, 12, 1)), None);
    // Across a month and a leap day.
    assert_eq!(
        shifted_start(d(2028, 3, 5), Some(d(2028, 2, 20)), d(2028, 4, 5)),
        Some(d(2028, 3, 22))
    );
}

/// The start date stops at the first accepted date, 2000-01-01, when the due date moves back.
#[test]
fn shifted_start_is_never_before_the_first_date() {
    let shifted = |new_due| shifted_start(d(2026, 11, 20), Some(d(2000, 1, 11)), new_due);
    for (new_due, start) in [
        (d(2026, 11, 21), d(2000, 1, 12)),
        (d(2026, 11, 11), d(2000, 1, 2)),
        (d(2026, 11, 10), d(2000, 1, 1)),
        (d(2026, 11, 9), d(2000, 1, 1)),
        (d(2000, 1, 1), d(2000, 1, 1)),
    ] {
        assert_eq!(shifted(new_due), Some(start), "{new_due}");
    }
}

#[test]
fn describe_texts() {
    let cases = [
        (weekly("1"), "Every Monday"),
        (weekly("7"), "Every Sunday"),
        (weekly("15"), "Every Monday and Friday"),
        (weekly("135"), "Every Monday, Wednesday and Friday"),
        (weekly("67"), "Every Saturday and Sunday"),
        (weekly("12345"), "Every workday"),
        (weekly("1234567"), "Every day"),
        (Rule::MonthlyDay { day: 1 }, "Monthly, first day"),
        (Rule::MonthlyDay { day: 30 }, "Monthly on day 30"),
        (Rule::MonthlyDay { day: 31 }, "Monthly, last day"),
        (Rule::MonthlyFirst, "Monthly, first day"),
        (Rule::MonthlyLast, "Monthly, last day"),
        (Rule::Yearly { month: 2, day: 29 }, "Yearly on 02-29"),
        (
            Rule::Interval {
                n: 1,
                unit: Unit::Week,
            },
            "Every week",
        ),
        (
            Rule::Interval {
                n: 3,
                unit: Unit::Month,
            },
            "Every 3 months",
        ),
        (
            Rule::AfterDone {
                n: 3,
                unit: Unit::Day,
            },
            "3 days after completion",
        ),
        (
            Rule::AfterDone {
                n: 1,
                unit: Unit::Day,
            },
            "1 day after completion",
        ),
    ];
    for (rule, text) in cases {
        assert_eq!(rule.describe(), text);
        // The description survives a round trip through the DTO.
        assert_eq!(rule.to_spec().describe().as_deref(), Some(text));
    }
}

/// Fields of a rule: (recur, n, unit, weekday, month, day).
fn fields<'a>(f: [&'a str; 6]) -> RecurFields<'a> {
    RecurFields {
        recur: f[0],
        n: f[1],
        unit: f[2],
        weekday: f[3],
        month: f[4],
        day: f[5],
        until: "",
    }
}

fn parse(f: [&str; 6], due: Option<CalDate>) -> Result<Option<Rule>, RecurError> {
    parse_recurrence(&fields(f), due)
}

const DUE: Option<CalDate> = Some(CalDate {
    year: 2026,
    month: 11,
    day: 20,
});

#[test]
fn parser_accepts_every_kind() {
    assert_eq!(parse(["", "", "", "", "", ""], None), Ok(None));
    assert_eq!(parse(["", "", "", "", "", ""], DUE), Ok(None));
    assert_eq!(
        parse(["weekly", "", "", "3", "", ""], DUE),
        Ok(Some(weekly("3")))
    );
    assert_eq!(
        parse(["weekly", "", "", "135", "", ""], DUE),
        Ok(Some(weekly("135")))
    );
    assert_eq!(
        parse(["monthly_day", "", "", "", "", "31"], DUE),
        Ok(Some(Rule::MonthlyDay { day: 31 }))
    );
    assert_eq!(
        parse(["monthly_first", "", "", "", "", ""], DUE),
        Ok(Some(Rule::MonthlyFirst))
    );
    assert_eq!(
        parse(["monthly_last", "", "", "", "", ""], DUE),
        Ok(Some(Rule::MonthlyLast))
    );
    assert_eq!(
        parse(["yearly", "", "", "", "2", "29"], DUE),
        Ok(Some(Rule::Yearly { month: 2, day: 29 }))
    );
    assert_eq!(
        parse(["interval", "365", "month", "", "", ""], DUE),
        Ok(Some(Rule::Interval {
            n: 365,
            unit: Unit::Month
        }))
    );
    assert_eq!(
        parse(["after_done", "1", "week", "", "", ""], DUE),
        Ok(Some(Rule::AfterDone {
            n: 1,
            unit: Unit::Week
        }))
    );
}

#[test]
fn parser_rejects_every_hostile_value() {
    let bad: Vec<[&str; 6]> = vec![
        ["interval", "0", "day", "", "", ""],
        ["interval", "-1", "day", "", "", ""],
        ["interval", "366", "day", "", "", ""],
        ["interval", "99999999999", "day", "", "", ""],
        ["interval", "99999999999999999999999999", "day", "", "", ""],
        ["interval", "\u{663}", "day", "", "", ""],
        ["interval", "\u{ff13}", "day", "", "", ""],
        ["interval", "+3", "day", "", "", ""],
        ["interval", "3.0", "day", "", "", ""],
        ["interval", "1e2", "day", "", "", ""],
        ["interval", "0x3", "day", "", "", ""],
        ["interval", "3 3", "day", "", "", ""],
        ["interval", "3\u{a0}", "day", "", "", ""],
        ["interval", "3\0", "day", "", "", ""],
        ["interval", "", "day", "", "", ""],
        ["interval", "3", "", "", "", ""],
        ["interval", "3", "days", "", "", ""],
        ["interval", "3", "Day", "", "", ""],
        ["interval", "3", "year", "", "", ""],
        ["interval", "3", "\u{e5}r", "", "", ""],
        ["after_done", "0", "day", "", "", ""],
        ["after_done", "400", "week", "", "", ""],
        ["after_done", "", "", "", "", ""],
        ["weekly", "", "", "0", "", ""],
        ["weekly", "", "", "8", "", ""],
        ["weekly", "", "", "-1", "", ""],
        ["weekly", "", "", "", "", ""],
        ["weekly", "", "", "\u{665}", "", ""],
        ["weekly", "", "", "31", "", ""],
        ["weekly", "", "", "11", "", ""],
        ["weekly", "", "", "1355", "", ""],
        ["weekly", "", "", "01", "", ""],
        ["weekly", "", "", "12345678", "", ""],
        ["weekly", "", "", "1,3", "", ""],
        ["weekly", "", "", "1 3", "", ""],
        ["weekly", "", "", "1\u{663}", "", ""],
        ["weekly", "", "", "1\x003", "", ""],
        ["monthly_first", "", "", "135", "", ""],
        ["", "", "", "135", "", ""],
        ["monthly_day", "", "", "", "", "0"],
        ["monthly_day", "", "", "", "", "32"],
        ["monthly_day", "", "", "", "", ""],
        ["yearly", "", "", "", "2", "30"],
        ["yearly", "", "", "", "4", "31"],
        ["yearly", "", "", "", "13", "1"],
        ["yearly", "", "", "", "0", "1"],
        ["yearly", "", "", "", "", "1"],
        ["yearly", "", "", "", "1", ""],
        ["Weekly", "", "", "1", "", ""],
        ["WEEKLY", "", "", "1", "", ""],
        ["daily", "", "", "", "", ""],
        ["weekly;drop", "", "", "1", "", ""],
        ["weekly\0", "", "", "1", "", ""],
        ["<script>", "", "", "", "", ""],
        ["\u{3b1}", "", "", "", "", ""],
        // Parameters of another kind.
        ["weekly", "2", "", "1", "", ""],
        ["weekly", "", "day", "1", "", ""],
        ["weekly", "", "", "1", "1", ""],
        ["weekly", "", "", "1", "", "1"],
        ["monthly_day", "", "", "1", "", "5"],
        ["monthly_day", "", "", "", "1", "5"],
        ["monthly_day", "2", "", "", "", "5"],
        ["monthly_first", "", "", "1", "", ""],
        ["monthly_first", "", "", "", "", "1"],
        ["monthly_first", "", "month", "", "", ""],
        ["monthly_last", "1", "", "", "", ""],
        ["yearly", "", "", "1", "2", "3"],
        ["yearly", "1", "", "", "2", "3"],
        ["interval", "3", "day", "1", "", ""],
        ["interval", "3", "day", "", "1", ""],
        ["interval", "3", "day", "", "", "1"],
        ["after_done", "3", "day", "", "", "1"],
        // Parameters without a kind.
        ["", "3", "", "", "", ""],
        ["", "", "day", "", "", ""],
        ["", "", "", "1", "", ""],
        ["", "", "", "", "1", ""],
        ["", "", "", "", "", "1"],
    ];
    for f in bad {
        assert_eq!(parse(f, DUE), Err(RecurError::Invalid), "{f:?}");
        // Invalid input wins over a missing due date.
        assert_eq!(parse(f, None), Err(RecurError::Invalid), "{f:?} no due");
    }
}

#[test]
fn a_rule_without_a_due_date_needs_one() {
    for f in [
        ["weekly", "", "", "1", "", ""],
        ["monthly_first", "", "", "", "", ""],
        ["monthly_last", "", "", "", "", ""],
        ["monthly_day", "", "", "", "", "3"],
        ["yearly", "", "", "", "3", "3"],
        ["interval", "2", "day", "", "", ""],
        ["after_done", "2", "day", "", "", ""],
    ] {
        assert_eq!(parse(f, None), Err(RecurError::NeedsDue), "{f:?}");
    }
}

#[test]
fn parser_never_panics_on_odd_text() {
    let odd = [
        "",
        " ",
        "\u{0}",
        "\u{10ffff}",
        "9".repeat(10_000).leak(),
        "weekly".repeat(1000).leak(),
        "\u{202e}1",
        "\u{200b}",
    ];
    for a in odd {
        for b in odd {
            let _ = parse_recurrence(&fields([a, b, a, b, a, b]), DUE);
            let _ = parse_recurrence(&fields(["interval", a, b, "", "", ""]), None);
        }
    }
}

/// TK001: the text form of weekdays is ascending digits; every set survives a round
/// trip, and anything else is refused.
#[test]
fn weekdays_text_form() {
    let mut valid = 0;
    for bits in 1u32..128 {
        let days: Vec<u32> = (1..=7).filter(|d| bits & (1 << (d - 1)) != 0).collect();
        let text: String = days.iter().map(u32::to_string).collect();
        let set = Weekdays::parse(&text).expect(&text);
        assert_eq!(set.to_string(), text);
        assert_eq!(set.days().collect::<Vec<_>>(), days);
        assert_eq!(Weekdays::from_days(days.iter().copied()), Some(set));
        for day in 0..=40 {
            assert_eq!(set.contains(day), days.contains(&day), "{text} {day}");
        }
        valid += 1;
    }
    assert_eq!(valid, 127);
    assert_eq!(Weekdays::ALL.to_string(), "1234567");
    assert_eq!(Weekdays::WORKDAYS.to_string(), "12345");
    for bad in [
        "", "0", "8", "9", "31", "11", "1,3", "1 3", " 1", "-1", "a", "\u{661}", "\u{ff11}",
    ] {
        assert_eq!(Weekdays::parse(bad), None, "{bad:?}");
    }
    assert_eq!(Weekdays::parse(&"1".repeat(1_000_000)), None);
    for bad in [
        vec![],
        vec![0],
        vec![8],
        vec![13, 5],
        vec![3, 1],
        vec![2, 2],
        vec![u32::MAX],
    ] {
        assert_eq!(Weekdays::from_days(bad.clone()), None, "{bad:?}");
    }
}

/// TK001: a toggle adds or removes one day; the last day cannot be removed.
#[test]
fn weekdays_toggle() {
    let set = |text| Weekdays::parse(text);
    assert_eq!(set("1").unwrap().toggled(3), set("13"));
    assert_eq!(set("35").unwrap().toggled(1), set("135"));
    assert_eq!(set("135").unwrap().toggled(3), set("15"));
    assert_eq!(set("123456").unwrap().toggled(7), Some(Weekdays::ALL));
    for day in 1..=7 {
        let one = Weekdays::from_days([day]).unwrap();
        assert_eq!(one.toggled(day), None, "{day}");
    }
}

/// TK001: a rule on several weekdays goes to the nearest of them after the due date.
#[test]
fn several_weekdays_go_to_the_nearest_one() {
    // 2026-11-09 is a Monday.
    let r = weekly("135");
    assert_eq!(next(r, d(2026, 11, 9), LONG_AGO), "2026-11-11");
    assert_eq!(next(r, d(2026, 11, 10), LONG_AGO), "2026-11-11");
    assert_eq!(next(r, d(2026, 11, 11), LONG_AGO), "2026-11-13");
    assert_eq!(next(r, d(2026, 11, 13), LONG_AGO), "2026-11-16");
    // Sunday to Monday, and back to Sunday.
    let wrap = weekly("17");
    assert_eq!(next(wrap, d(2026, 11, 15), LONG_AGO), "2026-11-16");
    assert_eq!(next(wrap, d(2026, 11, 16), LONG_AGO), "2026-11-22");
    // Workdays skip the weekend, every day does not.
    let workdays = weekly("12345");
    assert_eq!(next(workdays, d(2026, 11, 12), LONG_AGO), "2026-11-13");
    assert_eq!(next(workdays, d(2026, 11, 13), LONG_AGO), "2026-11-16");
    assert_eq!(next(workdays, d(2026, 11, 14), LONG_AGO), "2026-11-16");
    let mut day = d(2026, 12, 25);
    for want in ["2026-12-26", "2026-12-27", "2026-12-28", "2026-12-29"] {
        let got = next_due(weekly("1234567"), day, day, LONG_AGO, &[]);
        assert_eq!(t(got), want);
        day = got.unwrap();
    }
}

/// TK003, EV001: missed occurrences and pauses with several weekdays.
#[test]
fn several_weekdays_skip_missed_and_paused_days() {
    let r = weekly("135");
    let due = d(2026, 10, 19);
    // Checked three weeks late, on a Sunday, a Monday and a Tuesday.
    assert_eq!(next(r, due, d(2026, 11, 8)), "2026-11-09");
    assert_eq!(next(r, due, d(2026, 11, 9)), "2026-11-11");
    assert_eq!(next(r, due, d(2026, 11, 10)), "2026-11-11");
    let due = d(2026, 11, 9);
    for (from, to, want) in [
        (10, 10, "2026-11-11"),
        (11, 11, "2026-11-13"),
        (11, 12, "2026-11-13"),
        (10, 14, "2026-11-16"),
        (11, 16, "2026-11-18"),
    ] {
        let pause = Pause {
            from: d(2026, 11, from),
            to: d(2026, 11, to),
        };
        assert_eq!(t(next_due(r, due, due, due, &[pause])), want, "{from}-{to}");
    }
}

// ---------------------------------------------------------------------------
// The last day of a rule ("Forever or until")
// ---------------------------------------------------------------------------

/// TK001-A11: the last day is empty (forever) or a date of the date rules; it may be
/// before the due date.
#[test]
fn parse_until_accepts_dates_and_empty() {
    let until = |text| {
        parse_until(&RecurFields {
            until: text,
            ..fields(["weekly", "", "", "1", "", ""])
        })
    };
    assert_eq!(until(""), Ok(None));
    assert_eq!(until(" "), Ok(None));
    assert_eq!(until("2027-06-30"), Ok(Some(d(2027, 6, 30))));
    assert_eq!(until("2028-02-29"), Ok(Some(d(2028, 2, 29))));
    assert_eq!(until("2000-01-01"), Ok(Some(d(2000, 1, 1))));
    assert_eq!(until("2100-12-31"), Ok(Some(DATE_MAX)));
}

/// Texts that are not a last day.
const BAD_UNTIL: [&str; 14] = [
    "x",
    "until",
    "2027-6-30",
    "2027-06-31",
    "2027-02-29",
    "2027-13-01",
    "2027-00-10",
    "20270630",
    "2027-06-30T00:00",
    "2027-06-30 2027-07-01",
    "1999-12-31",
    "2101-01-01",
    "\u{662}027-06-30",
    "\u{0}",
];

/// TK001-A11: anything else is `recur_invalid` (also a date out of range), and so is
/// any last day, even a good one, without a kind.
#[test]
fn parse_until_rejects_everything_else() {
    for text in BAD_UNTIL {
        let with = |f| RecurFields {
            until: text,
            ..fields(f)
        };
        let weekly = with(["weekly", "", "", "1", "", ""]);
        assert_eq!(parse_until(&weekly), Err(RecurError::Invalid), "{text:?}");
        assert_eq!(
            parse_recurrence(&with(["", "", "", "", "", ""]), DUE),
            Err(RecurError::Invalid),
            "{text:?}"
        );
    }
    let alone = RecurFields {
        until: "2027-06-30",
        ..Default::default()
    };
    assert_eq!(parse_recurrence(&alone, DUE), Err(RecurError::Invalid));
    assert_eq!(parse_recurrence(&alone, None), Err(RecurError::Invalid));
}

/// "Forever or until": for every kind, a next date on the last day is the next date,
/// and one day later the rule has ended; without a last day it goes on.
#[test]
fn next_due_until_includes_the_last_day_for_every_kind() {
    let today = d(2026, 11, 8);
    let unit = |n, unit| Rule::Interval { n, unit };
    for (rule, due, next, day_before) in [
        (
            weekly("1"),
            d(2026, 11, 9),
            d(2026, 11, 16),
            d(2026, 11, 15),
        ),
        (
            weekly("13"),
            d(2026, 11, 9),
            d(2026, 11, 11),
            d(2026, 11, 10),
        ),
        (
            Rule::MonthlyDay { day: 31 },
            d(2027, 1, 31),
            d(2027, 2, 28),
            d(2027, 2, 27),
        ),
        (
            Rule::MonthlyFirst,
            d(2026, 12, 1),
            d(2027, 1, 1),
            d(2026, 12, 31),
        ),
        (
            Rule::MonthlyLast,
            d(2026, 11, 30),
            d(2026, 12, 31),
            d(2026, 12, 30),
        ),
        (
            Rule::Yearly { month: 2, day: 29 },
            d(2028, 2, 29),
            d(2029, 2, 28),
            d(2029, 2, 27),
        ),
        (
            unit(3, Unit::Day),
            d(2026, 11, 8),
            d(2026, 11, 11),
            d(2026, 11, 10),
        ),
        (
            unit(2, Unit::Week),
            d(2026, 11, 8),
            d(2026, 11, 22),
            d(2026, 11, 21),
        ),
        (
            unit(1, Unit::Month),
            d(2028, 1, 31),
            d(2028, 2, 29),
            d(2028, 2, 28),
        ),
        (
            Rule::AfterDone {
                n: 3,
                unit: Unit::Day,
            },
            d(2026, 11, 1),
            d(2026, 11, 11),
            d(2026, 11, 10),
        ),
    ] {
        let at = |until| t(next_due_until(rule, until, due, due, today, &[]));
        assert_eq!(at(Some(next)), next.to_string(), "{rule:?}");
        assert_eq!(at(Some(day_before)), "ended", "{rule:?}");
        assert_eq!(at(None), next.to_string(), "{rule:?}");
        assert_eq!(at(Some(DATE_MAX)), next.to_string(), "{rule:?}");
        // The due date itself, and a last day before it.
        assert_eq!(at(Some(due.min(today))), "ended", "{rule:?}");
        assert_eq!(at(Some(LONG_AGO)), "ended", "{rule:?}");
    }
    // The end of the calendar ends a rule whose last day is that end.
    let daily = unit(1, Unit::Day);
    let end = next_due_until(daily, Some(DATE_MAX), DATE_MAX, DATE_MAX, today, &[]);
    assert_eq!(end, None);
}

/// A missed series that would only resume after the last day, and a pause that pushes
/// the date past it, end the rule; up to and including it they do not.
#[test]
fn next_due_until_after_missed_days_and_pauses() {
    let monday = weekly("1");
    let due = d(2026, 11, 2);
    // Checked on Wednesday 11-18: the next Monday is 11-23.
    let missed = |until| {
        t(next_due_until(
            monday,
            Some(until),
            due,
            due,
            d(2026, 11, 18),
            &[],
        ))
    };
    assert_eq!(missed(d(2026, 11, 22)), "ended");
    assert_eq!(missed(d(2026, 11, 23)), "2026-11-23");
    let pause = [Pause {
        from: d(2026, 11, 9),
        to: d(2026, 11, 15),
    }];
    let paused = |rule, until| t(next_due_until(rule, Some(until), due, due, due, &pause));
    assert_eq!(paused(monday, d(2026, 11, 15)), "ended");
    assert_eq!(paused(monday, d(2026, 11, 16)), "2026-11-16");
    let after = Rule::AfterDone {
        n: 1,
        unit: Unit::Week,
    };
    assert_eq!(paused(after, d(2026, 11, 15)), "ended");
    assert_eq!(paused(after, d(2026, 11, 16)), "2026-11-16");
}

/// The last day goes through the DTO, the picker fields and back for every kind, and
/// is in the description; without one nothing is added.
#[test]
fn the_last_day_survives_the_dto_and_the_picker_fields() {
    for rule in sample_rules() {
        for until in [None, Some(d(2027, 6, 30))] {
            let spec = RecurSpec::new(rule, until);
            assert_eq!(spec.until, until.map(|u| u.to_string()));
            let text = RecurText::of_spec(Some(&spec));
            assert_eq!(text.until, spec.until.clone().unwrap_or_default());
            assert_eq!(text.to_spec().as_ref(), Some(&spec), "{rule:?}");
            let want = match until {
                Some(_) => format!("{} until 2027-06-30", rule.describe()),
                None => rule.describe(),
            };
            assert_eq!(spec.describe(), Some(want));
            // Forever is left out of the JSON, and JSON without it is forever.
            let json = serde_json::to_string(&spec).unwrap();
            assert_eq!(json.contains("until"), until.is_some(), "{json}");
            assert_eq!(serde_json::from_str::<RecurSpec>(&json).unwrap(), spec);
        }
    }
    assert_eq!(RecurText::of_spec(None), RecurText::default());
    assert_eq!(RecurText::default().to_spec(), None);
    let mut bad = RecurText::of_rule(Some(weekly("1")));
    assert_eq!(bad.until, "");
    bad.until = "2027-06-31".to_owned();
    assert_eq!(bad.to_spec(), None);
}

/// Day `day` of November 2026 (31 is 12-01); the 9th is a Monday.
fn nov(day: u32) -> CalDate {
    match day {
        1..=30 => d(2026, 11, day),
        _ => d(2026, 12, day - 30),
    }
}

/// The pause from `from` to `to` in November 2026.
fn pause(from: u32, to: u32) -> Pause {
    Pause {
        from: nov(from),
        to: nov(to),
    }
}

/// EV003 (`design/events.md` "Pausing"): where a task goes when its pauses changed.
#[test]
fn settled_due_goes_back_as_far_as_the_pauses_allow() {
    let monday = weekly("1");
    let after = Rule::AfterDone {
        n: 3,
        unit: Unit::Day,
    };
    // The rule, due now, the date without pauses, today, the pauses, the result.
    type Case<'a> = (Rule, u32, Option<u32>, u32, &'a [Pause], CalDate);
    let cases: [Case<'_>; 22] = [
        // Never moved: stays, whatever today is, unless it is inside a pause.
        (monday, 16, None, 8, &[], nov(16)),
        (monday, 16, None, 25, &[], nov(16)),
        (monday, 16, None, 8, &[pause(9, 15), pause(17, 30)], nov(16)),
        (monday, 16, None, 8, &[pause(16, 16)], nov(23)),
        (after, 16, None, 8, &[pause(10, 20)], nov(21)),
        // Moved: the old date, or what the pauses leave.
        (monday, 16, Some(9), 8, &[], nov(9)),
        (monday, 30, Some(9), 8, &[pause(9, 15)], nov(16)),
        (
            monday,
            30,
            Some(9),
            8,
            &[pause(16, 22), pause(9, 15)],
            nov(23),
        ),
        (monday, 30, Some(9), 8, &[pause(10, 29)], nov(9)),
        (after, 16, Some(12), 8, &[], nov(12)),
        (after, 21, Some(12), 8, &[pause(12, 13)], nov(14)),
        // The old date is today, or has passed.
        (monday, 30, Some(9), 9, &[], nov(9)),
        (monday, 30, Some(9), 10, &[], nov(16)),
        (monday, 30, Some(9), 16, &[], nov(16)),
        (monday, 30, Some(9), 10, &[pause(16, 17)], nov(23)),
        (after, 21, Some(12), 13, &[], nov(13)),
        (after, 21, Some(12), 13, &[pause(13, 14)], nov(15)),
        // Never later than now, also when it is overdue itself ...
        (monday, 16, Some(9), 20, &[], nov(16)),
        (after, 16, Some(12), 20, &[], nov(16)),
        (monday, 16, Some(9), 8, &[pause(9, 15)], nov(16)),
        // ... unless its date is paused.
        (monday, 16, Some(9), 8, &[pause(9, 22)], nov(23)),
        (monday, 16, Some(9), 20, &[pause(16, 23)], nov(30)),
    ];
    for (i, (rule, due, unpaused, today, pauses, want)) in cases.into_iter().enumerate() {
        let got = settled_due(
            rule,
            nov(9),
            nov(due),
            unpaused.map(nov),
            nov(today),
            pauses,
        );
        assert_eq!(t(got), want.to_string(), "case {i}");
    }
}

/// EV003: no date after the pause (2100-12-31): `None`; without a pause on its date the
/// task stays instead.
#[test]
fn settled_due_at_the_end_of_the_calendar() {
    let monday = weekly("1");
    let (due, old) = (d(2100, 12, 27), d(2100, 12, 20));
    let to_the_end = |from| [Pause { from, to: DATE_MAX }];
    for unpaused in [None, Some(old)] {
        let got = settled_due(monday, old, due, unpaused, old, &to_the_end(old));
        assert_eq!(t(got), "ended", "{unpaused:?}");
    }
    let today = d(2100, 12, 28);
    for pauses in [vec![], to_the_end(today).to_vec()] {
        let got = settled_due(monday, old, due, Some(old), today, &pauses);
        assert_eq!(got, Some(due));
    }
    let before = d(2100, 12, 21);
    let got = settled_due(monday, old, due, Some(old), before, &to_the_end(before));
    assert_eq!(t(got), "ended");
}

/// EV003 for every kind of rule, old and new pauses and days: the result is never
/// paused, never overdue unless the task stays, never later unless its date is paused;
/// without pauses the old date comes back, doing it twice changes nothing, and putting
/// the old pauses back gives the old result.
#[test]
fn settled_due_holds_its_promises_for_every_rule() {
    let inside =
        |date: CalDate, pauses: &[Pause]| pauses.iter().any(|p| p.from <= date && date <= p.to);
    let sets = [
        vec![],
        vec![pause(9, 9)],
        vec![pause(9, 22)],
        vec![pause(1, 15)],
        vec![pause(16, 31)],
        vec![pause(9, 12), pause(13, 18)],
        vec![pause(14, 25), pause(9, 10)],
        vec![pause(9, 20), pause(12, 28)],
        vec![Pause {
            from: nov(9),
            to: d(2028, 3, 1),
        }],
    ];
    let first = nov(9);
    for rule in sample_rules() {
        for old in &sets {
            let due = skip_pauses(rule, first, first, old).unwrap();
            for new in &sets {
                for today in [nov(1), nov(9), nov(10), nov(17), nov(31), d(2027, 5, 3)] {
                    let what = format!("{rule:?} {old:?} {new:?} {today}");
                    let settle = |due, pauses: &[Pause]| {
                        settled_due(rule, first, due, Some(first), today, pauses).unwrap()
                    };
                    let got = settle(due, new);
                    assert!(!inside(got, new), "{what}: {got} is paused");
                    assert!(got == due || got >= today, "{what}: {got} is overdue");
                    assert!(got <= due || inside(due, new), "{what}: {got} is later");
                    assert_eq!(settle(got, new), got, "{what}: twice");
                    if today <= first {
                        if new.is_empty() {
                            assert_eq!(got, first, "{what}");
                        }
                        assert_eq!(settle(got, old), due, "{what}: and back");
                    }
                }
            }
        }
    }
}
