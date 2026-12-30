//! Which files on this machine a delete in a command stands for. Port of the part of `undo/targets.py`
//! that `precious.rs` needs; git, moves, copies and archives come with W8.

use crate::shell::interp::Change;
use crate::shell::marks::{is_glob, is_unknown, plain, US};
use crate::shell::paths::{fnmatch, Paths};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

const MAX_MATCHES: usize = 2000;
const FIND_ENTRIES: usize = 20_000;
const FIND_TIME: Duration = Duration::from_millis(300);

/// Every file and folder that the deletes among `changes` would take.
pub fn deleted(changes: &[(Change, Vec<Option<String>>)], paths: &Paths) -> Vec<String> {
    let mut out = Found { seen: HashSet::new(), paths: vec![] };
    for (change, cwds) in changes {
        let nowhere = [None];
        for cwd in if cwds.is_empty() { &nowhere[..] } else { cwds } {
            match change {
                Change::Delete { path, recursive } => {
                    // "whatever the search finds in there" is taken as all of it
                    let below = path.strip_suffix(US).filter(|p| p.ends_with('/'));
                    let spelled = below.map_or(path.as_str(), |b| if b == "/" { b } else { &b[..b.len() - 1] });
                    for p in expand(paths, spelled, cwd.as_deref()) {
                        // `rm dir` without -r fails and loses nothing. On Windows `del dir` empties it.
                        let folder = std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir());
                        if *recursive || below.is_some() || cfg!(windows) || !folder {
                            out.add(paths, p);
                        }
                    }
                }
                Change::Find { roots, names } => find(&mut out, paths, roots, names, cwd.as_deref()),
                _ => {}
            }
        }
    }
    out.paths
}

struct Found {
    seen: HashSet<String>,
    paths: Vec<String>,
}

impl Found {
    fn add(&mut self, paths: &Paths, path: String) {
        let spelled = path.replace('\\', "/");
        if paths.temp(&spelled) && !paths.in_workspace(&spelled) {
            return; // scratch files
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else { return };
        let kind = meta.file_type();
        if (kind.is_file() || kind.is_dir() || kind.is_symlink()) && self.seen.insert(path.clone()) {
            self.paths.push(path); // not /dev/null
        }
    }
}

/// What under `roots` matches every `-name`.
fn find(out: &mut Found, paths: &Paths, roots: &[String], names: &[String], cwd: Option<&str>) {
    let mut queue: VecDeque<String> = roots.iter().flat_map(|r| expand(paths, r, cwd)).collect();
    let (mut looked, start) = (0, Instant::now());
    while let Some(folder) = queue.pop_front() {
        for e in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            looked += 1;
            if looked > FIND_ENTRIES || start.elapsed() > FIND_TIME {
                return;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let path = format!("{}/{name}", folder.trim_end_matches('/'));
            if names.iter().all(|n| matches(&name, n)) {
                out.add(paths, path);
            } else if name != "node_modules" && e.file_type().is_ok_and(|t| t.is_dir()) {
                queue.push_back(path);
            }
        }
    }
}

fn matches(name: &str, pattern: &str) -> bool {
    if cfg!(windows) { fnmatch(&name.to_lowercase(), &pattern.to_lowercase()) } else { fnmatch(name, pattern) }
}

/// The interpreter's `/c/x` spelling as this system's path. None if it names nothing here.
fn native(path: &str) -> Option<String> {
    if !cfg!(windows) {
        return Some(path.into());
    }
    let mut chars = path.strip_prefix('/')?.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    let rest = chars.as_str();
    let rest = if rest.is_empty() { "/" } else { rest };
    rest.starts_with('/').then(|| format!("{}:{rest}", drive.to_ascii_uppercase()))
}

/// The files on this machine that `spelled` stands for.
fn expand(paths: &Paths, spelled: &str, cwd: Option<&str>) -> Vec<String> {
    if spelled.is_empty() || spelled.contains(is_unknown) {
        return vec![];
    }
    let Some(full) = paths.resolve(spelled, cwd).and_then(|f| native(&f)) else { return vec![] };
    if !full.contains(is_glob) {
        return vec![plain(&full)];
    }
    glob(&full)
}

/// Like the shell: `*` skips dot files (not on Windows) and never crosses a folder. Only marked wildcards
/// count; a plain `*` in the text is a star.
pub fn glob(pattern: &str) -> Vec<String> {
    let mut parts = pattern.split('/');
    let mut found = vec![format!("{}/", parts.next().unwrap_or(""))];
    for part in parts {
        let mut next = vec![];
        if !part.contains(is_glob) {
            let part = plain(part);
            next.extend(found.iter().map(|f| join(f, &part)).filter(|p| std::fs::symlink_metadata(p).is_ok()));
        } else {
            let pattern: String = part.chars().map(|c| match c {
                c if is_glob(c) => plain(&c.to_string()),
                '*' | '?' | '[' => format!("[{c}]"),
                c => c.to_string(),
            }).collect();
            for folder in &found {
                for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if (cfg!(windows) || pattern.starts_with('.') || !name.starts_with('.')) && matches(&name, &pattern) {
                        next.push(join(folder, &name));
                    }
                }
            }
            next.truncate(MAX_MATCHES);
        }
        found = next;
    }
    found
}

fn join(folder: &str, name: &str) -> String {
    if folder.ends_with('/') || name.is_empty() { format!("{folder}{name}") } else { format!("{folder}/{name}") }
}

