//! The order the owner gives the tasks (TK017, `design/task-model.md` "Order").
//!
//! A task has one place, on the scale of the times of creation, for all lists. So a task that
//! was never moved needs no place of its own, and a new one is the newest.

use std::cmp::Reverse;

use super::{
    super::{error::TaskError, validation::parse_handle},
    Book,
};
use crate::clock::SECOND;

/// The distance a task gets from the next one where there is no room between two.
const STEP: i64 = SECOND / 1000;

/// The places after a move.
#[derive(Debug, PartialEq, Eq)]
struct Moved {
    /// The place of the moved task.
    place: i64,
    /// The new places of the tasks right after it, which had to make room.
    shifted: Vec<i64>,
}

/// The place between `before` and the first of `after`, the ascending places on both sides.
/// Without anything after it, the place is `now` or later.
fn place_between(before: Option<i64>, after: &[i64], now: i64) -> Moved {
    let alone = |place| Moved {
        place,
        shifted: Vec::new(),
    };
    match (before, after.first()) {
        (None, None) => alone(now),
        (Some(before), None) => alone(now.max(before + 1)),
        // Never before 1970, which a backup refuses.
        (None, Some(next)) if *next >= 2 => alone((next - SECOND).max(next / 2)),
        (Some(before), Some(next)) if next - before >= 2 => alone(before + (next - before) / 2),
        (before, Some(_)) => {
            let place = before.map_or(0, |before| before + STEP);
            let mut last = place;
            let crowded = after.iter().take_while(|&&next| {
                let is_crowded = next <= last;
                last += STEP;
                is_crowded
            });
            let shifted = (1..).zip(crowded).map(|(n, _)| place + n * STEP).collect();
            Moved { place, shifted }
        }
    }
}

impl Book {
    /// Moves `task` right next to `other`: to the side of the newer tasks, or of the older
    /// ones. Nothing happens when both are the same task.
    pub fn move_task(
        &mut self,
        task: &str,
        other: &str,
        newer: bool,
        now: i64,
    ) -> Result<(), TaskError> {
        let id = self.find_task(task)?;
        let other = match self.find_task(other) {
            // Deleted on another device meanwhile: the place is gone, which is no loss.
            Err(TaskError::Gone) if self.is_merging && parse_handle(other).is_some() => {
                return Ok(());
            }
            found => found?,
        };
        if id == other {
            return Ok(());
        }
        let tasks = self.tasks.iter().filter(|(other, _)| *other != id);
        // Tasks of the same moment as the lists show them: the lowest handle is the newest.
        let mut places: Vec<(i64, Reverse<String>)> = tasks
            .map(|(id, task)| (task.order(), Reverse(id.to_owned())))
            .collect();
        places.sort();
        let at = places.iter().position(|(_, id)| id.0 == other);
        let at = at.ok_or(TaskError::Gone)? + usize::from(newer);
        let before = at.checked_sub(1).map(|before| places[before].0);
        let after: Vec<i64> = places[at..].iter().map(|(place, _)| *place).collect();
        let moved = place_between(before, &after, now);
        for ((_, Reverse(id)), place) in places[at..].iter().zip(&moved.shifted) {
            if let Some(task) = self.tasks.get_mut(id) {
                task.position = Some(*place);
            }
        }
        if let Some(task) = self.tasks.get_mut(&id) {
            task.position = Some(moved.place);
        }
        leptos::logging::log!("task moved: shifted={}", moved.shifted.len());
        Ok(())
    }
}
