//! Recurrence rules of tasks (TK001, TK003, TK004; `design/recurrence.md`): the
//! strict parser of the request fields, the next-date arithmetic and the short
//! description shown in the list. Pure and total: no function panics, whatever
//! the input, and no search steps day by day (the work is a few arithmetic
//! jumps, TK001-A12). Compiled for the browser too, so the dialog can show the
//! next date; the server never trusts a date computed by the browser.

use serde::{Deserialize, Serialize};

use super::validation::{CalDate, DATE_MAX, DATE_MIN, days_in_month, parse_date};

/// Longest `n` of an `interval` or `after_done` rule.
pub const N_MAX: u32 = 365;

/// The unit of an `interval` or `after_done` rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// Days.
    Day,
    /// Weeks (seven days).
    Week,
    /// Calendar months.
    Month,
}

impl Unit {
    /// The unit's name in requests and in the database.
    pub fn name(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }

    /// The unit named by `name` (exactly `day`, `week` or `month`).
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "day" => Some(Self::Day),
            "week" => Some(Self::Week),
            "month" => Some(Self::Month),
            _ => None,
        }
    }
}

/// A non-empty set of weekdays. Its text form (requests, database) is the digits of
/// the days in ascending order, 1 Monday to 7 Sunday: `135` is Monday, Wednesday
/// and Friday.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Weekdays(
    /// Bit `d - 1` is set when weekday `d` is in the set; never 0.
    u8,
);

impl Weekdays {
    /// Monday to Sunday.
    pub const ALL: Self = Self(0b111_1111);
    /// Monday to Friday.
    pub const WORKDAYS: Self = Self(0b001_1111);

    /// The set of `days`, which must be strictly ascending, from 1 to 7 and at
    /// least one.
    pub fn from_days(days: impl IntoIterator<Item = u32>) -> Option<Self> {
        let mut bits = 0u8;
        let mut last = 0;
        for day in days {
            if day <= last || day > 7 {
                return None;
            }
            bits |= 1 << (day - 1);
            last = day;
        }
        (bits != 0).then_some(Self(bits))
    }

    /// The set written as `text` (ASCII digits, see [`Weekdays`]).
    pub fn parse(text: &str) -> Option<Self> {
        // An unknown character counts as day 0, which `from_days` refuses.
        Self::from_days(text.chars().map(|c| c.to_digit(10).unwrap_or(0)))
    }

    /// True when weekday `day` (1 to 7) is in the set.
    pub fn contains(self, day: u32) -> bool {
        (1..=7).contains(&day) && self.0 & (1 << (day - 1)) != 0
    }

    /// The days in ascending order.
    pub fn days(self) -> impl Iterator<Item = u32> {
        (1..=7).filter(move |day| self.contains(*day))
    }

    /// The set with `day` added or removed; `None` when no day would be left.
    pub fn toggled(self, day: u32) -> Option<Self> {
        Self::from_days((1..=7).filter(|d| self.contains(*d) != (*d == day)))
    }

    /// "Every day", "Every workday", "Every Monday", "Every Monday and Friday".
    fn describe(self) -> String {
        match self {
            Self::ALL => return "Every day".to_owned(),
            Self::WORKDAYS => return "Every workday".to_owned(),
            _ => {}
        }
        let names: Vec<&str> = self.days().map(weekday_name).collect();
        match names.split_last() {
            Some((last, rest)) if !rest.is_empty() => {
                format!("Every {} and {last}", rest.join(", "))
            }
            _ => format!("Every {}", names.concat()),
        }
    }
}

impl std::fmt::Display for Weekdays {
    /// Writes the text form.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.days().try_for_each(|day| write!(f, "{day}"))
    }
}

