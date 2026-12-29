//! Tests of the tasks, tags, views and events without SQL (APP010, `design/storage.md`
//! "The book").
//!
//! The most important ones compare the [`Book`] with the modules with SQL it will replace:
//! random data ([`world`]) is put in a test database, [`mirror`] copies it to a storage
//! without SQL, and both must answer the same. By subject: [`lists`] (the home page's lists
//! and the other reads), [`operations`] (random changes on both, and every limit),
//! [`zones`] (time zones), [`stored`] (the text of the records) and [`saving`] (what is
//! saved and when).

mod lists;
mod operations;
mod saving;
mod stored;
mod world;
mod zones;

use sqlx::PgPool;

use super::{
    Book, Moment,
    records::{EVENTS, TAGS, TASKS, VIEWS},
    zone::Zone,
};
use crate::{clock::SECOND, storage::memory::Memory};

/// 2026-11-08 12:00:00 UTC, a Sunday, in seconds.
const NOW: i64 = 1_794_139_200;

/// Reads each table of the test database as the JSON of the records in the book: the
/// handle and the record.
const RECORDS: [(&str, &str); 4] = [
    (
        TASKS.name(),
        "SELECT t.public_id::text, json_build_object(
                'title', t.title, 'description', t.description,
                'due', t.due_date, 'start', t.start_date,
                'remind_at', to_char(t.remind_at, 'HH24:MI'), 'reminded_for', t.reminded_for,
                'created_at', (extract(epoch FROM t.created_at) * 1000000)::bigint,
                'completed_at', (extract(epoch FROM t.completed_at) * 1000000)::bigint,
                'last_completed_at',
                    (extract(epoch FROM t.last_completed_at) * 1000000)::bigint,
                'parent', (SELECT p.public_id FROM tasks p WHERE p.id = t.parent_id),
                'tags', COALESCE((SELECT json_agg(g.public_id ORDER BY g.public_id)
                                    FROM task_tags l JOIN tags g ON g.id = l.tag_id
                                   WHERE l.task_id = t.id), '[]'),
                'repeat', (SELECT json_build_object(
                        'rule', json_build_object('kind', r.kind, 'n', r.n, 'unit', r.unit,
                            'weekday', r.weekday, 'month', r.month, 'day', r.day),
                        'until', r.until, 'anchor', r.anchor, 'active', r.active,
                        'previous_due', r.prev_due_date, 'previous_start', r.prev_start_date,
                        'unpaused_due', r.unpaused_due_date, 'moved_due', r.moved_due_date)
                      FROM task_recurrence r WHERE r.task_id = t.id),
                'phases', COALESCE((SELECT json_object_agg(e.public_id, p.phase)
                                      FROM event_task_phases p JOIN events e ON e.id = p.event_id
                                     WHERE p.task_id = t.id), '{}'))::text
           FROM tasks t",
    ),
    (
        TAGS.name(),
        "SELECT public_id::text, json_build_object('name', name,
                'created_at', (extract(epoch FROM created_at) * 1000000)::bigint,
                'pinned_at', (extract(epoch FROM pinned_at) * 1000000)::bigint)::text
           FROM tags",
    ),
    (
        VIEWS.name(),
        "SELECT v.public_id::text, json_build_object('name', v.name, 'mode', v.match_mode,
                'start', json_build_object('from', v.start_from, 'to', v.start_to),
                'due', json_build_object('from', v.due_from, 'to', v.due_to),
                'window', CASE WHEN v.window_basis IS NOT NULL
                               THEN json_build_array(v.window_basis, v.window_days) END,
                'tags', COALESCE((SELECT json_agg(g.public_id ORDER BY g.public_id)
                                    FROM view_tags l JOIN tags g ON g.id = l.tag_id
                                   WHERE l.view_id = v.id), '[]'),
                'created_at', (extract(epoch FROM v.created_at) * 1000000)::bigint,
                'pinned_at', (extract(epoch FROM v.pinned_at) * 1000000)::bigint)::text
           FROM views v",
    ),
    (
        EVENTS.name(),
        "SELECT e.public_id::text, json_build_object('name', e.name,
                'start', e.start_date, 'end', e.end_date,
                'tags', COALESCE((SELECT json_agg(g.public_id ORDER BY g.public_id)
                                    FROM event_tags l JOIN tags g ON g.id = l.tag_id
                                   WHERE l.event_id = e.id), '[]'),
                'paused', COALESCE((SELECT json_agg(t.public_id ORDER BY t.public_id)
                                      FROM event_pauses l JOIN tasks t ON t.id = l.task_id
                                     WHERE l.event_id = e.id), '[]'),
                'created_at', (extract(epoch FROM e.created_at) * 1000000)::bigint,
                'pinned_at', (extract(epoch FROM e.pinned_at) * 1000000)::bigint)::text
           FROM events e",
    ),
];

/// Copies the test database to a storage without SQL: the same handles, times and fields.
async fn mirror(pool: &PgPool) -> Memory {
    let mut memory = Memory::default();
    for (table, sql) in RECORDS {
        let rows: Vec<(String, String)> = sqlx::query_as(sql).fetch_all(pool).await.unwrap();
        for (id, text) in rows {
            memory.load(table, id, text);
        }
    }
    memory
}

/// The book with the data of the test database.
async fn book_of(pool: &PgPool) -> Book {
    Book::load(&mirror(pool).await).unwrap()
}

/// The moment `now` (seconds) in a zone.
fn moment(now: i64, zone: &Zone) -> Moment<'_> {
    Moment {
        at: now * SECOND,
        calendar: zone,
    }
}
