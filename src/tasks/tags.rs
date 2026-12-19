//! Tag syntax (TA001, `design/tags.md`): finding `#word` tokens in a title,
//! what is left of the title, tag names, and the token under the caret for
//! autocomplete. Pure functions, no database; compiled for the browser too.

use super::validation::{TitleError, validate_title};

/// Longest segment of a tag name (the whole name of a main tag), in characters.
pub const TAG_MAX: usize = 30;
/// Longest whole tag name, sub tags included (TA003), in characters.
pub const TAG_NAME_MAX: usize = 60;
/// Most segments of a tag name: a main tag and two levels of sub tags (TA003).
pub const TAG_DEPTH: usize = 3;
/// The separator between the segments of a sub tag's name (TA003).
pub const TAG_SEPARATOR: char = '/';
/// Most distinct tags in one title and on one task.
pub const TAGS_PER_TASK: usize = 10;

/// Everything that can go wrong with a tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagError {
    /// A segment of more than [`TAG_MAX`] characters or a name of more than
    /// [`TAG_NAME_MAX`].
    Long,
    /// A name of more than [`TAG_DEPTH`] segments (TA003).
    Depth,
    /// A name that is empty or has a character that is not allowed.
    Name,
    /// More than [`TAGS_PER_TASK`] distinct tags.
    Count,
    /// The instance already has the maximum number of tags.
    Limit,
    /// Too many new tags in the last minute.
    Rate,
    /// A tag handle that is malformed or unknown.
    Gone,
    /// Another tag has the new name already (TA004).
    Taken,
    /// The new name makes the text of a template too long (TA004).
    Template,
    /// Deleting the tag would delete something that was not confirmed (TA004).
    Confirm,
}

impl TagError {
    /// The error code shown through `tasks::messages`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Long => "tag_long",
            Self::Depth => "tag_depth",
            Self::Name => "tag_name",
            Self::Count => "tag_count",
            Self::Limit => "tag_limit",
            Self::Rate => "tag_rate",
            Self::Gone => "tag_gone",
            Self::Taken => "tag_taken",
            Self::Template => "tag_template",
            Self::Confirm => "tag_confirm",
        }
    }
}

/// Why a title with tags was rejected: a title rule or a tag rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleInputError {
    /// The title (as typed, or what is left of it) broke a title rule.
    Title(TitleError),
    /// A tag token broke a tag rule.
    Tag(TagError),
}

/// A title split into its text and its tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTitle {
    /// What is left of the title, trimmed and validated.
    pub title: String,
    /// The distinct tags in order of first appearance, in the first spelling.
    pub tags: Vec<String>,
}

/// True for a character allowed in a tag name: a Unicode letter or digit, `_` or `-`.
pub fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// The key a tag is found by: the lowercase of its name (`str::to_lowercase`).
pub fn name_key(name: &str) -> String {
    name.to_lowercase()
}

/// True when `name` has the shape of a tag name: one or more non-empty segments
/// of allowed characters ([`is_tag_char`]) joined by single ASCII `/` (TA003). A
/// leading, trailing or doubled `/` and any other character fail. Says nothing
/// about lengths or depth ([`check_limits`]).
fn is_tag_shape(name: &str) -> bool {
    name.split(TAG_SEPARATOR)
        .all(|segment| !segment.is_empty() && segment.chars().all(is_tag_char))
}

/// The length and depth rules for a name of the right shape ([`is_tag_shape`]):
/// more than [`TAG_DEPTH`] segments is [`TagError::Depth`]; a segment over
/// [`TAG_MAX`] characters or a name over [`TAG_NAME_MAX`] is [`TagError::Long`].
fn check_limits(name: &str) -> Result<(), TagError> {
    if name.chars().take(TAG_NAME_MAX + 1).count() > TAG_NAME_MAX {
        return Err(TagError::Long);
    }
    if name.split(TAG_SEPARATOR).count() > TAG_DEPTH {
        return Err(TagError::Depth);
    }
    if name
        .split(TAG_SEPARATOR)
        .any(|segment| segment.chars().take(TAG_MAX + 1).count() > TAG_MAX)
    {
        return Err(TagError::Long);
    }
    Ok(())
}

/// The name of the parent of a sub tag (`a/b/c` gives `a/b`), `None` for a main
/// tag (TA003).
pub fn parent_name(name: &str) -> Option<&str> {
    name.rfind(TAG_SEPARATOR).map(|at| &name[..at])
}

