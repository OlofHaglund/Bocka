//! Records in memory, with a list of what was changed. A device fills it from IndexedDB,
//! runs the app's logic and then saves the changes in one go; if the logic fails, the
//! whole [`Memory`] is dropped and nothing was saved.

use std::collections::BTreeMap;

use super::{ReadText, StorageError, WriteText};

/// The place of a record: its table and key.
type Place = (&'static str, String);

/// One change to save: the place of a record and its new text, or `None` if it was removed.
pub type Change = (Place, Option<String>);

/// Records in memory.
#[derive(Default)]
pub struct Memory {
    records: BTreeMap<Place, String>,
    changed: BTreeMap<Place, Option<String>>,
}

impl Memory {
    /// Adds a record that is already saved, so it doesn't count as a change.
    pub fn load(&mut self, table: &'static str, key: String, text: String) {
        self.records.insert((table, key), text);
    }

    /// What is left to save: the last state of each record that was written or removed.
    pub fn into_changes(self) -> Vec<Change> {
        self.changed.into_iter().collect()
    }
}

impl ReadText for Memory {
    fn get_text(&self, table: &'static str, key: &str) -> Result<Option<String>, StorageError> {
        Ok(self.records.get(&(table, key.to_owned())).cloned())
    }

    fn all_texts(&self, table: &'static str) -> Result<Vec<(String, String)>, StorageError> {
        Ok(self
            .records
            .range((table, String::new())..)
            .take_while(|((name, _), _)| *name == table)
            .map(|((_, key), text)| (key.clone(), text.clone()))
            .collect())
    }
}

impl WriteText for Memory {
    fn put_text(&mut self, table: &'static str, key: &str, text: &str) -> Result<(), StorageError> {
        let place = (table, key.to_owned());
        self.records.insert(place.clone(), text.to_owned());
        self.changed.insert(place, Some(text.to_owned()));
        Ok(())
    }

    fn remove_key(&mut self, table: &'static str, key: &str) -> Result<bool, StorageError> {
        let place = (table, key.to_owned());
        let existed = self.records.remove(&place).is_some();
        if existed {
            self.changed.insert(place, None);
        }
        Ok(existed)
    }
}
