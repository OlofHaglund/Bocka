//! Tests of the tasks, tags, views and events without SQL (APP010, `design/storage.md`
//! "The book").
//!
//! The most important ones compare the [`Book`] with the modules with SQL it will replace:
//! random data ([`world`]) is put in a test database, [`mirror`] copies it to a storage
//! without SQL, and both must answer the same. By subject: [`lists`] (the home page's lists
//! and the other reads), [`operations`] (random changes on both, and the limits of new
//! records; [`pair`] runs a change on both), [`undoing`] (checking, timers, deleting and
//! their undo at the limits), [`planning`] (views, events, templates, and renaming and deleting
//! tags at the limits; [`forms`] has their request values), [`reminders`] (also notifications and
//! the owner's time zone), [`backup`] (the backup file and its restore), [`zones`] (time zones), [`stored`] (the text of the records) and [`saving`] (what is
//! saved and when).

mod backup;
mod forms;
mod lists;
mod operations;
mod pair;
mod planning;
mod reminders;
mod saving;
mod stored;
mod undoing;
mod world;
mod zones;

use sqlx::PgPool;

use super::{
    Book, Moment,
    records::{
        EVENT_TEMPLATES, EVENTS, NOTIFICATIONS, SETTINGS, TAGS, TASK_TEMPLATES, TASKS, VIEWS,
    },
    zone::Zone,
};
use crate::{clock::SECOND, storage::memory::Memory};

/// 2026-11-08 12:00:00 UTC, a Sunday, in seconds.
const NOW: i64 = 1_794_139_200;

/// Reads each table of the test database as the JSON of the records in the book: the
/// handle and the record. How a task of an action looked at first has another form with SQL and
/// is left empty: what counts is its effect. Deleted tasks are left out for the same reason.
const RECORDS: [(&str, &str); 8] = [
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
                                     WHERE p.task_id = t.id), '{}'),
                'actions', COALESCE((SELECT json_agg(json_build_object('kind', a.kind,
                            'text', a.text, 'days', a.days) ORDER BY a.position)
                      FROM task_actions a
                     WHERE a.task_id = t.id AND a.trigger = 'completed'), '[]'),
                'timer_actions', COALESCE((SELECT json_agg(json_build_object('kind', a.kind,
                            'text', a.text, 'days', a.days) ORDER BY a.position)
                      FROM task_actions a
                     WHERE a.task_id = t.id AND a.trigger = 'timer_ended'), '[]'),
                'timer', (SELECT json_build_object('minutes', r.minutes,
                        'ends_at', (extract(epoch FROM r.ends_at) * 1000000)::bigint,
                        'ended_at', (extract(epoch FROM r.ended_at) * 1000000)::bigint,
                        'failed', r.failed)
                      FROM task_timers r WHERE r.task_id = t.id),
                'original_title', (SELECT s.original FROM task_titles s WHERE s.task_id = t.id),
                'title_change', (SELECT json_build_object('before', s.before_title,
                        'original_before', s.before_original, 'after', s.after_title,
                        'undone_with', c.public_id)
                      FROM task_titles s JOIN tasks c ON c.id = s.checked_with
                     WHERE s.task_id = t.id),
                'created_by', (SELECT json_build_object('undone_with', c.public_id,
                        'as_created', json_build_object())
                      FROM action_created_tasks a JOIN tasks c ON c.id = a.checked_task_id
                     WHERE a.task_id = t.id))::text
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
    (
        TASK_TEMPLATES.name(),
        "SELECT t.public_id::text, json_build_object('text', t.text,
                'description', t.description, 'due', t.due_offset, 'start', t.start_offset,
                'remind_at', to_char(t.remind_at, 'HH24:MI'),
                'rule', (SELECT json_build_object('kind', r.kind, 'n', r.n, 'unit', r.unit,
                            'weekday', r.weekday, 'month', r.month, 'day', r.day)
                      FROM task_template_recurrence r WHERE r.template_id = t.id),
                'subtasks', COALESCE((SELECT json_agg(s.text ORDER BY s.position)
                      FROM task_template_subtasks s WHERE s.template_id = t.id), '[]'),
                'created_at', (extract(epoch FROM t.created_at) * 1000000)::bigint)::text
           FROM task_templates t",
    ),
    (
        EVENT_TEMPLATES.name(),
        "SELECT e.public_id::text, json_build_object('name', e.name, 'length', e.length_days,
                'tags', COALESCE((SELECT json_agg(g.public_id ORDER BY g.public_id)
                                    FROM event_template_tags l JOIN tags g ON g.id = l.tag_id
                                   WHERE l.template_id = e.id), '[]'),
                'paused', COALESCE((SELECT json_agg(t.public_id ORDER BY t.public_id)
                                      FROM event_template_pauses l JOIN tasks t ON t.id = l.task_id
                                     WHERE l.template_id = e.id), '[]'),
                'lines', COALESCE((SELECT json_agg(json_build_object('text', l.text,
                            'days_before', l.days_before, 'phase', l.phase, 'subtask', l.subtask)
                            ORDER BY l.position)
                      FROM event_template_tasks l WHERE l.template_id = e.id), '[]'),
                'created_at', (extract(epoch FROM e.created_at) * 1000000)::bigint)::text
           FROM event_templates e",
    ),
    (
        NOTIFICATIONS.name(),
        "SELECT t.public_id::text, json_build_object('title', n.title, 'body', n.body,
                'created_at', (extract(epoch FROM n.created_at) * 1000000)::bigint)::text
           FROM action_notifications n JOIN tasks t ON t.id = n.task_id",
    ),
    (
        SETTINGS.name(),
        "SELECT 'settings', json_build_object('time_zone', time_zone,
                'keep_completed', keep_completed = 'never',
                'cleanup_after', (extract(epoch FROM cleanup_after) * 1000000)::bigint)::text
           FROM instance",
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
