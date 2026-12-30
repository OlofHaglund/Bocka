//! Transactions of a [`Storage`]: everything or nothing, one writer at a time, and readers
//! that see one unchanging state.

use std::sync::{
    Arc,
    atomic::AtomicBool,
    mpsc::{Sender, channel},
};

use super::*;

/// The error of the app's logic in these tests.
#[derive(Debug, PartialEq)]
enum LogicError {
    /// The logic refused the change.
    Refused,
    /// The storage failed.
    Storage,
}

impl From<StorageError> for LogicError {
    fn from(_: StorageError) -> Self {
        Self::Storage
    }
}

/// Changes, removes and adds notes and writes to a new table: everything a transaction that
/// fails afterwards has to undo.
fn change_everything(tx: &mut impl Write) -> Result<(), StorageError> {
    tx.put(&NOTES, "a", &note("changed"))?;
    tx.remove(&NOTES, "b")?;
    tx.put(&NOTES, "c", &note("new"))?;
    tx.put(&COUNTERS, "a", &1)
}

/// Checks that nothing of [`change_everything`] was saved to a storage with the notes `a`
/// and `b`, and that it isn't saved together with a later change either.
async fn assert_undone(storage: &Storage) {
    assert_eq!(titles(storage).await, expected(&[("a", "A"), ("b", "B")]));
    assert_eq!(count(storage, "a").await, None);
    save(storage, "d", "later").await;
    assert_eq!(
        titles(storage).await,
        expected(&[("a", "A"), ("b", "B"), ("d", "later")])
    );
    assert_eq!(count(storage, "a").await, None);
}

/// Saves the notes `a` and `b`.
async fn save_two(storage: &Storage) {
    save(storage, "a", "A").await;
    save(storage, "b", "B").await;
}

/// Runs work that panics halfway and checks that the caller gets an error. The panic is
/// started without the message that `panic!` prints.
async fn panic_halfway(storage: &Storage) {
    let result = storage
        .write(|tx| -> Result<(), StorageError> {
            change_everything(tx)?;
            std::panic::resume_unwind(Box::new("a bug in the logic"))
        })
        .await;
    assert!(matches!(result, Err(StorageError::Failed(_))), "{result:?}");
}

#[tokio::test]
async fn an_error_saves_nothing_and_reaches_the_caller() {
    let storage = Storage::in_memory();
    save_two(&storage).await;
    let result = storage
        .write(|tx| {
            change_everything(tx)?;
            Err::<(), _>(LogicError::Refused)
        })
        .await;
    assert_eq!(result, Err(LogicError::Refused));
    assert_undone(&storage).await;
}

#[tokio::test]
async fn a_panic_saves_nothing_and_later_writes_work() {
    let storage = Storage::in_memory();
    save_two(&storage).await;
    panic_halfway(&storage).await;
    assert_undone(&storage).await;
}

/// The same on a file, where the library has more to clean up, with a second opener, and
/// after opening the file again.
#[tokio::test]
async fn a_panic_leaves_the_file_as_it_was() {
    let folder = TempFolder::new();
    let storage = Storage::open(&folder.file()).unwrap();
    let other = Storage::open(&folder.file()).unwrap();
    save_two(&storage).await;
    panic_halfway(&storage).await;
    assert_eq!(titles(&other).await, expected(&[("a", "A"), ("b", "B")]));
    assert_undone(&storage).await;
    save(&other, "e", "from the other").await;
    drop((storage, other));

    let reopened = Storage::open(&folder.file()).unwrap();
    assert_eq!(
        titles(&reopened).await,
        expected(&[
            ("a", "A"),
            ("b", "B"),
            ("d", "later"),
            ("e", "from the other")
        ])
    );
}

#[tokio::test]
async fn a_panic_while_reading_is_an_error_and_later_calls_work() {
    let storage = Storage::in_memory();
    save_two(&storage).await;
    let result = storage
        .read(|_| -> Result<(), StorageError> { std::panic::resume_unwind(Box::new("a bug")) })
        .await;
    assert!(matches!(result, Err(StorageError::Failed(_))), "{result:?}");
    save(&storage, "c", "C").await;
    assert_eq!(titles(&storage).await.len(), 3);
}

#[tokio::test]
async fn a_transaction_sees_its_own_changes() {
    let storage = Storage::in_memory();
    save_two(&storage).await;
    let seen = storage
        .write(|tx| {
            change_everything(tx)?;
            assert_eq!(tx.get(&NOTES, "a")?, Some(note("changed")));
            assert_eq!(tx.get(&NOTES, "b")?, None);
            tx.all(&NOTES)
        })
        .await
        .unwrap();
    assert_eq!(
        seen,
        [
            ("a".to_owned(), note("changed")),
            ("c".to_owned(), note("new"))
        ]
    );
}

