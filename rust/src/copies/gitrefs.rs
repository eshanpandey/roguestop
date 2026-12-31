//! Work that git alone was holding: a deleted branch or tag, a dropped stash, commits taken off a branch.
//! No file in the project need change for these, so the list of changes has to look for them.

use super::list::{shown, Line};
use super::restore::{Change, Changes};
use super::store::Store;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::process::{Command, Stdio};

fn packed(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter(|l| !l.starts_with(['#', '^'])).filter_map(|l| l.split_once(' ')).map(|(hash, name)| (name, hash))
}

fn is_hash(text: &str) -> bool {
    text.len() >= 40 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Is `old` still part of `new`'s history? `None` if git can't say.
fn kept(root: &Path, old: &str, new: &str) -> Option<bool> {
    // Only reads the history. The project's own settings must not get a program run.
    let status = Command::new("git").args(["-c", "core.fsmonitor=false", "-C"]).arg(root).args(["merge-base", "--is-ancestor", old, new])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().ok()?;
    match status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// One line for each branch, tag or stash that lost something during the task.
pub fn lines(store: &Store, changes: &Changes) -> Vec<Line> {
    if !store.root.join(".git").is_dir() {
        return vec![];
    }
    let Ok(before) = store.entries(&changes.base) else { return vec![] };
    let read = |path: &str| -> Option<String> {
        let blob = before.iter().find(|e| e.found.path == path)?.blob.as_ref()?;
        String::from_utf8(store.read(blob).ok()?).ok()
    };
    let now_packed = std::fs::read_to_string(store.root.join(".git/packed-refs")).unwrap_or_default();
    let now_packed: BTreeMap<&str, &str> = packed(&now_packed).collect();
    let old_packed = read(".git/packed-refs").unwrap_or_default();
    let mut old: BTreeMap<String, String> = packed(&old_packed).map(|(n, h)| (n.to_string(), h.to_string())).collect();
    for entry in &before {
        if let Some(name) = entry.found.path.strip_prefix(".git/").filter(|n| n.starts_with("refs/")) {
            if let Some(hash) = read(&entry.found.path) {
                old.insert(name.to_string(), hash.trim().to_string());
            }
        }
    }
    let changed: HashSet<&str> = changes.items.iter().map(|i| i.path.as_str()).collect();
    let mut out = vec![];
    for (name, was) in &old {
        let (kind, short) = if let Some(n) = name.strip_prefix("refs/heads/") {
            ("branch", n)
        } else if let Some(n) = name.strip_prefix("refs/tags/") {
            ("tag", n)
        } else if name == "refs/stash" {
            ("stash", "")
        } else {
            continue; // Copies of other computers' branches can be fetched again.
        };
        if !is_hash(was) {
            continue;
        }
        let loose = std::fs::read_to_string(store.root.join(".git").join(name)).ok().map(|t| t.trim().to_string());
        let now = loose.or_else(|| now_packed.get(name.as_str()).map(ToString::to_string));
        let (change, text) = match &now {
            None if kind == "stash" => (Change::Deleted, "the work you had set aside with git stash".to_string()),
            None => (Change::Deleted, format!("the git {kind} {}", shown(short))),
            Some(now) if now == was || !is_hash(now) || kept(&store.root, was, now) != Some(false) => continue,
            Some(_) if kind == "stash" => (Change::Changed, "some work set aside with git stash was dropped".to_string()),
            Some(_) => (Change::Changed, format!("commits were taken off the git {kind} {}", shown(short))),
        };
        let mut wanted = vec![format!(".git/{name}"), format!(".git/logs/{name}"), ".git/packed-refs".to_string()];
        // git's list of staged files goes with the commit the branch was on.
        if kind == "branch" && change == Change::Changed {
            wanted.push(".git/index".into());
        }
        let paths: Vec<String> = wanted.into_iter().filter(|p| changed.contains(p.as_str())).collect();
        if !paths.is_empty() {
            out.push(Line { change, text, paths, copy: String::new(), put_back: false });
        }
    }
    out
}
