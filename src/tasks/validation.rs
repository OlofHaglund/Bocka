//! Input rules for task titles, descriptions, dates and handles (TK001, TK005,
//! `design/task-model.md`). Pure functions, no database; compiled for the browser
//! too, because the page checks handles in the `view` parameter.

/// Longest accepted title, in characters (Unicode scalar values, AS-11).
pub const TITLE_MAX: usize = 200;

/// Why a title was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleError {
    /// Empty after trimming whitespace.
    Empty,
    /// More than [`TITLE_MAX`] characters.
    TooLong,
    /// Contains a control (Cc) or hidden ([`has_hidden_chars`]) character.
    BadChars,
}

/// Trims `raw` and checks it; returns the title to store.
///
/// Checks run in this order: trim (Unicode whitespace, inner whitespace is
/// kept), empty, longer than [`TITLE_MAX`] characters, control or hidden
/// characters. The title is otherwise stored byte for byte (markup is escaped
/// on output, not here).
pub fn validate_title(raw: &str) -> Result<String, TitleError> {
    let title = raw.trim_matches(char::is_whitespace);
    if title.is_empty() {
        return Err(TitleError::Empty);
    }
    if title.chars().count() > TITLE_MAX {
        return Err(TitleError::TooLong);
    }
    if title.chars().any(char::is_control) || has_hidden_chars(title) {
        return Err(TitleError::BadChars);
    }
    Ok(title.to_owned())
}

/// True when `text` has an invisible format character (Cf).
///
/// One exception: the zero-width joiner and non-joiner hold together emoji such as
/// 👩‍💻 and belong to the spelling of Persian and other languages. They are allowed
/// between two visible characters outside ASCII, so a word in plain Latin letters
/// still cannot hide one and look like another.
pub fn has_hidden_chars(text: &str) -> bool {
    let visible = |c: char| !c.is_ascii() && !c.is_whitespace() && !is_format_char(c);
    let mut previous = None;
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        let joins = matches!(c, '\u{200C}' | '\u{200D}')
            && previous.is_some_and(visible)
            && rest.peek().copied().is_some_and(visible);
        if is_format_char(c) && !joins {
            return true;
        }
        previous = Some(c);
    }
    false
}

/// True for Unicode general category Cf (format characters such as zero-width
/// and bidi controls). The standard library has no category lookup, so this is
/// the Cf list of Unicode 16 written out.
fn is_format_char(c: char) -> bool {
    matches!(u32::from(c),
        0x00AD
        | 0x0600..=0x0605
        | 0x061C
        | 0x06DD
        | 0x070F
        | 0x0890..=0x0891
        | 0x08E2
        | 0x180E
        | 0x200B..=0x200F
        | 0x202A..=0x202E
        | 0x2060..=0x2064
        | 0x2066..=0x206F
        | 0xFEFF
        | 0xFFF9..=0xFFFB
        | 0x110BD
        | 0x110CD
        | 0x13430..=0x1343F
        | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A
        | 0xE0001
        | 0xE0020..=0xE007F)
}

/// A calendar day without time or zone. Ordered by year, month, day, which is
/// chronological order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CalDate {
    /// Year (four digits in the input).
    pub year: i32,
    /// Month, 1 to 12.
    pub month: u32,
    /// Day of the month, 1 to the length of the month.
    pub day: u32,
}

impl std::fmt::Display for CalDate {
    /// Formats as `YYYY-MM-DD`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

/// Earliest accepted date, 2000-01-01.
pub const DATE_MIN: CalDate = CalDate {
    year: 2000,
    month: 1,
    day: 1,
};
/// Latest accepted date, 2100-12-31.
pub const DATE_MAX: CalDate = CalDate {
    year: 2100,
    month: 12,
    day: 31,
};

/// Why a date was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateError {
    /// Not exactly `YYYY-MM-DD` with ASCII digits, or not a real calendar day.
    Invalid,
    /// Outside [`DATE_MIN`] to [`DATE_MAX`].
    Range,
    /// The start date is after the due date.
    Order,
}

/// Number of days in `month` of `year` (Gregorian leap years).
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Parses one optional date field.
///
/// Trims ASCII whitespace; empty means no date (`Ok(None)`). Otherwise the text
/// must be exactly four, two and two ASCII digits separated by `-` and a real
/// calendar day ([`DateError::Invalid`]) inside [`DATE_MIN`]..=[`DATE_MAX`]
/// ([`DateError::Range`]). The text is never kept or echoed.
pub fn parse_date(raw: &str) -> Result<Option<CalDate>, DateError> {
    let text = raw.trim_matches(|c: char| c.is_ascii_whitespace());
    if text.is_empty() {
        return Ok(None);
    }
    let b = text.as_bytes();
    let shape_ok = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if !shape_ok {
        return Err(DateError::Invalid);
    }
    let number = |range: std::ops::Range<usize>| -> u32 {
        text[range]
            .bytes()
            .fold(0, |n, c| n * 10 + u32::from(c - b'0'))
    };
    let (year, month, day) = (number(0..4) as i32, number(5..7), number(8..10));
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return Err(DateError::Invalid);
    }
    let date = CalDate { year, month, day };
    if date < DATE_MIN || date > DATE_MAX {
        return Err(DateError::Range);
    }
    Ok(Some(date))
}

