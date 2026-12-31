//! What changed since a copy, and putting it back.

use super::store::{hex, inside, Entry, Header, Store};
use super::walk::{self, Kind};
use super::Limits;
use crate::home;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    Deleted,
    Changed,
    Added,
}

impl Change {
    pub fn word(self) -> &'static str {
        match self {
            Change::Deleted => "deleted",
            Change::Changed => "changed",
            Change::Added => "added",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub path: String,
    pub change: Change,
    /// The copy holds what was there, so it can be put back. Removing an added file needs nothing saved.
    pub saved: bool,
    /// Changed after the task ended, so it may be the user's own work. `None` when the end was not seen.
    pub edited_after: Option<bool>,
    pub note: String,
    pub kind: Kind,
    before: Option<Entry>,
}

impl Item {
    /// Putting this back could overwrite work done since by someone else.
    pub fn needs_force(&self) -> bool {
        match self.edited_after {
            Some(edited) => edited,
            // Writing a missing file overwrites nothing.
            None => self.change != Change::Deleted,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({"path": self.path, "change": self.change.word(), "saved": self.saved, "edited_after_task": self.edited_after, "note": self.note})
    }
}

pub struct Changes {
    pub base: Header,
    /// The copy taken when the task ended, if one was.
    pub end: Option<Header>,
    pub items: Vec<Item>,
    /// Half-written files that a restore which was stopped left behind.
    pub leftovers: Vec<String>,
    /// The folders that were there before.
    pub folders: Vec<String>,
}

/// The copy asked for, or the one before the latest task.
pub fn find(store: &Store, id: Option<&str>) -> Result<Header, String> {
    let all = store.headers();
    let found = match id {
        Some(id) => all.into_iter().find(|h| h.id == id),
        None => all.into_iter().rev().find(|h| matches!(h.reason.as_str(), "prompt" | "manual")),
    };
    found.ok_or_else(|| match id {
        Some(id) => format!("there is no copy {id} of {}", store.root.display()),
        None => format!("there are no copies of {}", store.root.display()),
    })
}

/// The copy that shows how the task that started at `base` left things. Only an end that was seen counts:
/// the next prompt's copy may already hold the user's own edits.
fn end_of(headers: &[Header], base: &Header) -> Option<Header> {
    if base.session.is_empty() {
        return None;
    }
    let later = headers.iter().filter(|h| h.id > base.id && h.session == base.session);
    later.take_while(|h| h.reason != "prompt").find(|h| matches!(h.reason.as_str(), "stop" | "after-restore")).cloned()
}

fn hash_file(path: &Path, max: u64) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).ok()?;
    Some(hex(&hasher.finalize()))
}

/// A file being written by a restore. It is ours, not part of the project.
fn leftover(path: &str) -> bool {
    path.rsplit_once(".roguestop-restore-").is_some_and(|(_, pid)| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
}

/// What is at `path`, not following a link anywhere on the way: under a folder that has become a link,
/// nothing of the project is there.
fn look(root: &Path, path: &str) -> Option<std::fs::Metadata> {
    if parent(path).any(|folder| !std::fs::symlink_metadata(root.join(folder)).is_ok_and(|m| m.is_dir())) {
        return None;
    }
    std::fs::symlink_metadata(root.join(path)).ok()
}

/// Is what is at `path` now what `entry` recorded?
pub(super) fn matches_entry(root: &Path, path: &str, entry: Option<&Entry>, taken: u64) -> bool {
    let full = root.join(path);
    let Some(meta) = look(root, path) else { return entry.is_none() };
    let Some(entry) = entry else { return false };
    let was = &entry.found;
    let permissions = |kind| walk::stat(String::new(), kind, &meta).mode;
    if matches!(was.kind, Kind::File | Kind::Folder) && meta.is_dir() == (was.kind == Kind::Folder) && permissions(was.kind) != was.mode {
        return false;
    }
    match was.kind {
        Kind::File if meta.is_file() => {
            if meta.len() != was.size {
                return false;
            }
            let now = walk::stat(String::new(), Kind::File, &meta);
            let settled = was.mtime < (taken as i64 - 2000).saturating_mul(1_000_000);
            if settled && (now.mtime, now.ctime, now.inode) == (was.mtime, was.ctime, was.inode) {
                return true;
            }
            entry.blob.as_ref().is_some_and(|b| hash_file(&full, was.size).as_deref() == Some(b.hash.as_str()))
        }
        Kind::Link if meta.file_type().is_symlink() => std::fs::read_link(&full).is_ok_and(|t| t.to_string_lossy() == was.note),
        Kind::Folder | Kind::LeftOut => meta.is_dir(),
        // Never read, so only its size and time can be compared.
        Kind::Unread => {
            let now = walk::stat(String::new(), Kind::Unread, &meta);
            was.size == 0 && was.mtime == 0 || (now.size, now.mtime) == (was.size, was.mtime)
        }
        _ => false,
    }
}

fn parent(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(i, _)| &path[..i])
}

