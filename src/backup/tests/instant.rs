//! Instants to the microsecond (APP010): reading and writing them without SQL gives the same as
//! Postgres does.

use sqlx::PgPool;

use crate::{
    backup::instant::{parse, parse_exact, text},
    clock::{DAY, SECOND},
};

/// `count` numbers below `limit` that look random and are always the same.
fn numbers(count: usize, limit: i64) -> Vec<i64> {
    let mut state = 1u64;
    let next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        ((state >> 11) as i64) % limit
    };
    std::iter::repeat_with(next).take(count).collect()
}

/// Midnights, years and seconds where something carries over, and random times until 2200.
fn times() -> Vec<i64> {
    let mut times = vec![0, 1, SECOND - 1, SECOND, DAY - 1, DAY, 951_782_400 * SECOND];
    times.extend(numbers(2000, 230 * 365 * DAY));
    // Ends with zeros, which are left out.
    times.extend(
        numbers(300, 230 * 365 * DAY / 1000)
            .iter()
            .map(|at| at * 1000),
    );
    times
}

/// What is written is read as the same time, and is what Postgres writes, also before 1970.
#[sqlx::test]
async fn written_instants_are_those_of_postgres(pool: PgPool) {
    let mut all = times();
    for at in &all {
        assert_eq!(parse_exact(&text(*at)), Some(*at), "{at}");
    }
    let before: Vec<i64> = numbers(500, 900 * 365 * DAY).iter().map(|at| -at).collect();
    all.extend(before);
    all.extend([-1, -SECOND, -DAY, -DAY - 1]);
    let expected: Vec<String> = sqlx::query_scalar(
        "SELECT (to_json((timestamptz 'epoch' + make_interval(secs => at / 1000000)
                          + at % 1000000 * interval '1 microsecond') AT TIME ZONE 'UTC')
                 #>> '{}') || 'Z'
           FROM unnest($1::bigint[]) WITH ORDINALITY AS l(at, n) ORDER BY n",
    )
    .bind(&all)
    .fetch_all(&pool)
    .await
    .unwrap();
    for (at, expected) in all.iter().zip(expected) {
        assert_eq!(text(*at), expected, "{at}");
    }
}

/// Every number of decimals and any distance from UTC is read as by Postgres, rounded to
/// microseconds. An exact half is left out: Postgres rounds it to the even neighbour.
#[sqlx::test]
async fn read_instants_are_those_of_postgres(pool: PgPool) {
    let (nanos, offsets) = (numbers(2400, 1_000_000_000), numbers(2400, 15 * 60));
    let mut texts: Vec<String> = Vec::new();
    for (number, at) in times().into_iter().take(2000).enumerate() {
        let whole = text(at - at % SECOND);
        let whole = whole.strip_suffix('Z').unwrap();
        let decimals = &format!("{:09}", nanos[number])[..number % 9 + 1];
        if decimals.len() > 6 && decimals[6..].trim_end_matches('0') == "5" {
            continue;
        }
        let (hours, minutes) = (offsets[number] / 60, offsets[number] % 60);
        let sign = if number % 2 == 0 { '+' } else { '-' };
        let zone = match number % 5 {
            0 => "Z".to_owned(),
            _ => format!("{sign}{hours:02}:{minutes:02}"),
        };
        texts.push(format!("{whole}.{decimals}{zone}"));
    }
    texts.push("2026-12-31T23:59:59.999999501Z".into());
    let expected: Vec<i64> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM at::timestamptz) * 1000000)::bigint
           FROM unnest($1::text[]) WITH ORDINALITY AS l(at, n) ORDER BY n",
    )
    .bind(&texts)
    .fetch_all(&pool)
    .await
    .unwrap();
    for (text, expected) in texts.iter().zip(expected) {
        // A time before 1970 is refused.
        let expected = (expected >= 0).then_some(expected);
        assert_eq!(parse_exact(text), expected, "{text}");
    }
}

/// Rounding goes up from a half, into the next second and year if need be; [`parse`] cuts off.
#[test]
fn decimals_are_rounded_to_microseconds() {
    let second = 1_798_761_599; // 2026-12-31T23:59:59Z
    for (decimals, micros) in [
        ("", 0),
        (".1", 100_000),
        (".000001", 1),
        (".0000004", 0),
        (".0000005", 1),
        (".000000499", 0),
        (".123456789", 123_457),
        (".999999499", 999_999),
        (".9999995", SECOND),
        (".999999999", SECOND),
    ] {
        let written = format!("2026-12-31T23:59:59{decimals}Z");
        let expected = second * SECOND + micros;
        assert_eq!(parse_exact(&written), Some(expected), "{written}");
        assert_eq!(parse(&written), Some(second), "{written}");
    }
    assert_eq!(text((second + 1) * SECOND), "2027-01-01T00:00:00Z");
    assert_eq!(text(-1), "1969-12-31T23:59:59.999999Z");
    // An offset can't lead to a time before 1970, which would be written as a refused year.
    assert_eq!(parse_exact("1970-01-01T00:59:59.5+01:00"), None);
    assert_eq!(parse_exact("1970-01-01T01:00:00+01:00"), Some(0));
}

/// Both readings refuse the same texts.
#[test]
fn what_is_no_instant_is_refused_by_both() {
    for wrong in [
        "",
        "2026-11-14",
        "2026-11-14T18:00:00",
        "2026-11-14 18:00:00Z",
        "2026-11-14T18:00:00.Z",
        "2026-11-14T18:00:00.1234567890Z",
        "2026-02-29T18:00:00Z",
        "2026-11-14T24:00:00Z",
        "2026-11-14T18:00:60Z",
        "1969-12-31T23:59:59Z",
        "2201-01-01T00:00:00Z",
    ] {
        assert_eq!((parse(wrong), parse_exact(wrong)), (None, None), "{wrong}");
    }
}

/// Known differences: Postgres rounds an exact half to the even neighbour, and refuses a
/// distance from UTC of 16 hours or more, which no place on earth has.
#[sqlx::test]
async fn known_differences_from_postgres(pool: PgPool) {
    let read = async |text: &str| {
        let sql = "SELECT (extract(epoch FROM $1::text::timestamptz) * 1000000)::bigint";
        let at: Result<i64, _> = sqlx::query_scalar(sql).bind(text).fetch_one(&pool).await;
        at.ok()
    };
    let half = "1970-01-01T00:00:01.0000005Z";
    assert_eq!(
        (read(half).await, parse_exact(half)),
        (Some(SECOND), Some(SECOND + 1))
    );
    let far = "1970-01-02T00:00:00+16:00";
    assert_eq!(
        (read(far).await, parse_exact(far)),
        (None, Some(8 * 3600 * SECOND))
    );
}
