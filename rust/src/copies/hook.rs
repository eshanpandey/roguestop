//! Copies from the agent's hooks: start one when a prompt is sent, hold the agent's first change until it
//! is done, take another when the agent stops, and say plainly when a copy is missing something.

use super::gitrefs;
use super::list::{self, List};
use super::restore;
use super::store::{hex, Store};
use super::Limits;
use crate::home;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Seconds a tool call waits for a copy. The hook as a whole has 6.
const WAIT: f64 = 4.0;
const UNFINISHED: &str = "RogueStop's copy of your project is not finished, so a change made now may not be recoverable";

fn wait_for() -> Duration {
    let set = home::env_set("ROGUESTOP_COPY_WAIT").and_then(|v| v.trim().parse::<f64>().ok()).filter(|s| *s >= 0.0);
    Duration::from_secs_f64(set.map_or(WAIT, |s| s.min(5.0)))
}

fn key(session: &str) -> String {
    hex(&Sha256::digest(session.as_bytes())[..8])
}

fn file(store: &Store, what: &str, session: &str) -> PathBuf {
    store.dir.join(format!("{what}-{}", key(session)))
}

fn put(path: &Path, text: &str) -> std::io::Result<()> {
    home::private(path, std::fs::OpenOptions::new().write(true).truncate(true))?.write_all(text.as_bytes())
}

/// Stop processes started from here from holding the agent's pipes open, which would make it wait for them.
pub fn keep_pipes_private() {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        extern "system" {
            fn GetStdHandle(which: u32) -> *mut c_void;
            fn SetHandleInformation(handle: *mut c_void, mask: u32, flags: u32) -> i32;
        }
        const INHERIT: u32 = 1;
        for which in [-10_i32, -11, -12] {
            // SAFETY: both calls accept any value, and fail harmlessly on one that is not a handle.
            unsafe {
                SetHandleInformation(GetStdHandle(which as u32), INHERIT, 0);
            }
        }
    }
}

/// Run `roguestop copies take` on its own, so that it goes on after the hook has answered.
fn detached(root: &Path, session: &str, reason: &str) -> std::io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command.args(["copies", "take", "--project"]).arg(root).args(["--session", session, "--reason", reason, "--hook"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0000_0008 | 0x0000_0200);
    keep_pipes_private();
    command.spawn().map(drop)
}

/// Claude Code names the folder it was started in, so this stays the same when the agent's folder moves.
fn project(cwd: Option<&str>) -> Result<PathBuf, String> {
    super::project(None, Path::new(cwd.unwrap_or(".")))
}

/// When a session opens. The first copy of a large project takes many seconds, so it starts before the
/// first prompt is written; the copy at the prompt then only has what changed since.
pub fn on_open(cwd: Option<&str>, session: &str) -> Option<String> {
    let root = project(cwd).ok()?;
    let started = Store::open(&root).create().and_then(|()| detached(&root, session, "session"));
    started.err().map(|e| format!("RogueStop could not start copying your project: {e}"))
}

/// On a prompt. Returns something to tell the user, if anything.
pub fn before_task(cwd: Option<&str>, session: &str) -> Option<String> {
    let root = match project(cwd) {
        Ok(root) => root,
        Err(why) => return once(&home::home().join("copies"), "refused", session, &format!("RogueStop is not keeping copies here: {why}")),
    };
    let store = Store::open(&root);
    let started = store.create().and_then(|()| {
        let _ = std::fs::remove_file(file(&store, "overran", session));
        put(&file(&store, "pending", session), "")?;
        detached(&root, session, "prompt")
    });
    started.err().map(|e| {
        let _ = std::fs::remove_file(file(&store, "pending", session));
        format!("RogueStop could not copy your project before this task: {e}")
    })
}

/// When the agent stops, to tell its changes from the user's later ones.
pub fn after_task(cwd: Option<&str>, session: &str) -> Option<String> {
    let root = project(cwd).ok()?;
    let store = Store::open(&root);
    // Without a copy from before the task there is nothing to compare.
    if !store.dir.join("snaps").is_dir() {
        return None;
    }
    let ending = file(&store, "ending", session);
    let _ = std::fs::remove_file(file(&store, "fresh", session));
    if let Err(e) = put(&ending, "").and_then(|()| detached(&root, session, "stop")) {
        let _ = std::fs::remove_file(&ending);
        return Some(format!("RogueStop could not record how this task ended: {e}"));
    }
    let until = Instant::now() + wait_for();
    while ending.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    // Not ready: it is shown with the next prompt instead.
    // Only a list that this turn made or changed is shown again.
    file(&store, "fresh", session).exists().then(|| show(&store, session, "shown")).flatten()
}

/// The list of the last task's changes, if it has not been given to this audience yet.
fn show(store: &Store, session: &str, audience: &str) -> Option<String> {
    let copy = std::fs::read_to_string(file(store, "last", session)).ok()?;
    let list = List::load(store, &copy)?;
    once(&store.dir, audience, session, &list.text())?;
    Some(match audience {
        "shown" => list.text(),
        _ => {
            let program = std::env::current_exe().map_or_else(|_| "roguestop".into(), |p| p.to_string_lossy().into_owned());
            list.for_agent(&program, &store.root.to_string_lossy())
        }
    })
}

/// With a prompt: what to tell the user that they have not seen, and what to tell the agent.
pub fn last_list(cwd: Option<&str>, session: &str) -> (Option<String>, Option<String>) {
    let Ok(root) = project(cwd) else { return (None, None) };
    let store = Store::open(&root);
    (show(&store, session, "shown"), show(&store, session, "agent"))
}

