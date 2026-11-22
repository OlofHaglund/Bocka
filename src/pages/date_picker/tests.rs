//! Tests of the pure date helpers of the calendar field.

use super::*;

#[test]
fn parse_splits_a_full_date() {
    assert_eq!(parse("2026-11-08"), Some((2026, 11, 8)));
    assert_eq!(parse("2000-01-01"), Some((2000, 1, 1)));
}

#[test]
fn parse_rejects_wrong_shapes() {
    for bad in ["", "2026", "2026-11", "abc-de-fg", "2026-xx-01", "2026-11-"] {
        assert_eq!(parse(bad), None, "{bad:?}");
    }
}

#[test]
fn days_in_month_has_the_usual_lengths() {
    let expected = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    for (i, days) in expected.into_iter().enumerate() {
        assert_eq!(days_in_month(2026, i as u32 + 1), days, "month {}", i + 1);
    }
}

#[test]
fn days_in_month_handles_leap_years() {
    assert_eq!(days_in_month(2024, 2), 29);
    assert_eq!(days_in_month(2023, 2), 28);
    // Century years: leap only when divisible by 400.
    assert_eq!(days_in_month(2000, 2), 29);
    assert_eq!(days_in_month(1900, 2), 28);
    assert_eq!(days_in_month(2100, 2), 28);
    assert_eq!(days_in_month(2400, 2), 29);
    assert_eq!(days_in_month(2000, 1), 31);
}

#[test]
fn first_weekday_counts_from_monday() {
    assert_eq!(first_weekday(2026, 11), 6, "2026-11-01 is a Sunday");
    assert_eq!(first_weekday(2024, 2), 3, "2024-02-01 is a Thursday");
    assert_eq!(first_weekday(2000, 1), 5, "2000-01-01 is a Saturday");
    assert_eq!(first_weekday(2026, 6), 0, "2026-06-01 is a Monday");
    assert_eq!(first_weekday(2024, 9), 6, "2024-09-01 is a Sunday");
    assert_eq!(first_weekday(2100, 1), 4, "2100-01-01 is a Friday");
    assert_eq!(first_weekday(2024, 3), 4, "2024-03-01 is a Friday");
    assert_eq!(first_weekday(2100, 3), 0, "2100-03-01 is a Monday");
}

#[test]
fn first_weekday_is_always_in_range() {
    for year in 2000..=2100 {
        for month in 1..=12 {
            assert!(first_weekday(year, month) < 7);
        }
    }
}

#[test]
fn next_day_inside_a_month() {
    assert_eq!(next_day("2026-11-08"), "2026-11-09");
    assert_eq!(next_day("2026-11-29"), "2026-11-30");
}

#[test]
fn next_day_at_month_and_year_ends() {
    assert_eq!(next_day("2026-11-30"), "2026-12-01");
    assert_eq!(next_day("2026-01-31"), "2026-02-01");
    assert_eq!(next_day("2026-12-31"), "2027-01-01");
}

#[test]
fn next_day_in_february() {
    assert_eq!(next_day("2026-02-28"), "2026-03-01");
    assert_eq!(next_day("2024-02-28"), "2024-02-29");
    assert_eq!(next_day("2024-02-29"), "2024-03-01");
    assert_eq!(next_day("1900-02-28"), "1900-03-01");
    assert_eq!(next_day("2000-02-28"), "2000-02-29");
}

#[test]
fn next_day_of_the_wrong_shape_is_empty() {
    for bad in ["", "garbage", "2026-11", "2026-xx-01"] {
        assert_eq!(next_day(bad), "", "{bad:?}");
    }
}

#[test]
fn short_date_drops_the_current_year_only() {
    assert_eq!(short_date("2026-03-05", "2026-11-08"), "03-05");
    assert_eq!(short_date("2026-12-31", "2026-01-01"), "12-31");
    assert_eq!(short_date("2025-03-05", "2026-11-08"), "2025-03-05");
    assert_eq!(short_date("2027-03-05", "2026-11-08"), "2027-03-05");
}

#[test]
fn short_date_leaves_malformed_input_unchanged() {
    assert_eq!(short_date("soon", "2026-11-08"), "soon");
    assert_eq!(short_date("", "2026-11-08"), "");
    assert_eq!(short_date("2026-03-05", "bad"), "2026-03-05");
    assert_eq!(short_date("2026-03-05", ""), "2026-03-05");
}

#[test]
fn shift_month_moves_within_a_year() {
    assert_eq!(shift_month((2026, 11), 0), (2026, 11));
    assert_eq!(shift_month((2026, 11), 1), (2026, 12));
    assert_eq!(shift_month((2026, 11), -1), (2026, 10));
    assert_eq!(shift_month((2026, 6), 12), (2027, 6));
    assert_eq!(shift_month((2026, 6), -12), (2025, 6));
}

#[test]
fn shift_month_crosses_year_ends() {
    assert_eq!(shift_month((2026, 12), 1), (2027, 1));
    assert_eq!(shift_month((2026, 1), -1), (2025, 12));
    assert_eq!(shift_month((2026, 11), 3), (2027, 2));
    assert_eq!(shift_month((2026, 2), -3), (2025, 11));
}

#[test]
fn shift_month_is_clamped_at_both_bounds() {
    assert_eq!(shift_month((2000, 1), -1), (2000, 1));
    assert_eq!(shift_month((2000, 1), -12), (2000, 1));
    assert_eq!(shift_month((2000, 3), -100), (2000, 1));
    assert_eq!(shift_month((2000, 2), -1), (2000, 1));
    assert_eq!(shift_month((2100, 12), 1), (2100, 12));
    assert_eq!(shift_month((2100, 12), 12), (2100, 12));
    assert_eq!(shift_month((2100, 10), 100), (2100, 12));
    assert_eq!(shift_month((2100, 11), 1), (2100, 12));
}