/// The names of the ancestors of a tag, nearest the main tag first: `a/b/c`
/// gives `["a", "a/b"]`, a main tag none (TA003).
pub fn ancestor_names(name: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut current = name;
    while let Some(parent) = parent_name(current) {
        out.push(parent);
        current = parent;
    }
    out.reverse();
    out
}

/// Checks a tag name given without `#` (the "+" list of the detail view, and
/// restore).
///
/// Trims Unicode whitespace. A name over [`TAG_NAME_MAX`] characters is
/// [`TagError::Long`] (checked first); empty, a character that is not allowed,
/// or a misplaced `/` is [`TagError::Name`]; then more than [`TAG_DEPTH`]
/// segments is [`TagError::Depth`] and a segment over [`TAG_MAX`] is
/// [`TagError::Long`]. Returns the name as typed.
pub fn validate_tag_name(raw: &str) -> Result<String, TagError> {
    let name = raw.trim_matches(char::is_whitespace);
    if name.chars().take(TAG_NAME_MAX + 1).count() > TAG_NAME_MAX {
        return Err(TagError::Long);
    }
    if !is_tag_shape(name) {
        return Err(TagError::Name);
    }
    check_limits(name)?;
    Ok(name.to_owned())
}

/// True when `text` may be the start of a tag name being typed (autocomplete
/// and search prefixes): at most [`TAG_NAME_MAX`] characters, each an allowed
/// character or `/`, at most [`TAG_DEPTH`] segments of at most [`TAG_MAX`]
/// characters each (TA003). An empty segment is allowed (`a/` while typing).
pub fn is_tag_prefix(text: &str) -> bool {
    text.chars().take(TAG_NAME_MAX + 1).count() <= TAG_NAME_MAX
        && text.chars().all(|c| is_tag_char(c) || c == TAG_SEPARATOR)
        && text.split(TAG_SEPARATOR).count() <= TAG_DEPTH
        && text
            .split(TAG_SEPARATOR)
            .all(|segment| segment.chars().count() <= TAG_MAX)
}

/// One run of the title: whitespace, or a word (no whitespace).
struct Piece<'a> {
    /// The text of the run.
    text: &'a str,
    /// True for a whitespace run.
    space: bool,
}

/// Splits `text` into alternating whitespace and word runs.
fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut current: Option<bool> = None;
    for (i, c) in text.char_indices() {
        let space = c.is_whitespace();
        if current.is_some_and(|prev| prev != space) {
            out.push(Piece {
                text: &text[start..i],
                space: !space,
            });
            start = i;
        }
        current = Some(space);
    }
    if let Some(space) = current {
        out.push(Piece {
            text: &text[start..],
            space,
        });
    }
    out
}

/// The tag name if `word` is a tag token: `#` plus a name of the tag shape
/// (segments of allowed characters joined by single `/`, TA003). `Err(Long)` or
/// `Err(Depth)` for a token of the right shape that breaks the length or depth
/// rules. `Ok(None)` for anything else (plain text).
fn token_name(word: &str) -> Result<Option<&str>, TagError> {
    let Some(name) = word.strip_prefix('#') else {
        return Ok(None);
    };
    if !is_tag_shape(name) {
        return Ok(None);
    }
    check_limits(name)?;
    Ok(Some(name))
}

/// Splits the raw title the user typed into title and tags, in the order of
/// `design/tags.md`: the raw title is trimmed and checked for length and
/// characters (`title_empty`, `title_long`, `title_chars`); tag tokens are found
/// (`tag_long`, then `tag_count` for more than 10 distinct tags, ignoring case);
/// the tokens are removed with the whitespace before them (the whitespace after
/// them for a token at the start); what is left must pass the title rules again
/// (a title of only tags is `title_empty`).
pub fn parse_title(raw: &str) -> Result<ParsedTitle, TitleInputError> {
    let typed = validate_title(raw).map_err(TitleInputError::Title)?;
    let runs = pieces(&typed);
    let mut tokens: Vec<(usize, &str)> = Vec::new();
    for (i, run) in runs.iter().enumerate() {
        if !run.space
            && let Some(name) = token_name(run.text).map_err(TitleInputError::Tag)?
        {
            tokens.push((i, name));
        }
    }
    let mut tags: Vec<String> = Vec::new();
    for (_, name) in &tokens {
        if !tags.iter().any(|t| name_key(t) == name_key(name)) {
            tags.push((*name).to_owned());
        }
    }
    if tags.len() > TAGS_PER_TASK {
        return Err(TitleInputError::Tag(TagError::Count));
    }
    let mut removed = vec![false; runs.len()];
    for (i, _) in &tokens {
        removed[*i] = true;
        if *i > 0 {
            removed[*i - 1] = true;
        } else if runs.len() > 1 {
            removed[1] = true;
        }
    }
    let rest: String = runs
        .iter()
        .zip(&removed)
        .filter(|(_, gone)| !**gone)
        .map(|(run, _)| run.text)
        .collect();
    let title = validate_title(&rest).map_err(TitleInputError::Title)?;
    Ok(ParsedTitle { title, tags })
}