/// One recurrence rule, with parameters already in range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// Every week on each of `weekdays`; all seven is a daily rule.
    Weekly {
        /// The weekdays, at least one.
        weekdays: Weekdays,
    },
    /// The same day every month; past the month's end it means the last day.
    MonthlyDay {
        /// Day of the month, 1 to 31.
        day: u32,
    },
    /// The 1st of every month.
    MonthlyFirst,
    /// The last day of every month.
    MonthlyLast,
    /// The same date every year; 29 February means 28 February in other years.
    Yearly {
        /// Month, 1 to 12.
        month: u32,
        /// Day, 1 to the length of the month in a leap year.
        day: u32,
    },
    /// The anchor date plus k times `n` units (k = 1, 2, ...).
    Interval {
        /// Number of units, 1 to [`N_MAX`].
        n: u32,
        /// The unit.
        unit: Unit,
    },
    /// `n` units after the day the task was last completed.
    AfterDone {
        /// Number of units, 1 to [`N_MAX`].
        n: u32,
        /// The unit.
        unit: Unit,
    },
}

/// A period during which a recurring task is paused by an event (EV001),
/// both days included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pause {
    /// First paused day.
    pub from: CalDate,
    /// Last paused day.
    pub to: CalDate,
}

/// Why a recurrence was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecurError {
    /// Unknown kind, a number that is not ASCII digits or out of range, or
    /// parameters that the kind does not use.
    Invalid,
    /// A rule without a due date.
    NeedsDue,
}

/// The request fields of a rule, as borrowed text. All empty means no rule.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecurFields<'a> {
    /// The kind name, or empty.
    pub recur: &'a str,
    /// `n` of `interval` and `after_done`.
    pub n: &'a str,
    /// `day`, `week` or `month` for `interval` and `after_done`.
    pub unit: &'a str,
    /// The [`Weekdays`] for `weekly`.
    pub weekday: &'a str,
    /// Month 1 to 12 for `yearly`.
    pub month: &'a str,
    /// Day of the month for `monthly_day` and `yearly`.
    pub day: &'a str,
    /// The last day the task may be due (`YYYY-MM-DD`); empty repeats forever.
    pub until: &'a str,
}

/// The same fields as owned text: the state of the pickers in the browser.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecurText {
    /// The kind name, or empty.
    pub recur: String,
    /// `n` of `interval` and `after_done`.
    pub n: String,
    /// `day`, `week` or `month`.
    pub unit: String,
    /// The [`Weekdays`].
    pub weekday: String,
    /// Month 1 to 12.
    pub month: String,
    /// Day of the month.
    pub day: String,
    /// The last day (`YYYY-MM-DD`), or empty for forever.
    pub until: String,
}

impl RecurText {
    /// The fields of a request, where a missing field counts as empty.
    pub fn from_request(
        recur: Option<String>,
        n: Option<String>,
        unit: Option<String>,
        weekday: Option<String>,
        month: Option<String>,
        day: Option<String>,
        until: Option<String>,
    ) -> Self {
        Self {
            recur: recur.unwrap_or_default(),
            n: n.unwrap_or_default(),
            unit: unit.unwrap_or_default(),
            weekday: weekday.unwrap_or_default(),
            month: month.unwrap_or_default(),
            day: day.unwrap_or_default(),
            until: until.unwrap_or_default(),
        }
    }

