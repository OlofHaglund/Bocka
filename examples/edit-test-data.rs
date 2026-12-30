//! Changes the data file of a running test app in ways the app itself can't, so
//! `scripts/browser-test.py` has to wait for nothing. Not part of the released program: only
//! `cargo build --example edit-test-data --features ssr` builds it. **Never use it on real
//! data.**
//!
//! Usage: `edit-test-data FILE COMMAND`, where COMMAND is one of
//!
//! - `age`: makes tasks, tags, views and events an hour older, outside the limits per minute.
//! - `end-timers SECONDS`: lets every running timer end in this many seconds.
//! - `refuse-timers`: marks the ended timers as if their actions had met the limit of tasks.

#[cfg(feature = "ssr")]
#[tokio::main(flavor = "current_thread")]
async fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let (file, edit) = match arguments[..] {
        [file, "age"] => (file, Edit::Age),
        [file, "end-timers", seconds] => {
            let seconds = seconds.parse().expect("a number of seconds");
            (file, Edit::EndTimers { seconds })
        }
        [file, "refuse-timers"] => (file, Edit::RefuseTimers),
        _ => {
            eprintln!("usage: edit-test-data FILE age|end-timers SECONDS|refuse-timers");
            std::process::exit(2);
        }
    };
    if let Err(error) = run(file, edit).await {
        eprintln!("cannot change the test data: {error}");
        std::process::exit(1);
    }
}

/// What to change.
#[cfg(feature = "ssr")]
enum Edit {
    /// Make everything an hour older.
    Age,
    /// Let the running timers end soon.
    EndTimers {
        /// Seconds from now.
        seconds: i64,
    },
    /// Say that the actions of the ended timers were refused.
    RefuseTimers,
}

/// Makes the change in one transaction; the running app sees it at its next request.
#[cfg(feature = "ssr")]
async fn run(file: &str, edit: Edit) -> Result<(), bocka::tasks::error::TaskError> {
    use bocka::{
        clock::{MINUTE, SECOND, now},
        storage::file::Storage,
        tasks::book::{Book, Records, change, records::Task},
    };

    /// Runs `work` on every record.
    fn each<R>(records: &mut Records<R>, work: impl Fn(&mut R))
    where
        R: Clone + serde::Serialize + serde::de::DeserializeOwned,
    {
        let ids: Vec<String> = records.iter().map(|(id, _)| id.to_owned()).collect();
        for id in ids {
            if let Some(record) = records.get_mut(&id) {
                work(record);
            }
        }
    }

    let storage = Storage::open_existing(std::path::Path::new(file))?;
    let work = move |book: &mut Book| {
        match edit {
            Edit::Age => {
                const HOUR: i64 = 60 * MINUTE;
                each(&mut book.tasks, |task| task.created_at -= HOUR);
                each(&mut book.tags, |tag| tag.created_at -= HOUR);
                each(&mut book.views, |view| view.created_at -= HOUR);
                each(&mut book.events, |event| event.created_at -= HOUR);
            }
            Edit::EndTimers { seconds } => each(&mut book.tasks, |task: &mut Task| {
                if let Some(timer) = task.timer.as_mut().filter(|t| t.ends_at.is_some()) {
                    timer.ends_at = Some(now() + seconds * SECOND);
                }
            }),
            Edit::RefuseTimers => each(&mut book.tasks, |task: &mut Task| {
                if let Some(timer) = task.timer.as_mut().filter(|t| t.ended_at.is_some()) {
                    timer.failed = Some("task_limit".into());
                }
            }),
        }
        Ok(())
    };
    change(&storage, work).await
}

/// Only the server has a data file.
#[cfg(not(feature = "ssr"))]
fn main() {}
