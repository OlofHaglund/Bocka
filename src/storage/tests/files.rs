//! The file of a [`Storage`]: reopening, two openers at the same time, and files that are
//! refused without being changed.

use std::{
    io::{BufRead, BufReader, Write as _},
    path::Path,
    process::{Command, Stdio},
    sync::Barrier,
};

use redb::{ReadableDatabase, ReadableTable};

use super::*;

/// The table and key of the format version. Written out here because they are part of the
/// stored data: changing them in the code would make every existing file look new.
const META: Table<u32> = Table::new("meta");
/// See [`META`].
const FORMAT_KEY: &str = "format";

/// The error of opening a file that must be refused.
fn refused(path: &Path) -> StorageError {
    match Storage::open(path) {
        Ok(_) => panic!("the file should have been refused"),
        Err(error) => error,
    }
}

/// A file with one note, whose format version was replaced by `text`.
async fn file_with_format(text: &'static str) -> TempFolder {
    let folder = TempFolder::new();
    let storage = Storage::open(&folder.file()).unwrap();
    save(&storage, "a", "Milk").await;
    storage
        .write(move |tx| tx.put_text(META.name(), FORMAT_KEY, text))
        .await
        .unwrap();
    folder
}

/// The text in a closed file, read with the library alone, without the checks of the app.
fn raw_text(path: &Path, table: &str, key: &str) -> Option<String> {
    let database = redb::Database::open(path).unwrap();
    let tx = database.begin_read().unwrap();
    let table = tx
        .open_table(redb::TableDefinition::<&str, &str>::new(table))
        .unwrap();
    table.get(key).unwrap().map(|text| text.value().to_owned())
}

#[tokio::test]
async fn data_survives_closing_and_opening_again() {
    let folder = TempFolder::new();
    let storage = Storage::open(&folder.file()).unwrap();
    save(&storage, "a", "Milk").await;
    save(&storage, "b", "Bread").await;
    storage.write(|tx| tx.remove(&NOTES, "b")).await.unwrap();
    drop(storage);

    let storage = Storage::open(&folder.file()).unwrap();
    assert_eq!(titles(&storage).await, expected(&[("a", "Milk")]));
    save(&storage, "c", "Eggs").await;
    drop(storage);

    let storage = Storage::open(&folder.file()).unwrap();
    assert_eq!(
        titles(&storage).await,
        expected(&[("a", "Milk"), ("c", "Eggs")])
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_file_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let folder = TempFolder::new();
    let storage = Storage::open(&folder.file()).unwrap();
    save(&storage, "a", "Milk").await;
    let mode = std::fs::metadata(folder.file())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o7777, 0o600);
}

/// An empty file is one whose data was lost: a new instance has no file yet (APP010-A5). It
/// stays empty, so the next start is refused too.
#[test]
fn an_empty_file_is_refused_and_not_changed() {
    let folder = TempFolder::new();
    std::fs::write(folder.file(), "").unwrap();
    for _ in 0..2 {
        let error = refused(&folder.file());
        assert!(matches!(error, StorageError::Empty), "{error:?}");
        let error = Storage::open_existing(&folder.file()).unwrap_err();
        assert!(matches!(error, StorageError::Empty), "{error:?}");
        assert_eq!(std::fs::metadata(folder.file()).unwrap().len(), 0);
    }
}

/// `bocka reset-password` with a wrong `DATA_FILE`: an error, and no file that a later start
/// would take for a new instance.
#[test]
fn opening_an_existing_file_never_creates_one() {
    let folder = TempFolder::new();
    let error = Storage::open_existing(&folder.file()).unwrap_err();
    assert!(matches!(error, StorageError::Failed(_)), "{error:?}");
    assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 0);
}

/// `open_existing` refuses the same files as `open`, without quoting them.
#[test]
fn opening_an_existing_file_that_is_no_storage_quotes_nothing() {
    let content = format!("{PRIVATE} ").repeat(2_000);
    let folder = TempFolder::new();
    std::fs::write(folder.file(), &content).unwrap();
    let error = Storage::open_existing(&folder.file()).unwrap_err();
    assert!(matches!(error, StorageError::Failed(_)), "{error:?}");
    let text = format!("{error} {error:?}");
    assert!(!text.contains(PRIVATE), "{text}");
    let after = std::fs::read(folder.file()).unwrap();
    assert!(after == content.as_bytes(), "the file was changed");
}