    /// The borrowed form, for [`parse_recurrence`].
    pub fn as_fields(&self) -> RecurFields<'_> {
        RecurFields {
            recur: &self.recur,
            n: &self.n,
            unit: &self.unit,
            weekday: &self.weekday,
            month: &self.month,
            day: &self.day,
            until: &self.until,
        }
    }

    /// The text fields of `rule`, forever: only the parameters the kind uses are filled.
    pub fn of_rule(rule: Option<Rule>) -> Self {
        let Some(rule) = rule else {
            return Self::default();
        };
        let spec = rule.to_spec();
        let text = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
        Self {
            recur: spec.kind,
            n: text(spec.n),
            unit: spec.unit.unwrap_or_default(),
            weekday: spec.weekday.unwrap_or_default(),
            month: text(spec.month),
            day: text(spec.day),
            until: String::new(),
        }
    }

    /// The text fields of a stored rule with its last day (all empty for none).
    pub fn of_spec(spec: Option<&RecurSpec>) -> Self {
        let Some((spec, rule)) = spec.and_then(|s| Some((s, Rule::from_spec(s)?))) else {
            return Self::default();
        };
        Self {
            until: spec.until.clone().unwrap_or_default(),
            ..Self::of_rule(Some(rule))
        }
    }

    /// The fields as a [`RecurSpec`]; `None` for no rule or fields that are not valid.
    pub fn to_spec(&self) -> Option<RecurSpec> {
        let fields = self.as_fields();
        let rule = parse_fields(&fields).ok().flatten()?;
        let until = parse_until(&fields).ok()?;
        Some(RecurSpec::new(rule, until))
    }

    /// The text fields for a rule of `kind` with defaults taken from the due
    /// date `due` (`YYYY-MM-DD`, may be empty or malformed): the weekday, day or
    /// month and day of that date, otherwise 1 and the day unit. An unknown or
    /// empty kind gives no rule.
    pub fn defaults(kind: &str, due: &str) -> Self {
        let date = super::validation::parse_date(due).ok().flatten();
        let weekday = date.map_or(1, weekday_of);
        let (month, day) = date.map_or((1, 1), |d| (d.month, d.day));
        let rule = match kind {
            "weekly" => Weekdays::from_days([weekday]).map(|weekdays| Rule::Weekly { weekdays }),
            "monthly_day" => Some(Rule::MonthlyDay { day }),
            "monthly_first" => Some(Rule::MonthlyFirst),
            "monthly_last" => Some(Rule::MonthlyLast),
            "yearly" => Some(Rule::Yearly { month, day }),
            "interval" => Some(Rule::Interval {
                n: 1,
                unit: Unit::Day,
            }),
            "after_done" => Some(Rule::AfterDone {
                n: 1,
                unit: Unit::Day,
            }),
            _ => None,
        };
        Self::of_rule(rule)
    }
}

/// A rule as sent to the browser (list rows and the detail view). Built from a
/// stored rule only, so it always passes [`Rule::from_spec`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RecurSpec {
    /// The kind name (`weekly`, `monthly_day`, ...).
    pub kind: String,
    /// `n` of `interval` and `after_done`.
    pub n: Option<u32>,
    /// `day`, `week` or `month`.
    pub unit: Option<String>,
    /// The [`Weekdays`].
    pub weekday: Option<String>,
    /// Month 1 to 12.
    pub month: Option<u32>,
    /// Day of the month.
    pub day: Option<u32>,
    /// The last day (`YYYY-MM-DD`); `None` repeats forever.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
}

impl RecurSpec {
    /// The spec of `rule` with its last day.
    pub fn new(rule: Rule, until: Option<CalDate>) -> Self {
        Self {
            until: until.map(|day| day.to_string()),
            ..rule.to_spec()
        }
    }

    /// The short description of the rule ("Every Monday", "Every Monday until
    /// 2027-06-30"), or `None` for a spec that is not a valid rule.
    pub fn describe(&self) -> Option<String> {
        let text = Rule::from_spec(self)?.describe();
        Some(match &self.until {
            Some(until) => format!("{text} until {until}"),
            None => text,
        })
    }
}

/// Parses an optional number: empty is `None`; otherwise one to three ASCII
/// digits (no sign, no space, no other digit scripts).
fn parse_number(raw: &str) -> Result<Option<u32>, RecurError> {
    let text = raw.trim_matches(|c: char| c.is_ascii_whitespace());
    if text.is_empty() {
        return Ok(None);
    }
    if text.len() > 3 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(RecurError::Invalid);
    }
    Ok(text.parse().ok())
}

