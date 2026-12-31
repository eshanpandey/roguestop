//! Does the latest finished copy hold a file exactly as it is now? If so, losing it needs no question.

use super::restore::matches_entry;
use super::store::{Entry, Header, Store};
use super::walk::Kind;
use crate::home;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::Path;

/// Files looked at before giving up, which means asking.
const MOST: usize = 5000;

struct Copy {
    store: Store,
    header: Header,
    entries: HashMap<String, Entry>,
}

/// The project around a folder, whose copy is read only when it is first asked about.
pub struct Saved {
    cwd: String,
    copy: OnceCell<Option<Copy>>,
}

impl Saved {
    pub fn new(cwd: &str) -> Saved {
        Saved { cwd: cwd.into(), copy: OnceCell::new() }
    }

    fn load(&self) -> Option<Copy> {
        let store = Store::open(&super::project(None, Path::new(&self.cwd)).ok()?);
        // Lists are renamed into place when they are complete, so every one there is a finished copy.
        let header = store.headers().pop()?;
        let entries = store.entries(&header).ok()?.into_iter().map(|e| (e.found.path.clone(), e)).collect();
        Some(Copy { store, header, entries })
    }

    /// `path`: the full path of a file on this system.
    pub fn holds(&self, path: &str) -> bool {
        self.kind_held(path) == Some(Kind::File)
    }

    /// Everything in `folder` but its own `.git`, which `git clean` leaves alone.
    pub fn holds_all_in(&self, folder: &str) -> bool {
        let (mut looked, mut queue) = (0, vec![std::path::PathBuf::from(folder)]);
        while let Some(next) = queue.pop() {
            let Ok(entries) = std::fs::read_dir(&next) else { return false };
            for entry in entries {
                let Ok(entry) = entry else { return false };
                looked += 1;
                if looked > MOST {
                    return false;
                }
                let path = entry.path();
                if next == Path::new(folder) && entry.file_name() == ".git" {
                    continue;
                }
                match path.to_str().and_then(|p| self.kind_held(p)) {
                    Some(Kind::Folder) => queue.push(path),
                    Some(Kind::File | Kind::Link | Kind::LeftOut) => {}
                    _ => return false,
                }
            }
        }
        true
    }

    /// What the copy has at `path`, if that is what is there now.
    fn kind_held(&self, path: &str) -> Option<Kind> {
        let copy = self.copy.get_or_init(|| self.load()).as_ref()?;
        let path = Path::new(path);
        // Links on the way are resolved, but the file itself must not be one: the copy has the link, not what it leads to.
        let (folder, name) = (path.parent()?, path.file_name()?);
        let full = home::real(folder).join(name);
        let relative = full.strip_prefix(&copy.store.root).ok()?;
        let relative = relative.to_string_lossy().replace('\\', "/");
        let entry = copy.entries.get(&relative)?;
        let stored = entry.found.kind != Kind::File || entry.blob.as_ref().is_some_and(|b| {
            std::fs::metadata(copy.store.pack_path(&b.pack)).is_ok_and(|m| b.offset.saturating_add(b.stored) <= m.len())
        });
        (stored && matches_entry(&copy.store.root, &relative, Some(entry), copy.header.time)).then_some(entry.found.kind)
    }
}
