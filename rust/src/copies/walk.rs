//! Reads a project's tree, several folders at a time, without following links.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Link,
    Folder,
    /// A folder whose contents can be made again, so they are not copied.
    LeftOut,
    /// Something that should have been copied and could not be.
    Unread,
}

impl Kind {
    pub fn letter(self) -> &'static str {
        match self {
            Kind::File => "f",
            Kind::Link => "l",
            Kind::Folder => "d",
            Kind::LeftOut => "s",
            Kind::Unread => "x",
        }
    }

    pub fn from_letter(letter: &str) -> Option<Kind> {
        [Kind::File, Kind::Link, Kind::Folder, Kind::LeftOut, Kind::Unread].into_iter().find(|k| k.letter() == letter)
    }
}

#[derive(Clone, Debug)]
pub struct Found {
    /// Relative to the project, with `/` on every system.
    pub path: String,
    pub kind: Kind,
    pub size: u64,
    pub mtime: i64,
    /// Unix change time and inode, which catch an edit that puts the old size and time back. 0 on Windows.
    pub ctime: i64,
    pub inode: u64,
    pub mode: u32,
    /// Where a link points, or why something was not read.
    pub note: String,
}

impl Found {
    pub fn new(path: String, kind: Kind) -> Found {
        Found { path, kind, size: 0, mtime: 0, ctime: 0, inode: 0, mode: 0, note: String::new() }
    }
}

pub fn modified(meta: &Metadata) -> i64 {
    meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i64)
}

pub fn stat(path: String, kind: Kind, meta: &Metadata) -> Found {
    let mut found = Found::new(path, kind);
    found.size = meta.len();
    found.mtime = modified(meta);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        found.ctime = meta.ctime().saturating_mul(1_000_000_000).saturating_add(meta.ctime_nsec());
        found.inode = meta.ino();
        found.mode = meta.mode() & 0o7777;
    }
    #[cfg(windows)]
    {
        found.mode = u32::from(meta.permissions().readonly());
    }
    found
}

/// Folders that tools make again from other files. Only these are left out, never the folder around them.
fn recreatable(name: &str, parent: &str, in_cargo_target: bool) -> bool {
    matches!(name, "node_modules" | "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache")
        // Installed Python packages sit in lib/python3.x/ or, on Windows, Lib/. Anywhere else the name is the user's.
        || (matches!(name, "site-packages" | "dist-packages") && (parent.eq_ignore_ascii_case("lib") || parent.starts_with("python")))
        || (in_cargo_target && matches!(name, "deps" | "incremental" | "build" | ".fingerprint"))
}

struct Queue {
    folders: Vec<(PathBuf, String, bool)>,
    busy: usize,
}

struct Walk<'a> {
    skip: &'a Path,
    max_files: usize,
    queue: Mutex<Queue>,
    ready: Condvar,
    found: Mutex<(Vec<Found>, usize, bool)>,
}

impl Walk<'_> {
    fn folder(&self, dir: &Path, prefix: &str, mut in_cargo: bool) -> (Vec<Found>, Vec<(PathBuf, String, bool)>) {
        let (mut found, mut below) = (vec![], vec![]);
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries.collect::<Vec<_>>(),
            Err(e) => {
                let mut unread = Found::new(prefix.trim_end_matches('/').to_string(), Kind::Unread);
                unread.note = e.to_string();
                return (vec![unread], below);
            }
        };
        in_cargo = in_cargo || entries.iter().flatten().any(|e| e.file_name() == ".rustc_info.json");
        for entry in entries {
            let Ok(entry) = entry else {
                let mut unread = Found::new(prefix.trim_end_matches('/').to_string(), Kind::Unread);
                unread.note = "part of this folder could not be listed".into();
                found.push(unread);
                continue;
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                let mut unread = Found::new(format!("{prefix}{}", name.to_string_lossy()), Kind::Unread);
                unread.note = "the name is not valid text".into();
                found.push(unread);
                continue;
            };
            let path = format!("{prefix}{name}");
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(e) => {
                    let mut unread = Found::new(path, Kind::Unread);
                    unread.note = e.to_string();
                    found.push(unread);
                    continue;
                }
            };
            let kind = meta.file_type();
            if kind.is_symlink() {
                let mut link = stat(path, Kind::Link, &meta);
                link.note = std::fs::read_link(entry.path()).map(|t| t.to_string_lossy().into_owned()).unwrap_or_default();
                found.push(link);
            } else if kind.is_dir() {
                if entry.path() == self.skip {
                    continue;
                }
                if recreatable(name, prefix.trim_end_matches('/').rsplit('/').next().unwrap_or(""), in_cargo) {
                    found.push(Found::new(path, Kind::LeftOut));
                } else {
                    found.push(stat(path.clone(), Kind::Folder, &meta));
                    below.push((entry.path(), format!("{path}/"), in_cargo));
                }
            } else if kind.is_file() {
                found.push(stat(path, Kind::File, &meta));
            }
            // Sockets and pipes hold nothing to copy.
        }
        (found, below)
    }

    fn work(&self) {
        loop {
            let (dir, prefix, in_cargo) = {
                let mut queue = self.queue.lock().unwrap();
                loop {
                    if let Some(next) = queue.folders.pop() {
                        queue.busy += 1;
                        break next;
                    }
                    if queue.busy == 0 {
                        self.ready.notify_all();
                        return;
                    }
                    queue = self.ready.wait(queue).unwrap();
                }
            };
            let (found, below) = self.folder(&dir, &prefix, in_cargo);
            let full = {
                let mut all = self.found.lock().unwrap();
                all.1 += found.iter().filter(|f| matches!(f.kind, Kind::File | Kind::Link)).count();
                all.0.extend(found);
                all.2 |= all.1 > self.max_files;
                all.2
            };
            let mut queue = self.queue.lock().unwrap();
            queue.busy -= 1;
            if full {
                queue.folders.clear();
            } else {
                queue.folders.extend(below);
            }
            self.ready.notify_all();
        }
    }
}

pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(4, std::num::NonZero::get).clamp(2, 8)
}

/// Everything in `root` but `skip`, sorted by path. `true` if it stopped at `max_files`.
pub fn walk(root: &Path, skip: &Path, max_files: usize) -> (Vec<Found>, bool) {
    let walk = Walk {
        skip,
        max_files,
        queue: Mutex::new(Queue { folders: vec![(root.to_path_buf(), String::new(), false)], busy: 0 }),
        ready: Condvar::new(),
        found: Mutex::new((vec![], 0, false)),
    };
    std::thread::scope(|scope| {
        for _ in 0..threads() {
            scope.spawn(|| walk.work());
        }
    });
    let (mut found, _, full) = walk.found.into_inner().unwrap();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    (found, full)
}