/// Parses the request fields of a rule, without the due date rule.
///
/// Strict: `recur` is a kind name or empty (ASCII whitespace is trimmed); the
/// numbers are ASCII digits only and in range; `weekday` is the text form of
/// [`Weekdays`]; `unit` is `day`, `week` or `month`; parameters that the kind does not use must be empty. All fields
/// empty means no rule (`Ok(None)`). Anything else is [`RecurError::Invalid`].
pub fn parse_fields(fields: &RecurFields<'_>) -> Result<Option<Rule>, RecurError> {
    let trim = |s: &str| s.trim_matches(|c: char| c.is_ascii_whitespace()).to_owned();
    let kind = trim(fields.recur);
    let unit = trim(fields.unit);
    let weekday = trim(fields.weekday);
    let numbers = (
        parse_number(fields.n)?,
        parse_number(fields.month)?,
        parse_number(fields.day)?,
    );
    let (n, month, day) = numbers;
    if kind.is_empty() {
        let none = n.is_none() && weekday.is_empty() && month.is_none() && day.is_none();
        return if none && unit.is_empty() && trim(fields.until).is_empty() {
            Ok(None)
        } else {
            Err(RecurError::Invalid)
        };
    }
    let unit = (!unit.is_empty()).then_some(unit);
    let weekday = (!weekday.is_empty()).then_some(weekday);
    Rule::build(&kind, n, unit.as_deref(), weekday.as_deref(), month, day)
        .map(Some)
        .ok_or(RecurError::Invalid)
}

/// Parses the last day of a rule: empty is `None` (forever), anything but a date of
/// the date rules is [`RecurError::Invalid`]. It may be before the due date: the
/// task then does not repeat any more.
pub fn parse_until(fields: &RecurFields<'_>) -> Result<Option<CalDate>, RecurError> {
    parse_date(fields.until).map_err(|_| RecurError::Invalid)
}

/// Parses the request fields and requires a due date for a rule: the check of
/// `create_task` and `update_task_dates`. Invalid fields win over a missing due
/// date ([`RecurError::NeedsDue`]).
pub fn parse_recurrence(
    fields: &RecurFields<'_>,
    due: Option<CalDate>,
) -> Result<Option<Rule>, RecurError> {
    let rule = parse_fields(fields)?;
    if rule.is_some() && due.is_none() {
        return Err(RecurError::NeedsDue);
    }
    Ok(rule)
}

impl Rule {
    /// Builds a rule from its parts: the kind name and exactly the parameters
    /// that kind uses, all in range; any other parameter must be `None`.
    pub fn build(
        kind: &str,
        n: Option<u32>,
        unit: Option<&str>,
        weekday: Option<&str>,
        month: Option<u32>,
        day: Option<u32>,
    ) -> Option<Self> {
        let in_range = |v: u32, lo: u32, hi: u32| (lo..=hi).contains(&v);
        match (kind, n, unit, weekday, month, day) {
            ("weekly", None, None, Some(weekday), None, None) => {
                Weekdays::parse(weekday).map(|weekdays| Self::Weekly { weekdays })
            }
            ("monthly_day", None, None, None, None, Some(day)) if in_range(day, 1, 31) => {
                Some(Self::MonthlyDay { day })
            }
            ("monthly_first", None, None, None, None, None) => Some(Self::MonthlyFirst),
            ("monthly_last", None, None, None, None, None) => Some(Self::MonthlyLast),
            ("yearly", None, None, None, Some(month), Some(day))
                if in_range(month, 1, 12) && in_range(day, 1, days_in_month(2000, month)) =>
            {
                Some(Self::Yearly { month, day })
            }
            ("interval", Some(n), Some(unit), None, None, None) if in_range(n, 1, N_MAX) => {
                Some(Self::Interval {
                    n,
                    unit: Unit::parse(unit)?,
                })
            }
            ("after_done", Some(n), Some(unit), None, None, None) if in_range(n, 1, N_MAX) => {
                Some(Self::AfterDone {
                    n,
                    unit: Unit::parse(unit)?,
                })
            }
            _ => None,
        }
    }

    /// The rule of a [`RecurSpec`], if the spec is valid.
    pub fn from_spec(spec: &RecurSpec) -> Option<Self> {
        Self::build(
            &spec.kind,
            spec.n,
            spec.unit.as_deref(),
            spec.weekday.as_deref(),
            spec.month,
            spec.day,
        )
    }