/// Changes the tag words of the tag with the key `old_key`, and of its sub tags, in
/// `text` to `new_name` (TA004): `#work` and `#work/mail` become `#job` and
/// `#job/mail`. Everything else stays as it is. `None` when no word matches. The
/// result is not checked against the length rules.
pub fn rename_in_text(text: &str, old_key: &str, new_name: &str) -> Option<String> {
    let depth = old_key.split(TAG_SEPARATOR).count();
    let mut changed = false;
    let words: Vec<String> = pieces(text)
        .iter()
        .map(|piece| {
            let segments: Vec<&str> = match piece.text.strip_prefix('#') {
                Some(name) if is_tag_shape(name) => name.split(TAG_SEPARATOR).collect(),
                _ => return piece.text.to_owned(),
            };
            if segments.len() < depth || name_key(&segments[..depth].join("/")) != old_key {
                return piece.text.to_owned();
            }
            changed = true;
            let mut name = vec![new_name];
            name.extend(&segments[depth..]);
            format!("#{}", name.join("/"))
        })
        .collect();
    changed.then(|| words.concat())
}

/// A tag token being typed: where it is in the text and what follows the `#`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveToken {
    /// Start of the `#`, in UTF-16 code units (what a browser's caret uses).
    pub start: usize,
    /// End of the token (the caret), in UTF-16 code units.
    pub end: usize,
    /// The characters after the `#` (0 to [`TAG_NAME_MAX`], allowed characters
    /// and `/`).
    pub prefix: String,
}

/// The tag-token prefix under the caret, for autocomplete: a `#` at the start or
/// after whitespace, then 0 to [`TAG_NAME_MAX`] allowed characters or `/` up to the caret,
/// with whitespace or the end of the text right after the caret. `caret` is a
/// UTF-16 offset, as a browser reports it.
pub fn active_token(text: &str, caret: usize) -> Option<ActiveToken> {
    let mut offset = 0;
    let mut before = Vec::new();
    let mut after = text;
    for c in text.chars() {
        if offset >= caret {
            break;
        }
        offset += c.len_utf16();
        before.push((offset - c.len_utf16(), c));
        after = &after[c.len_utf8()..];
    }
    if offset != caret || after.chars().next().is_some_and(|c| !c.is_whitespace()) {
        return None;
    }
    let word_start = before
        .iter()
        .rposition(|(_, c)| c.is_whitespace())
        .map_or(0, |i| i + 1);
    let word = &before[word_start..];
    let (hash_at, hash) = *word.first()?;
    if hash != '#' {
        return None;
    }
    let prefix: String = word[1..].iter().map(|(_, c)| *c).collect();
    if !is_tag_prefix(&prefix) {
        return None;
    }
    Some(ActiveToken {
        start: hash_at,
        end: caret,
        prefix,
    })
}

/// Replaces `token` in `text` by `#` + `name` + a space (no second space when
/// whitespace already follows). Returns the new text and the caret position
/// (UTF-16) after the inserted space.
pub fn complete_token(text: &str, token: &ActiveToken, name: &str) -> (String, usize) {
    let mut head = String::new();
    let mut tail = String::new();
    let mut offset = 0;
    for c in text.chars() {
        if offset < token.start {
            head.push(c);
        } else if offset >= token.end {
            tail.push(c);
        }
        offset += c.len_utf16();
    }
    let space_follows = tail.chars().next().is_some_and(char::is_whitespace);
    let insert = format!("#{name} ");
    let caret = head.encode_utf16().count() + insert.encode_utf16().count();
    if space_follows {
        tail.remove(0);
    }
    (format!("{head}{insert}{tail}"), caret)
}