/// Called by the copy taken when the agent stops: write down what the task changed.
fn write_list(store: &Store, session: &str) {
    // A message sent while the agent works takes a copy too. The task began with the first prompt
    // since the agent last stopped, not with the latest.
    let own: Vec<_> = store.headers().into_iter().filter(|h| h.session == session).collect();
    let Some((_, earlier)) = own.split_last() else { return };
    let since = earlier.iter().rposition(|h| h.reason == "stop").map_or(0, |i| i + 1);
    let Some(task) = own[since..].iter().find(|h| h.reason == "prompt") else { return };
    let Ok(changes) = restore::changes(store, Some(&task.id), &Limits::from_env()) else { return };
    let list = list::build(&changes, gitrefs::lines(store, &changes), &|folder| store.root.join(folder).is_dir());
    // Putting things back is not a new task: the list the user read keeps its numbers, and only what
    // the agent changed besides gets lines of its own.
    let restored = restore::restored_since(store, &task.id);
    let earlier = std::fs::read_to_string(file(store, "last", session)).ok().and_then(|id| List::load(store, &id));
    let list = match earlier {
        Some(mut earlier) if !restored.is_empty() => {
            let mut changes = changes;
            let listed: HashSet<&String> = earlier.lines.iter().flat_map(|l| &l.paths).collect();
            changes.items.retain(|i| !restored.contains(&i.path) && !listed.contains(&i.path));
            let mut later = list::build(&changes, gitrefs::lines(store, &changes), &|folder| store.root.join(folder).is_dir());
            later.incomplete = false;
            earlier.add(later);
            earlier.refresh(store);
            earlier
        }
        _ => list,
    };
    if !list.is_empty() && list.save(store).is_ok() {
        let _ = put(&file(store, "last", session), &list.copy);
        let _ = put(&file(store, "fresh", session), "");
    }
}

/// A task's last copy may still be on its way when the user asks what changed. Wait for it, so that the
/// answer is not "that task's end was not seen". One that has taken a minute is not coming.
pub fn wait_for_ends(store: &Store) {
    let until = Instant::now() + Duration::from_secs(30);
    let coming = || std::fs::read_dir(&store.dir).into_iter().flatten().flatten().any(|f| {
        f.file_name().to_string_lossy().starts_with("ending-")
            && f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().map_or(true, |a| a < Duration::from_secs(60)))
    });
    while coming() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn reads_only(tool: &str) -> bool {
    matches!(tool, "Read" | "Grep" | "Glob" | "LS" | "NotebookRead" | "TodoWrite" | "WebFetch" | "WebSearch" | "Task" | "Agent")
}

/// Before a tool call that may change files: wait for the copy, and report what is wrong with it.
pub fn before_change(cwd: Option<&str>, session: &str, tool: &str) -> Option<String> {
    if reads_only(tool) {
        return None;
    }
    let store = Store::open(&project(cwd).ok()?);
    let pending = file(&store, "pending", session);
    let until = Instant::now() + wait_for();
    while let Ok(marker) = std::fs::metadata(&pending) {
        let old = marker.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(10));
        // The copier holds the store's lock while it works, so an old marker with a free lock is a dead copier.
        if old && std::fs::File::open(store.dir.join("lock")).is_ok_and(|f| f.try_lock().is_ok()) {
            let _ = std::fs::remove_file(&pending);
            return Some("RogueStop's copy of your project before this task did not finish, so changes may not be recoverable".into());
        }
        if Instant::now() >= until {
            let overran = file(&store, "overran", session);
            let told = overran.exists();
            let _ = put(&overran, "");
            return (!told).then(|| UNFINISHED.into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let result = file(&store, "result", session);
    let report: Value = serde_json::from_str(&std::fs::read_to_string(&result).ok()?).ok()?;
    let _ = std::fs::remove_file(&result);
    let message = report.get("message").and_then(Value::as_str)?;
    once(&store.dir, "told", session, message)
}

/// `message`, unless it was the last thing said under this name.
fn once(folder: &Path, what: &str, session: &str, message: &str) -> Option<String> {
    let seen = folder.join(format!("{what}-{}", key(session)));
    if std::fs::read_to_string(&seen).is_ok_and(|old| old == message) {
        return None;
    }
    let _ = home::ensure_home(folder).and_then(|()| put(&seen, message));
    Some(message.into())
}

/// Called by the copier when it is done, successfully or not.
pub fn finished(root: &Path, session: &str, reason: &str, result: &Result<super::store::Header, String>) {
    let store = Store::open(root);
    if reason == "stop" {
        write_list(&store, session);
        let _ = std::fs::remove_file(file(&store, "ending", session));
    }
    if reason != "prompt" {
        return;
    }
    let overran = file(&store, "overran", session).exists();
    let message = match result {
        Err(e) => Some(format!("RogueStop could not copy your project before this task: {e}")),
        Ok(header) if !header.missing.is_empty() => {
            let shown: Vec<&str> = header.missing.iter().take(3).map(String::as_str).collect();
            let more = if header.missing.len() > 3 { "; and more" } else { "" };
            Some(format!("RogueStop's copy of your project is incomplete ({}{more})", shown.join("; ")))
        }
        Ok(_) if overran => Some("RogueStop's copy finished after the agent had started, so it may not show how things were before".into()),
        Ok(_) => None,
    };
    if let Some(message) = message {
        let _ = put(&file(&store, "result", session), &json!({"message": message}).to_string());
    }
    let _ = std::fs::remove_file(file(&store, "pending", session));
}