/// Those of `paths` that are not as they were in copy `id`.
pub fn not_as_before(store: &Store, id: &str, paths: &[String]) -> Result<Vec<String>, String> {
    let base = find(store, Some(id))?;
    let before = store.entries(&base).map_err(|e| format!("that copy could not be read ({e})"))?;
    let by_path: HashMap<&str, &Entry> = before.iter().map(|e| (e.found.path.as_str(), e)).collect();
    Ok(paths.iter().filter(|p| !matches_entry(&store.root, p, by_path.get(p.as_str()).copied(), base.time)).cloned().collect())
}

/// What has been put back since copy `id` was taken.
pub fn restored_since(store: &Store, id: &str) -> HashSet<String> {
    let log = std::fs::read_to_string(store.dir.join("restores.jsonl")).unwrap_or_default();
    log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v.get("before").and_then(Value::as_str).is_some_and(|before| before > id))
        .filter_map(|v| v.get("paths").and_then(Value::as_array).cloned()).flatten()
        .filter_map(|p| p.as_str().map(String::from)).collect()
}

pub fn changes(store: &Store, id: Option<&str>, limits: &Limits) -> Result<Changes, String> {
    let base = find(store, id)?;
    let fail = |e: std::io::Error| format!("that copy could not be read ({e})");
    let before = store.entries(&base).map_err(fail)?;
    let end = end_of(&store.headers(), &base);
    let after: Option<HashMap<String, Entry>> = match &end {
        Some(end) => Some(store.entries(end).map_err(fail)?.into_iter().map(|e| (e.found.path.clone(), e)).collect()),
        None => None,
    };
    let end_time = end.as_ref().map_or(0, |e| e.time);
    let (now, _) = walk::walk(&store.root, &home::real(&home::home()), limits.max_files);

    let mut items = BTreeMap::new();
    let mut add = |path: &str, change: Change, saved: bool, note: String, entry: Option<&Entry>| {
        let edited_after = after.as_ref().map(|a| !matches_entry(&store.root, path, a.get(path), end_time));
        let kind = entry.map_or(Kind::File, |e| e.found.kind);
        items.insert(path.to_string(), Item { path: path.into(), change, saved, edited_after, note, kind, before: entry.cloned() });
    };
    // Folders that held something: putting a file back makes them again, so they are not listed.
    let filled: HashSet<&str> = before.iter().flat_map(|e| parent(&e.found.path)).collect();
    for entry in &before {
        let was = &entry.found;
        if !inside(&was.path) {
            continue;
        }
        let exists = look(&store.root, &was.path).is_some();
        if matches_entry(&store.root, &was.path, Some(entry), base.time) || (!exists && was.kind == Kind::Folder && filled.contains(was.path.as_str())) {
            continue;
        }
        let change = if exists { Change::Changed } else { Change::Deleted };
        match was.kind {
            Kind::File => add(&was.path, change, entry.blob.is_some(), String::new(), Some(entry)),
            Kind::Link | Kind::Folder => add(&was.path, change, true, String::new(), Some(entry)),
            Kind::LeftOut if !exists => add(&was.path, change, false, "not copied, because it can be installed or built again".into(), Some(entry)),
            Kind::Unread => add(&was.path, change, false, format!("not copied: {}", was.note), Some(entry)),
            Kind::LeftOut => {}
        }
    }
    // What the copy could not look into may look new only because it was not listed.
    let known: HashSet<&str> = before.iter().map(|e| e.found.path.as_str()).collect();
    let blind: HashSet<&str> = before.iter().filter(|e| e.found.kind == Kind::Unread).map(|e| e.found.path.as_str()).collect();
    let leftovers = now.iter().filter(|f| f.kind == Kind::File && leftover(&f.path) && !known.contains(f.path.as_str())).map(|f| f.path.clone()).collect();
    if !base.cut && !blind.contains("") {
        for found in &now {
            let path = found.path.as_str();
            if matches!(found.kind, Kind::File | Kind::Link) && !known.contains(path) && !leftover(path) && !parent(path).any(|p| blind.contains(p)) {
                add(path, Change::Added, true, String::new(), None);
            }
        }
    }
    let folders = before.iter().filter(|e| e.found.kind == Kind::Folder).map(|e| e.found.path.clone()).collect();
    Ok(Changes { base, end, items: items.into_values().collect(), leftovers, folders })
}

#[derive(Default)]
pub struct Request {
    /// Files or folders; empty means everything.
    pub paths: Vec<String>,
    pub force: bool,
    pub remove_added: bool,
    pub git: bool,
    pub dry_run: bool,
}