#[tokio::test]
async fn opening_an_existing_file_finds_its_data() {
    let folder = TempFolder::new();
    let storage = Storage::open(&folder.file()).unwrap();
    save(&storage, "a", "Milk").await;
    let other = Storage::open_existing(&folder.file()).unwrap();
    assert_eq!(titles(&other).await, expected(&[("a", "Milk")]));
}

#[tokio::test]
async fn two_storages_on_one_file_see_each_others_writes() {
    let folder = TempFolder::new();
    let one = Storage::open(&folder.file()).unwrap();
    let two = Storage::open(&folder.file()).unwrap();
    save(&one, "a", "from one").await;
    assert_eq!(titles(&two).await, expected(&[("a", "from one")]));
    save(&two, "a", "from two").await;
    save(&two, "b", "from two").await;
    assert_eq!(
        titles(&one).await,
        expected(&[("a", "from two"), ("b", "from two")])
    );
    let removed = one.write(|tx| tx.remove(&NOTES, "b")).await.unwrap();
    assert!(removed, "a write starts from what the other one saved");
    assert_eq!(titles(&two).await, expected(&[("a", "from two")]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_storages_on_one_file_lose_no_parallel_changes() {
    let folder = TempFolder::new();
    let one = Storage::open(&folder.file()).unwrap();
    let two = Storage::open(&folder.file()).unwrap();
    let calls: Vec<_> = (0..50)
        .flat_map(|_| [one.clone(), two.clone()])
        .map(|storage| tokio::spawn(async move { add_one(&storage, "n").await }))
        .collect();
    for call in calls {
        call.await.unwrap();
    }
    assert_eq!(count(&one, "n").await, Some(100));
    assert_eq!(count(&two, "n").await, Some(100));
}

/// Two servers start at the same time, before there is a file. One creates it. The other opens
/// it, or is refused because the file is still empty or half made; that never harms it.
#[tokio::test]
async fn a_new_file_opened_twice_at_the_same_moment_is_created_once() {
    for _ in 0..50 {
        let folder = TempFolder::new();
        let start = Barrier::new(2);
        let open = || {
            start.wait();
            Storage::open(&folder.file())
        };
        let both = std::thread::scope(|scope| {
            [scope.spawn(open), scope.spawn(open)].map(|opening| opening.join().unwrap())
        });
        let opened: Vec<Storage> = both.into_iter().flatten().collect();
        assert!(!opened.is_empty(), "nobody created the file");
        save(&opened[0], "a", "Milk").await;
        for storage in &opened {
            assert_eq!(titles(storage).await, expected(&[("a", "Milk")]));
        }
        drop(opened);
        let again = Storage::open(&folder.file()).unwrap();
        assert_eq!(titles(&again).await, expected(&[("a", "Milk")]));
    }
}

/// How many times each process adds one in [`two_processes_share_a_file`].
const ADDITIONS: u32 = 50;
/// The variable that makes [`two_processes_share_a_file`] act as the second process, with
/// the path of the file.
const SECOND_PROCESS: &str = "BOCKA_TEST_STORAGE_FILE";

/// The second process: the test program running only this test. It reads what the first saved,
/// says it is ready, waits for a line, and adds to the counter while the first does the same.
#[tokio::test]
async fn two_processes_share_a_file() {
    if let Some(path) = std::env::var_os(SECOND_PROCESS) {
        return second_process(Path::new(&path)).await;
    }
    let folder = TempFolder::new();
    let storage = Storage::open(&folder.file()).unwrap();
    save(&storage, "first", "from the first process").await;

    // The path of this module without the name of the crate, which the test names don't have.
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--nocapture"])
        .arg(format!("{module}::two_processes_share_a_file"))
        .env(SECOND_PROCESS, folder.file())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let ready = output.any(|line| line.unwrap().contains("second process is ready"));
    assert!(ready, "the second process should open the file");
    writeln!(child.stdin.take().unwrap(), "go").unwrap();
    for _ in 0..ADDITIONS {
        add_one(&storage, "n").await;
    }
    // Reads to the end, so that the child never waits for a full pipe.
    output.for_each(drop);
    assert!(child.wait().unwrap().success());

    assert_eq!(count(&storage, "n").await, Some(2 * ADDITIONS));
    assert_eq!(
        titles(&storage).await,
        expected(&[
            ("first", "from the first process"),
            ("second", "from the second process"),
        ])
    );
}

/// The other side of [`two_processes_share_a_file`].
async fn second_process(path: &Path) {
    let storage = Storage::open(path).unwrap();
    assert_eq!(
        titles(&storage).await,
        expected(&[("first", "from the first process")])
    );
    save(&storage, "second", "from the second process").await;
    println!("\nsecond process is ready");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line, "go\n", "the first process stopped early");
    for _ in 0..ADDITIONS {
        add_one(&storage, "n").await;
    }
}

#[test]
fn a_missing_folder_is_an_error_and_is_not_created() {
    let folder = TempFolder::new();
    let missing = folder.0.join("missing");
    let error = refused(&missing.join("bocka.redb"));
    assert!(matches!(error, StorageError::Failed(_)), "{error:?}");
    assert!(!missing.exists());
}

/// Texts shorter and longer than the library's header, and the start of an SQLite file.
#[test]
fn a_file_that_is_not_a_database_is_refused_and_not_changed() {
    let long = "my notes\n".repeat(2_000);
    for content in ["x", "my notes", "SQLite format 3\0", &long] {
        let folder = TempFolder::new();
        std::fs::write(folder.file(), content).unwrap();
        let error = refused(&folder.file());
        assert!(matches!(error, StorageError::Failed(_)), "{error:?}");
        let after = std::fs::read(folder.file()).unwrap();
        assert!(after == content.as_bytes(), "the file was changed");
    }
}

#[test]
fn a_new_file_gets_format_1() {
    let folder = TempFolder::new();
    drop(Storage::open(&folder.file()).unwrap());
    assert_eq!(
        raw_text(&folder.file(), "meta", "format").as_deref(),
        Some("1")
    );
}

#[tokio::test]
async fn data_of_a_newer_version_is_refused_and_not_changed() {
    let folder = file_with_format("2").await;
    // Twice: the first attempt must not have made the file look like this version's.
    for _ in 0..2 {
        let error = refused(&folder.file());
        assert!(matches!(error, StorageError::NewerFormat), "{error:?}");
    }
    let text = |table, key| raw_text(&folder.file(), table, key);
    assert_eq!(text("meta", "format").as_deref(), Some("2"));
    assert_eq!(
        text("notes", "a").as_deref(),
        Some(r#"{"title":"Milk","count":1}"#)
    );
}

#[tokio::test]
async fn a_format_that_never_existed_is_corrupt_and_not_changed() {
    for format in ["0", "-1", "\"1\"", "", "one"] {
        let folder = file_with_format(format).await;
        let error = refused(&folder.file());
        assert!(
            matches!(error, StorageError::Corrupt("meta")),
            "{format:?}: {error:?}"
        );
        assert_eq!(
            raw_text(&folder.file(), "meta", "format").as_deref(),
            Some(format)
        );
    }
}

/// How many notes [`file_with_many_notes`] has.
const MANY: usize = 2_000;
/// Stands for private text in every note of [`file_with_many_notes`].
const PRIVATE: &str = "walrus-4712";

/// A closed file whose notes fill most of it.
async fn file_with_many_notes() -> TempFolder {
    let folder = TempFolder::new();
    let storage = Storage::open(&folder.file()).unwrap();
    storage
        .write(|tx| {
            (0..MANY).try_for_each(|i| {
                let title = format!("{PRIVATE} {i} {}", "text ".repeat(40));
                tx.put(&NOTES, &format!("{PRIVATE} {i:05}"), &note(&title))
            })
        })
        .await
        .unwrap();
    folder
}

/// Checks that a damaged file is refused with an error, not a panic, that doesn't quote what
/// is stored.
fn assert_damage_is_refused(path: &Path, damage: &str) {
    let opened = std::panic::catch_unwind(|| Storage::open(path).map(drop));
    let error = match opened {
        Ok(Err(error)) => error,
        Ok(Ok(())) => panic!("{damage}: the file was opened"),
        Err(_) => panic!("{damage}: opening panicked"),
    };
    assert!(
        matches!(error, StorageError::Failed(_)),
        "{damage}: {error:?}"
    );
    let text = format!("{error} {error:?}");
    assert!(!text.contains("walrus"), "{damage}: {text}");
}

/// Stored notes are overwritten: one byte, a part of a page, and several whole pages.
#[tokio::test]
async fn a_file_with_damaged_data_is_refused_without_a_panic() {
    let folder = file_with_many_notes().await;
    let good = std::fs::read(folder.file()).unwrap();
    // The value of a note in the middle, so the damage is in stored data and not free space.
    let needle = format!("\"title\":\"{PRIVATE} {} ", MANY / 2);
    let places: Vec<_> = good
        .windows(needle.len())
        .enumerate()
        .filter(|(_, bytes)| *bytes == needle.as_bytes())
        .map(|(at, _)| at)
        .collect();
    assert!(!places.is_empty(), "the note should be in the file");
    for (length, byte) in [(1, b'#'), (100, 0xff), (20_000, 0), (20_000, 0xff)] {
        let mut bad = good.clone();
        // Every copy: one of them may be an old page that is no longer used.
        for &at in &places {
            let end = (at + length).min(bad.len());
            bad[at..end].fill(byte);
        }
        std::fs::write(folder.file(), &bad).unwrap();
        assert_damage_is_refused(&folder.file(), &format!("{length} bytes of {byte:#x}"));
    }
    std::fs::write(folder.file(), &good).unwrap();
    let storage = Storage::open(&folder.file()).unwrap();
    assert_eq!(titles(&storage).await.len(), MANY, "the undamaged file");
}

/// The end of the file is missing, as after an incomplete copy.
#[tokio::test]
async fn a_file_cut_short_is_refused_without_a_panic() {
    let folder = file_with_many_notes().await;
    let good = std::fs::read(folder.file()).unwrap();
    for length in [100, 4096, good.len() / 4, good.len() / 2] {
        std::fs::write(folder.file(), &good[..length]).unwrap();
        let damage = format!("{length} of {} bytes", good.len());
        assert_damage_is_refused(&folder.file(), &damage);
    }
}

/// Damage in the newest change only: opening must not quietly go back to the state before it.
#[tokio::test]
async fn damage_in_the_newest_change_is_refused_and_not_undone_quietly() {
    let folder = file_with_many_notes().await;
    let storage = Storage::open(&folder.file()).unwrap();
    save(&storage, "newest", "walrus, the newest").await;
    drop(storage);
    let mut bytes = std::fs::read(folder.file()).unwrap();
    let needle = b"walrus, the newest";
    let at = bytes.windows(needle.len()).position(|b| b == needle);
    bytes[at.expect("the note should be in the file")] = b'#';
    std::fs::write(folder.file(), &bytes).unwrap();
    assert_damage_is_refused(&folder.file(), "the newest note");
}

/// Opening checks the whole file, also while another opener is changing it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_can_be_opened_while_another_storage_writes() {
    let folder = file_with_many_notes().await;
    let storage = Storage::open(&folder.file()).unwrap();
    let (started, is_started) = std::sync::mpsc::channel();
    let writing = tokio::spawn({
        let storage = storage.clone();
        async move {
            for _ in 0..100 {
                add_one(&storage, "n").await;
                // Nobody listens after the first.
                let _ = started.send(());
            }
        }
    });
    let path = folder.file();
    let opened = tokio::task::spawn_blocking(move || {
        wait(&is_started);
        for _ in 0..9 {
            Storage::open(&path).unwrap();
        }
        Storage::open(&path).unwrap()
    });
    let other = opened.await.unwrap();
    writing.await.unwrap();
    assert_eq!(count(&storage, "n").await, Some(100));
    assert_eq!(count(&other, "n").await, Some(100));
}

/// Work that writes nothing leaves the file exactly as it is: the background work asks for a
/// write every few seconds. Nothing is also an error after a change, and removing what isn't
/// there. Saving a record again as it was is a write.
#[tokio::test]
async fn work_without_changes_does_not_touch_the_file() {
    let folder = TempFolder::new();
    let storage = Storage::open(&folder.file()).unwrap();
    save(&storage, "a", "A").await;
    let bytes = || std::fs::read(folder.file()).unwrap();
    let before = bytes();
    for _ in 0..3 {
        let looked = storage.write(|tx| tx.get(&NOTES, "a"));
        assert!(looked.await.unwrap().is_some());
        let removed = storage.write(|tx| tx.remove(&NOTES, "unknown"));
        assert!(!removed.await.unwrap());
        // A table that nothing was ever written to.
        let unused = storage.write(|tx| tx.all_texts("never used"));
        assert_eq!(unused.await.unwrap(), []);
        let failed = storage.write(|tx| {
            tx.put(&NOTES, "b", &note("B"))?;
            Err::<(), _>(StorageError::Corrupt("test"))
        });
        failed.await.unwrap_err();
    }
    assert!(bytes() == before);
    save(&storage, "a", "A").await;
    assert!(bytes() != before);
    let removed = storage.write(|tx| tx.remove(&NOTES, "a"));
    assert!(removed.await.unwrap());
    assert_eq!(titles(&storage).await, []);
    drop(storage);
    let again = Storage::open(&folder.file()).unwrap();
    assert_eq!(titles(&again).await, [], "a removal alone is saved");
}
