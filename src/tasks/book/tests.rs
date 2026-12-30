//! Tests of the book itself (APP010, `design/storage.md` "The book"); the rules of each story
//! are tested in `src/tasks/tests/`.
//!
//! By subject: [`lists`] (the home page's lists), [`operations`] (long random sequences of
//! changes, and the limits of new records; [`pair`] makes the changes and checks what is
//! saved), [`undoing`] (checking, timers, deleting and their undo at the limits),
//! [`planning`] (views, events, templates, and renaming and deleting tags at the limits;
//! [`forms`] has their request values), [`reminders`] (also notifications and the owner's time
//! zone), [`backup`] (the backup file and its restore), [`zones`] (time zones), [`stored`]
//! (the text of the records), [`saving`] (what is saved and when) and [`syncing`] (long random
//! sequences on several devices that sync). [`world`] makes random data.

mod backup;
mod forms;
mod lists;
mod operations;
mod pair;
mod planning;
mod reminders;
mod saving;
mod stored;
mod syncing;
mod undoing;
mod world;
mod zones;

use super::{Moment, zone::Zone};
use crate::clock::SECOND;

/// 2026-11-08 12:00:00 UTC, a Sunday, in seconds.
const NOW: i64 = 1_794_139_200;

/// The moment `now` (seconds) in a zone.
fn moment(now: i64, zone: &Zone) -> Moment<'_> {
    Moment {
        at: now * SECOND,
        calendar: zone,
    }
}