/// The reader is open before the write starts and reads again after it was saved, also from
/// a table that didn't exist when the reader began.
#[tokio::test]
async fn a_reader_keeps_its_view_while_a_write_is_saved() {
    let storage = Storage::in_memory();
    save_two(&storage).await;
    let (opened, is_opened) = channel();
    let (saved, is_saved) = channel();
    let reading = tokio::spawn({
        let storage = storage.clone();
        async move {
            storage
                .read(move |tx| {
                    let before = tx.all(&NOTES)?;
                    opened.send(()).unwrap();
                    wait(&is_saved);
                    assert_eq!(tx.all(&NOTES)?, before);
                    assert_eq!(tx.get(&NOTES, "a")?, Some(note("A")));
                    assert_eq!(tx.get(&COUNTERS, "a")?, None);
                    Ok::<_, StorageError>(before.len())
                })
                .await
        }
    });
    tokio::task::spawn_blocking(move || wait(&is_opened))
        .await
        .unwrap();
    storage.write(change_everything).await.unwrap();
    saved.send(()).unwrap();
    assert_eq!(reading.await.unwrap().unwrap(), 2);
    assert_eq!(
        titles(&storage).await,
        expected(&[("a", "changed"), ("c", "new")]),
        "a new reader sees the change"
    );
}

/// A reader neither waits for an open write nor sees what it has not saved yet.
#[tokio::test]
async fn a_reader_does_not_see_or_wait_for_an_unfinished_write() {
    let storage = Storage::in_memory();
    save_two(&storage).await;
    let (changed, is_changed) = channel();
    let (read, is_read): (Sender<()>, _) = channel();
    let writing = tokio::spawn({
        let storage = storage.clone();
        async move {
            storage
                .write(move |tx| {
                    change_everything(tx)?;
                    changed.send(()).unwrap();
                    wait(&is_read);
                    Ok::<_, StorageError>(())
                })
                .await
        }
    });
    tokio::task::spawn_blocking(move || wait(&is_changed))
        .await
        .unwrap();
    assert_eq!(titles(&storage).await, expected(&[("a", "A"), ("b", "B")]));
    read.send(()).unwrap();
    writing.await.unwrap().unwrap();
    assert_eq!(titles(&storage).await[0].1, "changed");
}

/// 200 parallel calls that each read a number and save it plus one. Each also checks that no
/// other call is between its start and its end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_changes_of_one_record_lose_nothing() {
    const CALLS: u32 = 200;
    let storage = Storage::in_memory();
    let busy = Arc::new(AtomicBool::new(false));
    let calls: Vec<_> = (0..CALLS)
        .map(|_| {
            let (storage, busy) = (storage.clone(), busy.clone());
            tokio::spawn(async move {
                storage
                    .write(move |tx| {
                        assert!(!busy.swap(true, Ordering::SeqCst), "two writes at once");
                        let count = tx.get(&COUNTERS, "n")?.unwrap_or(0);
                        std::thread::yield_now();
                        tx.put(&COUNTERS, "n", &(count + 1))?;
                        busy.store(false, Ordering::SeqCst);
                        Ok::<_, StorageError>(())
                    })
                    .await
            })
        })
        .collect();
    for call in calls {
        call.await.unwrap().unwrap();
    }
    assert_eq!(count(&storage, "n").await, Some(CALLS));
}

/// Two calls check that a name is free and then take it, for 50 names. The winner's note is
/// the one that is saved.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_two_parallel_creates_with_one_name_exactly_one_succeeds() {
    let storage = Storage::in_memory();
    for round in 0..50 {
        let create = |by: &'static str| {
            let storage = storage.clone();
            tokio::spawn(async move {
                storage
                    .write(move |tx| {
                        let name = format!("name {round}");
                        if tx.get(&NOTES, &name)?.is_some() {
                            return Err(LogicError::Refused);
                        }
                        tx.put(&NOTES, &name, &note(by))?;
                        Ok(by)
                    })
                    .await
            })
        };
        let (first, second) = (create("first"), create("second"));
        let winner = match (first.await.unwrap(), second.await.unwrap()) {
            (Ok(winner), Err(LogicError::Refused)) | (Err(LogicError::Refused), Ok(winner)) => {
                winner
            }
            both => panic!("round {round}: {both:?}"),
        };
        let saved = storage
            .read(move |tx| tx.get(&NOTES, &format!("name {round}")))
            .await
            .unwrap();
        assert_eq!(saved, Some(note(winner)));
    }
}
