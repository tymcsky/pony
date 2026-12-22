//! Keeps sign-ins to MCP servers in the system's credential store.
//!
//! Windows only stores short texts there, so each one is cut into parts. The entry with the plain
//! name says where the parts are. It changes last, so a reader never sees half of a new text.

use std::{fs::File, path::PathBuf};

use poney_mcp::Secrets;
use poney_protocol::new_id;

use crate::auth;

/// Windows allows 2560 bytes, and uses two for most characters.
const PART_CHARS: usize = 1_000;

trait Entries: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<String>, String>;
    fn set(&self, name: &str, text: &str) -> Result<(), String>;
    fn remove(&self, name: &str) -> Result<(), String>;
}

struct System;

impl Entries for System {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        auth::saved_key(name).map_err(|error| error.to_string())
    }

    fn set(&self, name: &str, text: &str) -> Result<(), String> {
        let saved = auth::entry(name).and_then(|entry| entry.set_password(text));
        saved.map_err(|error| error.to_string())
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        match auth::entry(name).and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

pub struct CredentialStore {
    entries: Box<dyn Entries>,
    /// Where the lock file is.
    home: PathBuf,
}

impl CredentialStore {
    pub fn new(home: PathBuf) -> Self {
        CredentialStore {
            entries: Box::new(System),
            home,
        }
    }

    /// The names of the entries with the parts.
    fn parts(&self, name: &str) -> Result<Option<Vec<String>>, String> {
        let head = self.entries.get(&head(name))?;
        Ok(head.and_then(|head| {
            let (id, count) = head.split_once(' ')?;
            Some(names(name, id, count.parse().ok()?))
        }))
    }

    fn remove_all(&self, names: Option<Vec<String>>) -> Result<(), String> {
        let mut names = names.into_iter().flatten();
        names.try_for_each(|name| self.entries.remove(&name))
    }
}

fn head(name: &str) -> String {
    format!("mcp {name}")
}

fn names(name: &str, id: &str, count: usize) -> Vec<String> {
    let count = count.min(1_000);
    (0..count)
        .map(|number| format!("mcp {name} {id} {number}"))
        .collect()
}

impl Secrets for CredentialStore {
    fn load(&self, name: &str) -> Result<Option<String>, String> {
        // If a part is missing, another session has just saved a new text.
        for _ in 0..3 {
            let Some(parts) = self.parts(name)? else {
                return Ok(None);
            };
            let parts = parts.iter().map(|part| self.entries.get(part));
            let text: Option<String> = parts.collect::<Result<_, _>>()?;
            if text.is_some() {
                return Ok(text);
            }
        }
        Ok(None)
    }

    fn save(&self, name: &str, text: &str) -> Result<(), String> {
        let old = self.parts(name)?;
        let id = new_id();
        let chars: Vec<char> = text.chars().collect();
        let parts: Vec<String> = chars.chunks(PART_CHARS).map(String::from_iter).collect();
        for (part, text) in names(name, &id, parts.len()).iter().zip(&parts) {
            self.entries.set(part, text)?;
        }
        let head = head(name);
        self.entries.set(&head, &format!("{id} {}", parts.len()))?;
        self.remove_all(old)
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        let old = self.parts(name)?;
        self.entries.remove(&head(name))?;
        self.remove_all(old)
    }

    fn lock(&self, _: &str) -> Result<Box<dyn Send>, String> {
        // One lock for all servers is enough, because renewing takes a moment.
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.home.join("sign-in.lock"));
        let file = file.map_err(|error| error.to_string())?;
        file.lock().map_err(|error| error.to_string())?;
        Ok(Box::new(file))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    };

    use super::*;

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<BTreeMap<String, String>>>);

    impl Entries for Fake {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().get(name).cloned())
        }

        fn set(&self, name: &str, text: &str) -> Result<(), String> {
            assert!(text.chars().count() <= PART_CHARS);
            self.0.lock().unwrap().insert(name.into(), text.into());
            Ok(())
        }

        fn remove(&self, name: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(name);
            Ok(())
        }
    }

    #[test]
    fn long_texts_are_cut_and_put_together() {
        let fake = Fake::default();
        let store = CredentialStore {
            entries: Box::new(fake.clone()),
            home: PathBuf::new(),
        };
        assert_eq!(store.load("a"), Ok(None));
        let long = "é1".repeat(2_000);
        store.save("a", &long).unwrap();
        store.save("b", "other").unwrap();
        assert_eq!(store.load("a"), Ok(Some(long)));
        // Nothing of the old text is left.
        store.save("a", "short").unwrap();
        assert_eq!(store.load("a"), Ok(Some("short".into())));
        assert_eq!(fake.0.lock().unwrap().len(), 4);
        store.delete("a").unwrap();
        store.delete("b").unwrap();
        assert!(fake.0.lock().unwrap().is_empty());
    }
}