#[derive(Default)]
pub struct Outcome {
    /// The copy taken just before restoring: restoring it undoes the restore.
    pub undo_id: String,
    pub restored: Vec<String>,
    pub removed: Vec<String>,
    /// Left as it is by choice: `--force`, `--remove-added` or `--git` would change that.
    pub skipped: Vec<(String, String)>,
    /// Could not be put back.
    pub failed: Vec<(String, String)>,
    /// What the copy never held, so nothing is known about it.
    pub not_saved: Vec<String>,
    /// Lines of the list that `undo` was asked for and that are back already.
    pub already: Vec<usize>,
}

fn selected(path: &str, wanted: &[String]) -> bool {
    wanted.is_empty() || wanted.iter().any(|w| path == w || path.strip_prefix(w.as_str()).is_some_and(|rest| rest.starts_with('/')))
}

/// `path` under `root`, refusing to go through a link, which could lead out of the project.
fn target(root: &Path, path: &str) -> Result<PathBuf, String> {
    for folder in parent(path) {
        match std::fs::symlink_metadata(root.join(folder)) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(format!("{folder} is now a link or a file, not a folder")),
            Err(_) => break,
        }
    }
    Ok(root.join(path))
}

fn write(store: &Store, to: &Path, entry: &Entry) -> Result<(), String> {
    let text = |e: std::io::Error| e.to_string();
    let was = &entry.found;
    let now = std::fs::symlink_metadata(to).ok();
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(text)?;
    }
    if was.kind == Kind::Folder {
        if now.as_ref().is_some_and(|m| !m.is_dir()) {
            std::fs::remove_file(to).map_err(text)?;
        }
        std::fs::create_dir_all(to).map_err(text)?;
        #[cfg(unix)]
        std::fs::set_permissions(to, std::os::unix::fs::PermissionsExt::from_mode(was.mode)).map_err(text)?;
        return Ok(());
    }
    if now.as_ref().is_some_and(std::fs::Metadata::is_dir) {
        std::fs::remove_dir(to).map_err(|_| "a folder with files in it is there now; add --remove-added".to_string())?;
    }
    let mut name = to.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".roguestop-restore-{}", std::process::id()));
    let temporary = to.with_file_name(name);
    let made = if was.kind == Kind::Link {
        link(&was.note, &temporary)
    } else {
        let blob = entry.blob.as_ref().ok_or("it was not copied")?;
        let data = store.read(blob).map_err(text)?;
        (|| {
            let mut file = home::private(&temporary, std::fs::OpenOptions::new().write(true).truncate(true))?;
            file.write_all(&data)?;
            if was.mtime > 0 {
                let _ = file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_nanos(was.mtime as u64));
            }
            #[cfg(unix)]
            file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(was.mode))?;
            Ok(())
        })()
    };
    let renamed = made.and_then(|()| {
        #[cfg(windows)]
        if let Ok(meta) = std::fs::metadata(to) {
            let mut permissions = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(to, permissions);
        }
        std::fs::rename(&temporary, to)
    });
    if let Err(e) = renamed {
        let _ = std::fs::remove_file(&temporary);
        // Windows says "access is denied" (5) or "used by another process" (32) for a file held open.
        let held = cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32));
        return Err(if held { "another program has it open, or it may not be changed; close it and try again".into() } else { e.to_string() });
    }
    #[cfg(windows)]
    if was.mode == 1 {
        if let Ok(meta) = std::fs::metadata(to) {
            let mut permissions = meta.permissions();
            permissions.set_readonly(true);
            let _ = std::fs::set_permissions(to, permissions);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn link(to: &str, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(to, at)
}

#[cfg(windows)]
fn link(to: &str, at: &Path) -> std::io::Result<()> {
    if at.parent().is_some_and(|p| p.join(to).is_dir()) {
        std::os::windows::fs::symlink_dir(to, at)
    } else {
        std::os::windows::fs::symlink_file(to, at)
    }
}

pub fn restore(store: &Store, id: &str, request: &Request, limits: &Limits) -> Result<Outcome, String> {
    let _lock = store.lock().map_err(|e| e.to_string())?;
    let changes = changes(store, Some(id), limits)?;
    let mut out = Outcome { not_saved: changes.base.missing.clone(), ..Outcome::default() };
    for wanted in &request.paths {
        if !changes.items.iter().any(|i| selected(&i.path, std::slice::from_ref(wanted))) {
            out.skipped.push((wanted.clone(), "nothing there has changed since that copy".into()));
        }
    }
    if !request.dry_run {
        for path in &changes.leftovers {
            let _ = std::fs::remove_file(store.root.join(path));
        }
    }
    let git_gone = std::fs::symlink_metadata(store.root.join(".git")).is_err();
    let mut wanted = vec![];
    for item in &changes.items {
        // A folder that has become a file or a link must be put back before what was in it.
        let in_the_way = item.before.as_ref().is_some_and(|e| e.found.kind == Kind::Folder)
            && look(&store.root, &item.path).is_some_and(|m| !m.is_dir())
            && request.paths.iter().any(|p| parent(p).any(|folder| folder == item.path));
        if !selected(&item.path, &request.paths) && !in_the_way {
            continue;
        }
        let in_git = item.path == ".git" || item.path.starts_with(".git/") || item.path.contains("/.git/");
        let named = request.paths.iter().any(|p| p == ".git" || p.starts_with(".git/") || p.contains("/.git"));
        if !item.saved {
            out.failed.push((item.path.clone(), item.note.clone()));
            continue;
        }
        let why = if in_git && !(request.git || named || git_gone) {
            "part of git's own records; add --git to put those back too".into()
        } else if item.change == Change::Added && !request.remove_added {
            "new since the copy; add --remove-added to remove new files".into()
        } else if item.needs_force() && !request.force {
            match item.edited_after {
                Some(_) => "edited after the task ended; add --force to overwrite your later edits".into(),
                None => "RogueStop did not see that task end, so this may be your own edit; add --force to overwrite it".into(),
            }
        } else {
            wanted.push(item);
            continue;
        };
        out.skipped.push((item.path.clone(), why));
    }
    if request.dry_run || wanted.is_empty() {
        for item in wanted {
            let list = if item.change == Change::Added { &mut out.removed } else { &mut out.restored };
            list.push(item.path.clone());
        }
        return Ok(out);
    }

    std::fs::create_dir_all(&store.root).map_err(|e| format!("the project folder could not be made again ({e})"))?;
    // A file we are not allowed to read can't be copied first. Let ourselves read it; it is replaced anyway.
    #[cfg(unix)]
    for item in &wanted {
        use std::os::unix::fs::PermissionsExt;
        if let Some(meta) = look(&store.root, &item.path).filter(|m| !m.file_type().is_symlink() && m.permissions().mode() & 0o400 == 0) {
            let mode = meta.permissions().mode() | if meta.is_dir() { 0o700 } else { 0o400 };
            let _ = std::fs::set_permissions(store.root.join(&item.path), std::fs::Permissions::from_mode(mode));
        }
    }
    // Copy what is there now first, so that this can be undone.
    let pair = format!("restore-{}", super::store::now_ms());
    let now = store.take("before-restore", &pair, limits).map_err(|e| format!("what is there now could not be copied, so nothing was changed ({e})"))?;
    let saved: HashMap<String, bool> = store.entries(&now).map_err(|e| e.to_string())?.into_iter()
        .map(|e| (e.found.path.clone(), e.blob.is_some() || matches!(e.found.kind, Kind::Link | Kind::Folder))).collect();
    out.undo_id.clone_from(&now.id);
    let folders: HashSet<String> = store.entries(&changes.base).map_err(|e| e.to_string())?.into_iter()
        .filter(|e| e.found.kind == Kind::Folder).map(|e| e.found.path).collect();
    // Removals first, deepest first, so that a file or folder can take the place of the other.
    wanted.sort_by(|a, b| (a.change != Change::Added).cmp(&(b.change != Change::Added)).then_with(|| {
        if a.change == Change::Added { b.path.cmp(&a.path) } else { a.path.cmp(&b.path) }
    }));
    for item in wanted {
        let done = target(&store.root, &item.path).and_then(|to| {
            if std::fs::symlink_metadata(&to).is_ok_and(|m| !m.is_dir()) && saved.get(&item.path) != Some(&true) {
                return Err("what is there now could not be copied first".into());
            }
            match &item.before {
                Some(entry) => write(store, &to, entry),
                None => {
                    std::fs::remove_file(&to).map_err(|e| e.to_string())?;
                    // Folders that only held new files go too.
                    for folder in parent(&item.path).collect::<Vec<_>>().into_iter().rev() {
                        if folders.contains(folder) || std::fs::remove_dir(store.root.join(folder)).is_err() {
                            break;
                        }
                    }
                    Ok(())
                }
            }
        });
        match done {
            Ok(()) if item.before.is_none() => out.removed.push(item.path.clone()),
            Ok(()) => out.restored.push(item.path.clone()),
            Err(why) => out.failed.push((item.path.clone(), why)),
        }
    }
    let _ = store.take("after-restore", &pair, limits);
    let paths: Vec<&String> = out.restored.iter().chain(&out.removed).collect();
    if !paths.is_empty() {
        // So that the list of changes can tell putting back from the agent's work.
        let _ = home::private(&store.dir.join("restores.jsonl"), std::fs::OpenOptions::new().append(true))
            .and_then(|mut log| writeln!(log, "{}", json!({"before": out.undo_id, "paths": paths})));
    }
    Ok(out)
}
