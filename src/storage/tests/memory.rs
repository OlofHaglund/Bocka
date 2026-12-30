//! The list of changes of a [`Memory`]: what a device saves after the logic succeeded.

use super::*;

/// A memory with the notes `a` and `b` loaded as already saved.
fn loaded() -> Memory {
    let mut memory = Memory::default();
    for key in ["a", "b"] {
        let text = serde_json::to_string(&note(key)).unwrap();
        memory.load(NOTES.name(), key.to_owned(), text);
    }
    memory
}

/// The changes as key and note, after checking that they are all in the notes table.
fn changes(memory: Memory) -> Vec<(String, Option<Note>)> {
    let changes = memory.into_changes().into_iter();
    changes
        .map(|((table, key), text)| {
            assert_eq!(table, NOTES.name());
            (key, text.map(|text| serde_json::from_str(&text).unwrap()))
        })
        .collect()
}

#[test]
fn loaded_records_are_read_but_are_not_changes() {
    let memory = loaded();
    assert_eq!(memory.get(&NOTES, "a").unwrap(), Some(note("a")));
    assert_eq!(memory.all(&NOTES).unwrap().len(), 2);
    assert_eq!(changes(memory), []);
}

#[test]
fn only_the_last_state_of_each_changed_record_is_listed() {
    let mut memory = loaded();
    memory.put(&NOTES, "a", &note("first")).unwrap();
    memory.put(&NOTES, "c", &note("new")).unwrap();
    memory.put(&NOTES, "a", &note("last")).unwrap();
    assert_eq!(
        changes(memory),
        [
            ("a".to_owned(), Some(note("last"))),
            ("c".to_owned(), Some(note("new"))),
        ]
    );
}

#[test]
fn a_removal_is_listed() {
    let mut memory = loaded();
    assert!(memory.remove(&NOTES, "a").unwrap());
    assert_eq!(changes(memory), [("a".to_owned(), None)]);
}

/// Also of a record that can't be read, or it would stay on the device.
#[test]
fn clearing_a_table_lists_every_removal() {
    let mut memory = loaded();
    memory.load(NOTES.name(), "c".to_owned(), "not a note".to_owned());
    memory.load(COUNTERS.name(), "a".to_owned(), "7".to_owned());
    assert_eq!(memory.clear(&NOTES).unwrap(), 3);
    let removed = ["a", "b", "c"].map(|key| (key.to_owned(), None));
    assert_eq!(changes(memory), removed);
}

#[test]
fn removing_an_unknown_record_is_not_a_change() {
    let mut memory = loaded();
    assert!(!memory.remove(&NOTES, "c").unwrap());
    assert_eq!(changes(memory), []);
}

#[test]
fn a_record_changed_and_then_removed_is_listed_as_removed() {
    let mut memory = loaded();
    memory.put(&NOTES, "a", &note("changed")).unwrap();
    memory.remove(&NOTES, "a").unwrap();
    assert_eq!(changes(memory), [("a".to_owned(), None)]);
}

#[test]
fn a_record_removed_and_then_saved_is_listed_as_saved() {
    let mut memory = loaded();
    memory.remove(&NOTES, "a").unwrap();
    memory.put(&NOTES, "a", &note("back")).unwrap();
    assert_eq!(changes(memory), [("a".to_owned(), Some(note("back")))]);
}

/// A new record that is removed again is listed as a removal. Removing what isn't there does
/// nothing in IndexedDB; what matters is that the record itself is never saved.
#[test]
fn a_new_record_removed_again_is_never_saved() {
    let mut memory = loaded();
    memory.put(&NOTES, "c", &note("new")).unwrap();
    assert!(memory.remove(&NOTES, "c").unwrap());
    assert_eq!(changes(memory), [("c".to_owned(), None)]);
}

#[test]
fn changes_name_the_table_they_belong_to() {
    let mut memory = Memory::default();
    memory.put(&NOTES, "a", &note("a")).unwrap();
    memory.put(&COUNTERS, "a", &7).unwrap();
    let places: Vec<_> = memory.into_changes().into_iter().map(|(p, _)| p).collect();
    assert_eq!(
        places,
        [("counters", "a".to_owned()), ("notes", "a".to_owned())]
    );
}