/// Validates the due date, then the start date, then their order.
///
/// The first failing rule is reported: an invalid due date wins over a bad start
/// date. A start date without a due date (or the reverse) is fine; a start date
/// equal to the due date is fine; a start date after it is [`DateError::Order`].
pub fn validate_dates(
    due: &str,
    start: &str,
) -> Result<(Option<CalDate>, Option<CalDate>), DateError> {
    let due = parse_date(due)?;
    let start = parse_date(start)?;
    if let (Some(due), Some(start)) = (due, start)
        && start > due
    {
        return Err(DateError::Order);
    }
    Ok((due, start))
}

/// Parses a task handle: a UUID in the form `8-4-4-4-12` hex digits (either
/// case, nothing else, no braces or whitespace). Returns it lowercased, or `None`
/// for anything malformed, so the caller can treat it like an unknown handle.
pub fn parse_handle(raw: &str) -> Option<String> {
    let b = raw.as_bytes();
    let ok = b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        });
    ok.then(|| raw.to_ascii_lowercase())
}

/// Longest accepted description, in characters (Unicode scalar values).
pub const DESCRIPTION_MAX: usize = 2000;

/// Why a description was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescriptionError {
    /// More than [`DESCRIPTION_MAX`] characters.
    TooLong,
    /// Contains a control character other than newline and tab, or a format
    /// character.
    BadChars,
}

/// Normalises and checks a description; `Ok(None)` means "no description".
///
/// Order: `\r\n` and `\r` become `\n`; trim Unicode whitespace (empty after that
/// is `None`, not an error); more than [`DESCRIPTION_MAX`] characters is
/// [`DescriptionError::TooLong`]; a control character other than `\n` and tab, or
/// any hidden character ([`has_hidden_chars`]), is [`DescriptionError::BadChars`]. The text is stored as
/// typed and only ever shown as text.
pub fn validate_description(raw: &str) -> Result<Option<String>, DescriptionError> {
    let normalised = raw.replace("\r\n", "\n").replace('\r', "\n");
    let text = normalised.trim_matches(char::is_whitespace);
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > DESCRIPTION_MAX {
        return Err(DescriptionError::TooLong);
    }
    let control = |c: char| c.is_control() && c != '\n' && c != '\t';
    if text.chars().any(control) || has_hidden_chars(text) {
        return Err(DescriptionError::BadChars);
    }
    Ok(Some(text.to_owned()))
}

/// A reminder time of day (`design/reminders.md`): whole hours and minutes in
/// steps of five, in the owner's time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemindAt {
    /// Hour, 0 to 23.
    pub hour: u32,
    /// Minute, a multiple of 5 from 0 to 55.
    pub minute: u32,
}

impl std::fmt::Display for RemindAt {
    /// `HH:MM`, 24-hour, always two digits each.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

/// Why a reminder time was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemindError {
    /// Not exactly `HH:MM` with ASCII digits, hour 0 to 23, minute a multiple of 5.
    Invalid,
    /// A reminder without a due date.
    NeedsDue,
}

/// Parses the `remind_at` field: empty means no reminder; otherwise exactly two
/// ASCII digits, `:`, two ASCII digits, hour 0 to 23 and minute a multiple of 5.
/// Nothing is trimmed or normalised (`7:05`, `12:03`, `12:00:00`, `24:00`,
/// full-width or Arabic-Indic digits are all [`RemindError::Invalid`]).
pub fn parse_remind_at(raw: &str) -> Result<Option<RemindAt>, RemindError> {
    if raw.is_empty() {
        return Ok(None);
    }
    let b = raw.as_bytes();
    if b.len() != 5 || b[2] != b':' {
        return Err(RemindError::Invalid);
    }
    let digits = |pair: &[u8]| {
        pair.iter()
            .all(u8::is_ascii_digit)
            .then(|| u32::from(pair[0] - b'0') * 10 + u32::from(pair[1] - b'0'))
    };
    let (Some(hour), Some(minute)) = (digits(&b[0..2]), digits(&b[3..5])) else {
        return Err(RemindError::Invalid);
    };
    if hour > 23 || minute > 59 || minute % 5 != 0 {
        return Err(RemindError::Invalid);
    }
    Ok(Some(RemindAt { hour, minute }))
}

/// Parses the reminder together with the already validated due date: a reminder
/// needs a due date ([`RemindError::NeedsDue`], checked after the text itself).
pub fn validate_remind(raw: &str, due: Option<CalDate>) -> Result<Option<RemindAt>, RemindError> {
    let remind = parse_remind_at(raw)?;
    if remind.is_some() && due.is_none() {
        return Err(RemindError::NeedsDue);
    }
    Ok(remind)
}
