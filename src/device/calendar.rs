//! The days of the owner, from the browser: it knows the time zone of the device and its
//! rules, so the app needn't download them.

use wasm_bindgen::prelude::wasm_bindgen;

use crate::tasks::{
    book::Calendar,
    validation::{CalDate, RemindAt},
};

/// Microseconds in a millisecond, the unit of JavaScript.
const MILLI: i64 = 1000;

#[wasm_bindgen(inline_js = r#"
export function local_day(ms) {
  const d = new Date(ms);
  return [d.getFullYear(), d.getMonth() + 1, d.getDate()];
}
// A time that the clocks skip is moved on by JavaScript. Of one that comes twice it gives
// the first; the second is up to two hours later.
export function local_moment(year, month, day, hour, minute) {
  const d = new Date(2000, 0, 1, hour, minute);
  d.setFullYear(year, month - 1, day);
  d.setHours(hour, minute, 0, 0);
  const first = d.getTime();
  for (const minutes of [120, 60, 30]) {
    const later = new Date(first + minutes * 60000);
    if (later.getHours() === d.getHours() && later.getMinutes() === d.getMinutes()
        && later.getDate() === d.getDate()) return later.getTime();
  }
  return first;
}
export function zone() {
  try { return Intl.DateTimeFormat().resolvedOptions().timeZone || ''; } catch (e) { return ''; }
}
"#)]
extern "C" {
    /// The name of the time zone; empty when the browser doesn't tell.
    pub fn zone() -> String;
    fn local_day(ms: f64) -> Vec<i32>;
    fn local_moment(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> f64;
}

/// The calendar of the browser.
pub struct Browser;

impl Calendar for Browser {
    fn day(&self, at: i64) -> CalDate {
        let parts = local_day(at.div_euclid(MILLI) as f64);
        let part = |n: usize| parts.get(n).copied().unwrap_or(1);
        CalDate {
            year: part(0),
            month: part(1).unsigned_abs(),
            day: part(2).unsigned_abs(),
        }
    }

    fn moment(&self, day: CalDate, time: RemindAt) -> i64 {
        local_moment(day.year, day.month, day.day, time.hour, time.minute) as i64 * MILLI
    }
}
