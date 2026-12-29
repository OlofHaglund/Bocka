//! Errors name the table and never quote a key or a value, which can hold task text or the
//! hash of a session token.

use std::collections::BTreeMap;

use super::*;

/// Stands for private text in a key.
const KEY: &str = "zebra-key-4711";
/// Stands for private text in a value.
const VALUE: &str = "walrus-value-4712";

/// Texts with [`VALUE`] that are not a [`Note`]: not JSON, cut off, and JSON whose error
/// messages from the parser quote it (a wrong type and an unknown variant).
fn unreadable() -> [String; 4] {
    [
        VALUE.to_owned(),
        format!(r#"{{"title":"{VALUE}"#),
        format!(r#"{{"title":"x","count":"{VALUE}"}}"#),
        format!(r#""{VALUE}""#),
    ]
}

/// Checks that the texts of an error contain neither marker.
fn assert_private(error: &StorageError) {
    for text in [
        error.to_string(),
        format!("{error:?}"),
        format!("{error:#?}"),
    ] {
        assert!(!text.contains(KEY), "the key is in the error: {text}");
        assert!(!text.contains(VALUE), "the value is in the error: {text}");
    }
}

/// Checks that reading [`KEY`] alone and with all others fails with the table's name.
fn assert_corrupt(store: &(impl ReadText + ?Sized)) {
    let one = store.get(&NOTES, KEY).unwrap_err();
    let all = store.all(&NOTES).unwrap_err();
    for error in [one, all] {
        assert!(matches!(error, StorageError::Corrupt("notes")), "{error:?}");
        assert!(error.to_string().contains("notes"), "{error}");
        assert_private(&error);
    }
}

#[test]
fn the_parser_would_quote_the_value() {
    let quoted = unreadable()
        .iter()
        .filter(|text| {
            let error = serde_json::from_str::<Note>(text).unwrap_err();
            error.to_string().contains(VALUE)
        })
        .count();
    assert!(quoted > 0, "otherwise the tests below can't find a leak");
}

#[tokio::test]
async fn an_unreadable_record_names_the_table_only() {
    for text in unreadable() {
        let mut memory = Memory::default();
        memory.load(NOTES.name(), KEY.to_owned(), text.clone());
        assert_corrupt(&memory);

        let storage = Storage::in_memory();
        storage
            .write(move |tx| {
                tx.put_text(NOTES.name(), KEY, &text)?;
                assert_corrupt(tx);
                Ok::<_, StorageError>(())
            })
            .await
            .unwrap();
        storage
            .read(|tx| {
                assert_corrupt(tx);
                Ok::<_, StorageError>(())
            })
            .await
            .unwrap();
    }
}

/// One unreadable record doesn't hide the others when they are read by key.
#[test]
fn other_records_can_still_be_read() {
    let mut memory = Memory::default();
    memory.load(NOTES.name(), KEY.to_owned(), VALUE.to_owned());
    memory.put(&NOTES, "a", &note("Milk")).unwrap();
    assert_eq!(memory.get(&NOTES, "a").unwrap(), Some(note("Milk")));
}

/// A record that can't become JSON (a map with keys that aren't texts) changes nothing.
#[test]
fn a_record_that_cannot_be_saved_names_the_table_only() {
    const LISTS: Table<BTreeMap<Vec<String>, u32>> = Table::new("lists");
    let mut memory = Memory::default();
    let record = BTreeMap::from([(vec![VALUE.to_owned()], 1)]);
    let error = memory.put(&LISTS, KEY, &record).unwrap_err();
    assert!(matches!(error, StorageError::Corrupt("lists")), "{error:?}");
    assert_private(&error);
    assert_eq!(memory.into_changes(), []);
}

/// The message of a panic can quote a record.
#[tokio::test]
async fn a_panic_message_is_not_in_the_error() {
    let error = Storage::in_memory()
        .write(|_| -> Result<(), StorageError> {
            std::panic::resume_unwind(Box::new(format!("{KEY} {VALUE}")))
        })
        .await
        .unwrap_err();
    assert_private(&error);
}