    /// The rule as a [`RecurSpec`] that repeats forever.
    pub fn to_spec(self) -> RecurSpec {
        let mut spec = RecurSpec {
            kind: self.kind_name().to_owned(),
            n: None,
            unit: None,
            weekday: None,
            month: None,
            day: None,
            until: None,
        };
        match self {
            Self::Weekly { weekdays } => spec.weekday = Some(weekdays.to_string()),
            Self::MonthlyDay { day } => spec.day = Some(day),
            Self::MonthlyFirst | Self::MonthlyLast => {}
            Self::Yearly { month, day } => {
                spec.month = Some(month);
                spec.day = Some(day);
            }
            Self::Interval { n, unit } | Self::AfterDone { n, unit } => {
                spec.n = Some(n);
                spec.unit = Some(unit.name().to_owned());
            }
        }
        spec
    }

    /// The kind name used in requests and in the database.
    pub fn kind_name(self) -> &'static str {
        match self {
            Self::Weekly { .. } => "weekly",
            Self::MonthlyDay { .. } => "monthly_day",
            Self::MonthlyFirst => "monthly_first",
            Self::MonthlyLast => "monthly_last",
            Self::Yearly { .. } => "yearly",
            Self::Interval { .. } => "interval",
            Self::AfterDone { .. } => "after_done",
        }
    }

    /// A short description built from the rule only ("Every Monday", "Monthly,
    /// last day", "3 days after completion"); no user text is involved.
    pub fn describe(self) -> String {
        let units = |n: u32, unit: Unit| match n {
            1 => format!("1 {}", unit.name()),
            n => format!("{n} {}s", unit.name()),
        };
        match self {
            Self::Weekly { weekdays } => weekdays.describe(),
            Self::MonthlyFirst | Self::MonthlyDay { day: 1 } => "Monthly, first day".to_owned(),
            Self::MonthlyLast | Self::MonthlyDay { day: 31 } => "Monthly, last day".to_owned(),
            Self::MonthlyDay { day } => format!("Monthly on day {day}"),
            Self::Yearly { month, day } => format!("Yearly on {month:02}-{day:02}"),
            Self::Interval { n: 1, unit } => format!("Every {}", unit.name()),
            Self::Interval { n, unit } => format!("Every {}", units(n, unit)),
            Self::AfterDone { n, unit } => format!("{} after completion", units(n, unit)),
        }
    }
}

/// The English name of an ISO weekday number (1 Monday to 7 Sunday); anything
/// else gives an empty text.
pub fn weekday_name(weekday: u32) -> &'static str {
    match weekday {
        1 => "Monday",
        2 => "Tuesday",
        3 => "Wednesday",
        4 => "Thursday",
        5 => "Friday",
        6 => "Saturday",
        7 => "Sunday",
        _ => "",
    }
}

