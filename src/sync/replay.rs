//! Making a waiting change again: on the server for the first time, and on the device after
//! its copy got the server's records (`design/sync.md`).

use super::{Waiting, op::Op};
use crate::tasks::{
    book::{Book, Moment, with_seed},
    error::TaskError,
};

/// Handles that a device gave to its tags, each with the one the tag has here.
pub type Aliases = Vec<(String, String)>;

/// The call of `waiting`, with the handles that its records have here. `None` if this version
/// can't read it.
pub fn read(waiting: &Waiting, aliases: &Aliases) -> Option<Op> {
    serde_json::from_str(&with_aliases(&waiting.op, aliases)).ok()
}

/// `op` with every handle replaced that has another one here. Handles are random, so they
/// don't appear in it by accident.
pub fn with_aliases(op: &str, aliases: &Aliases) -> String {
    aliases
        .iter()
        .fold(op.to_owned(), |op, (theirs, ours)| op.replace(theirs, ours))
}

/// Makes the change `op` of `waiting`. New records get the handles they have on the device; a
/// tag that exists under another one is added to `aliases`. After an error the book must be
/// thrown away.
pub fn run(
    book: &mut Book,
    waiting: &Waiting,
    op: Op,
    aliases: &mut Aliases,
    now: Moment<'_>,
) -> Result<(), TaskError> {
    book.is_merging = true;
    book.tag_aliases.clear();
    let (result, _) = with_seed(&waiting.seed, || op.run(book, now));
    result?;
    let known = std::mem::take(&mut book.tag_aliases);
    aliases.extend(
        known
            .into_iter()
            .filter(|(theirs, ours)| theirs != ours && waiting.made.contains(theirs)),
    );
    Ok(())
}