/// Days since 1970-01-01 of a calendar day (proleptic Gregorian).
fn to_days(date: CalDate) -> i64 {
    let year = i64::from(date.year) - i64::from(date.month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_index = (i64::from(date.month) + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + i64::from(date.day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The calendar day `days` days after 1970-01-01, or `None` when the year does
/// not fit.
fn from_days(days: i64) -> Option<CalDate> {
    let z = days.checked_add(719_468)?;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    Some(CalDate {
        year: i32::try_from(year).ok()?,
        month: u32::try_from(month).ok()?,
        day: u32::try_from(day).ok()?,
    })
}

/// ISO weekday number of `date`, 1 (Monday) to 7 (Sunday).
pub fn weekday_of(date: CalDate) -> u32 {
    ((to_days(date) + 3).rem_euclid(7) + 1) as u32
}

/// `date` moved by `days` days (negative: back), or `None` when the year does
/// not fit. Also used for the offsets of templates (TK008, EV002).
pub fn add_days(date: CalDate, days: i64) -> Option<CalDate> {
    from_days(to_days(date).checked_add(days)?)
}

/// The number of days from `from` to `to` (negative when `to` is earlier).
pub fn days_between(from: CalDate, to: CalDate) -> i64 {
    to_days(to) - to_days(from)
}

/// `date` moved by `months` months; a day past the end of the target month
/// becomes its last day.
pub fn add_months(date: CalDate, months: i64) -> Option<CalDate> {
    let index = i64::from(date.year) * 12 + i64::from(date.month) - 1 + months;
    let year = i32::try_from(index.div_euclid(12)).ok()?;
    let month = index.rem_euclid(12) as u32 + 1;
    Some(CalDate {
        year,
        month,
        day: date.day.min(days_in_month(year, month)),
    })
}

/// `date` moved by `n` of `unit`.
fn add_units(date: CalDate, n: u32, unit: Unit) -> Option<CalDate> {
    match unit {
        Unit::Day => add_days(date, i64::from(n)),
        Unit::Week => add_days(date, i64::from(n) * 7),
        Unit::Month => add_months(date, i64::from(n)),
    }
}

/// The date this day of the month falls on in `year` and `month`, clamped to the
/// month's end.
fn clamped(year: i32, month: u32, day: u32) -> CalDate {
    CalDate {
        year,
        month,
        day: day.min(days_in_month(year, month)),
    }
}

/// The first occurrence of a rule strictly after `after`, by arithmetic jumps.
/// `AfterDone` has no fixed occurrences and gives `None` (see [`next_due`]).
/// `None` also when the date would not fit.
fn occurrence_after(rule: Rule, anchor: CalDate, after: CalDate) -> Option<CalDate> {
    match rule {
        Rule::Weekly { weekdays } => {
            let today = weekday_of(after);
            let ahead = (1..=7).find(|n| weekdays.contains((today - 1 + n) % 7 + 1))?;
            add_days(after, i64::from(ahead))
        }
        Rule::MonthlyDay { day } => month_occurrence(after, |y, m| clamped(y, m, day)),
        Rule::MonthlyFirst => month_occurrence(after, |y, m| clamped(y, m, 1)),
        Rule::MonthlyLast => month_occurrence(after, |y, m| clamped(y, m, 31)),
        Rule::Yearly { month, day } => {
            let in_year = |year: i32| clamped(year, month, day);
            let this_year = in_year(after.year);
            if this_year > after {
                Some(this_year)
            } else {
                Some(in_year(after.year.checked_add(1)?))
            }
        }
        Rule::Interval { n, unit } => interval_after(anchor, after, n, unit),
        Rule::AfterDone { .. } => None,
    }
}

/// The first date after `after` produced by `pick(year, month)`, looking at the
/// month of `after` and the next one.
fn month_occurrence(after: CalDate, pick: impl Fn(i32, u32) -> CalDate) -> Option<CalDate> {
    let this_month = pick(after.year, after.month);
    if this_month > after {
        return Some(this_month);
    }
    let next = add_months(
        CalDate {
            year: after.year,
            month: after.month,
            day: 1,
        },
        1,
    )?;
    Some(pick(next.year, next.month))
}

/// The first `anchor + k * n units` (k >= 1) strictly after `after`.
fn interval_after(anchor: CalDate, after: CalDate, n: u32, unit: Unit) -> Option<CalDate> {
    match unit {
        Unit::Day | Unit::Week => {
            let step = i64::from(n) * if unit == Unit::Week { 7 } else { 1 };
            let behind = to_days(after) - to_days(anchor);
            let k = (behind.div_euclid(step) + 1).max(1);
            add_days(anchor, k.checked_mul(step)?)
        }
        Unit::Month => {
            let step = i64::from(n);
            let behind = (i64::from(after.year) - i64::from(anchor.year)) * 12
                + i64::from(after.month)
                - i64::from(anchor.month);
            // The month of k = behind / n is never after `after`'s month, so at
            // most the following one is needed; the bound is only a safeguard.
            let first = behind.div_euclid(step).max(1);
            (first..first + 4)
                .map(|k| add_months(anchor, k.checked_mul(step)?))
                .find(|candidate| candidate.is_none_or(|c| c > after))
                .flatten()
        }
    }
}

/// The next due date of a recurring task that is checked on `today` while its
/// due date is `due` (`design/recurrence.md`, "Checking a recurring task").
///
/// The first occurrence strictly after both `due` and `today` (missed
/// occurrences are skipped); for `AfterDone` it is `today` plus the rule's
/// units. While that date falls inside one of the `pauses` the next occurrence
/// after the pause's end is taken (for `AfterDone` the day after the end). `None`
/// means the rule ends: the date would be after 2100-12-31 (or does not fit).
pub fn next_due(
    rule: Rule,
    anchor: CalDate,
    due: CalDate,
    today: CalDate,
    pauses: &[Pause],
) -> Option<CalDate> {
    let next = match rule {
        Rule::AfterDone { n, unit } => add_units(today, n, unit)?,
        _ => occurrence_after(rule, anchor, due.max(today))?,
    };
    skip_pauses(rule, anchor, next, pauses)
}

/// [`next_due`] for a rule with a last day: `None` also when the date would be after
/// `until`.
pub fn next_due_until(
    rule: Rule,
    until: Option<CalDate>,
    anchor: CalDate,
    due: CalDate,
    today: CalDate,
    pauses: &[Pause],
) -> Option<CalDate> {
    next_due(rule, anchor, due, today, pauses).filter(|next| until.is_none_or(|last| *next <= last))
}

/// The first date of the rule after a pause that ends on `end`: the next
/// occurrence after `end` (for `AfterDone` the day after it). `None`: no such
/// date.
pub fn after_pause(rule: Rule, anchor: CalDate, end: CalDate) -> Option<CalDate> {
    match rule {
        Rule::AfterDone { .. } => add_days(end, 1),
        _ => occurrence_after(rule, anchor, end),
    }
}

/// Moves `next` past every pause it falls inside ([`after_pause`] of each).
/// `None`: the result would be after 2100-12-31 or does not fit.
pub fn skip_pauses(
    rule: Rule,
    anchor: CalDate,
    mut next: CalDate,
    pauses: &[Pause],
) -> Option<CalDate> {
    // A pause is left behind for good once `next` is past its end, so one
    // round per pause is enough.
    for _ in 0..=pauses.len() {
        if next > DATE_MAX {
            return None;
        }
        match pauses.iter().find(|p| p.from <= next && next <= p.to) {
            Some(pause) => next = after_pause(rule, anchor, pause.to)?,
            None => break,
        }
    }
    (next <= DATE_MAX).then_some(next)
}

/// The due date of a repeating task after the events that pause it changed (EV003).
///
/// `due` is its due date now and `unpaused` the date it would have without pauses, when
/// a pause moved it here. Without `unpaused` the task only moves if it is due inside one
/// of the `pauses`: to its first date after it. With it the task goes back to `unpaused`,
/// or, when that day has passed, to its first date from `today` on; again skipping the
/// `pauses`, and never to a later date than `due` unless `due` is paused. `None`: there
/// is no date after the pause (2100-12-31).
pub fn settled_due(
    rule: Rule,
    anchor: CalDate,
    due: CalDate,
    unpaused: Option<CalDate>,
    today: CalDate,
    pauses: &[Pause],
) -> Option<CalDate> {
    let Some(unpaused) = unpaused else {
        return skip_pauses(rule, anchor, due, pauses);
    };
    let from = match rule {
        _ if unpaused >= today => Some(unpaused),
        Rule::AfterDone { .. } => Some(today),
        _ => add_days(today, -1).and_then(|day| occurrence_after(rule, anchor, day)),
    };
    let paused = pauses.iter().any(|p| p.from <= due && due <= p.to);
    match from.and_then(|from| skip_pauses(rule, anchor, from, pauses)) {
        Some(next) if next < due || paused => Some(next),
        None if paused => None,
        _ => Some(due),
    }
}

/// The start date that goes with a new due date: the same number of days before
/// it as before the old one, but not before 2000-01-01: a rule that counts from the
/// day of the check can move a task to an earlier date. `None` when there is no start
/// date or the result does not fit.
pub fn shifted_start(
    old_due: CalDate,
    old_start: Option<CalDate>,
    new_due: CalDate,
) -> Option<CalDate> {
    let distance = to_days(old_due) - to_days(old_start?);
    add_days(new_due, -distance).map(|start| start.max(DATE_MIN))
}
