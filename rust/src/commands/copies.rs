//! `roguestop copies`: list the automatic copies of a project, see what changed, and get files back.

use crate::copies::list::List;
use crate::copies::restore::{self, Request};
use crate::copies::store::{now_ms, Header, Store};
use crate::copies::{self, hook, Limits};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const USAGE: &str = "Usage: roguestop copies take|list|changes [ID]|restore ID (PATH...|--all)|delete (ID|--all)
  --project DIR     the folder (default: the one you are in)
  --json            machine-readable output
  undo ID NUMBERS|all   the numbered lines of the list shown after a task (--anyway: over your later edits)
  restore: --dry-run  --force (overwrite your later edits)  --remove-added  --git";

#[derive(Default)]
struct Options {
    words: Vec<String>,
    project: Option<String>,
    session: String,
    reason: String,
    json: bool,
    all: bool,
    hook: bool,
    request: Request,
}

fn options(args: &[String]) -> Option<Options> {
    let mut o = Options { reason: "manual".into(), ..Options::default() };
    let mut args = args.iter();
    let mut only_words = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            _ if only_words => o.words.push(arg.clone()),
            "--" => only_words = true,
            "--project" => o.project = Some(args.next()?.clone()),
            "--session" => o.session.clone_from(args.next()?),
            "--reason" => o.reason.clone_from(args.next()?),
            "--json" => o.json = true,
            "--all" => o.all = true,
            "--hook" => o.hook = true,
            "--force" | "--anyway" => o.request.force = true,
            "--remove-added" => o.request.remove_added = true,
            "--git" => o.request.git = true,
            "--dry-run" => o.request.dry_run = true,
            flag if flag.starts_with("--") => return None,
            _ => o.words.push(arg.clone()),
        }
    }
    Some(o)
}

fn ago(time: u64) -> String {
    match now_ms().saturating_sub(time) / 1000 {
        s if s < 90 => format!("{s} seconds ago"),
        s if s < 5400 => format!("{} minutes ago", s / 60),
        s if s < 129_600 => format!("{} hours ago", s / 3600),
        s => format!("{} days ago", s / 86_400),
    }
}

/// A path as given, relative to the project, the way the lists write it.
fn relative(root: &Path, given: &str) -> String {
    let path = PathBuf::from(given);
    let path = if path.is_absolute() {
        path.strip_prefix(root).map(Path::to_path_buf).unwrap_or(path)
    } else {
        // Relative to where the user is, if that is inside the project, else to the project.
        let here = std::env::current_dir().ok().and_then(|d| crate::home::real(&d).strip_prefix(root).map(Path::to_path_buf).ok());
        here.map_or(path.clone(), |h| h.join(&path))
    };
    path.components().filter_map(|c| match c {
        std::path::Component::CurDir => None,
        other => Some(other.as_os_str().to_string_lossy().into_owned()),
    }).collect::<Vec<_>>().join("/")
}

fn taken(header: &Header, json_output: bool) {
    if json_output {
        println!("{}", json!({"ok": header.missing.is_empty(), "copy": header.to_json()}));
        return;
    }
    let what = format!("{} files ({}), {} of them new ({} on disk)", header.files, copies::size(header.bytes), header.new_files, copies::size(header.new_bytes));
    if header.missing.is_empty() {
        println!("Saved copy {}: {what}.", header.id);
    } else {
        println!("Copy {} is INCOMPLETE: {what}. Not saved:", header.id);
        header.missing.iter().for_each(|m| println!("  {m}"));
    }
    if !header.left_out.is_empty() {
        println!("Not copied, because they can be installed or built again: {}", header.left_out.join(", "));
    }
}

/// `undo ID 2 3`: the numbered lines of the list the user was shown.
fn undo_request(store: &Store, id: &str, words: &[String], given: &Request) -> Result<Request, String> {
    let list = List::load(store, id).ok_or("there is no list of changes for that copy; use `copies changes` and `copies restore`")?;
    let all = words.iter().any(|w| w == "all");
    let mut paths = vec![];
    for (n, line) in list.lines.iter().enumerate() {
        if all || words.iter().any(|w| w.trim_end_matches([',', '.']).parse() == Ok(n + 1)) {
            paths.extend(line.paths.clone());
        }
    }
    let known = |w: &String| w == "all" || w.trim_end_matches([',', '.']).parse::<usize>().is_ok_and(|n| n >= 1 && n <= list.lines.len());
    if paths.is_empty() || !words.iter().all(known) {
        return Err(format!("say which lines of the list to undo, from 1 to {}, or all", list.lines.len()));
    }
    // Only what was on the list is touched, so removing new files among them is what was asked for.
    Ok(Request { paths, force: given.force, remove_added: true, git: true, dry_run: given.dry_run })
}

/// Exit code when the command ran, but something is not saved or could not be put back.
const INCOMPLETE: i32 = 3;

fn act(o: &Options, root: &Path) -> Result<i32, String> {
    let limits = Limits::from_env();
    let store = Store::open(root);
    let command = o.words.first().map_or("", String::as_str);
    let rest = o.words.get(1..).unwrap_or_default();
    match command {
        "take" => {
            #[cfg(debug_assertions)]
            if let Some(seconds) = crate::home::env_set("ROGUESTOP_TEST_COPY_DELAY").and_then(|v| v.parse().ok()) {
                std::thread::sleep(std::time::Duration::from_secs(seconds));
            }
            let result = copies::take(root, &o.reason, &o.session, &limits).map_err(|e| e.to_string());
            if o.hook {
                hook::finished(root, &o.session, &o.reason, &result);
            }
            let header = result?;
            taken(&header, o.json);
            if !header.missing.is_empty() && !o.hook {
                return Ok(INCOMPLETE);
            }
        }
        "list" => {
            let all: Vec<Header> = store.headers().into_iter().filter(|h| !matches!(h.reason.as_str(), "stop" | "after-restore")).collect();
            if o.json {
                let copies: Vec<Value> = all.iter().map(Header::to_json).collect();
                println!("{}", json!({"ok": true, "project": root.to_string_lossy(), "bytes_on_disk": store.used(), "copies": copies}));
            } else if all.is_empty() {
                println!("No copies of {} yet.", root.display());
            } else {
                println!("Copies of {} ({} on disk):", root.display(), copies::size(store.used()));
                for h in all.iter().rev() {
                    let partial = if h.missing.is_empty() { "" } else { "  INCOMPLETE" };
                    let why = match h.reason.as_str() {
                        "prompt" => "before a task",
                        "before-restore" => "before a restore",
                        "session" => "when the session opened",
                        _ => "by hand",
                    };
                    println!("  {}  {}, {why}: {} files{partial}", h.id, ago(h.time), h.files);
                }
            }
        }
        "changes" => {
            hook::wait_for_ends(&store);
            let found = restore::changes(&store, rest.first().map(String::as_str), &limits)?;
            if o.json {
                let items: Vec<Value> = found.items.iter().map(restore::Item::to_json).collect();
                println!("{}", json!({"ok": true, "project": root.to_string_lossy(), "copy": found.base.to_json(),
                                      "task_end_seen": found.end.is_some(), "changes": items}));
                return Ok(0);
            }
            if found.items.is_empty() {
                println!("Nothing has changed since copy {} ({}).", found.base.id, ago(found.base.time));
            } else {
                println!("Since copy {} ({}):", found.base.id, ago(found.base.time));
            }
            for item in &found.items {
                let mut notes = vec![];
                if !item.saved {
                    notes.push(format!("cannot be restored, {}", item.note));
                }
                if item.edited_after == Some(true) {
                    notes.push("edited after the task".into());
                }
                let notes = if notes.is_empty() { String::new() } else { format!("  ({})", notes.join("; ")) };
                println!("  {:8} {}{notes}", item.change.word(), item.path);
            }
            if !found.base.missing.is_empty() {
                println!("That copy is incomplete, so there may be more: {}", found.base.missing.join("; "));
            }
        }
        "restore" | "undo" => {
            let (Some(id), words) = (rest.first(), rest.get(1..).unwrap_or_default()) else { return Err(USAGE.into()) };
            let request = if command == "undo" {
                undo_request(&store, id, words, &o.request)?
            } else {
                if words.is_empty() != o.all {
                    return Err("name the files to restore, or give --all".into());
                }
                Request { paths: words.iter().map(|p| relative(root, p)).collect(), force: o.request.force, remove_added: o.request.remove_added, git: o.request.git, dry_run: o.request.dry_run }
            };
            hook::wait_for_ends(&store);
            let mut done = restore::restore(&store, id, &request, &limits)?;
            if command == "undo" {
                done.skipped.iter_mut().for_each(|(_, why)| *why = why.replace("--force", "--anyway"));
            }
            if o.json {
                let skipped: Vec<Value> = done.skipped.iter().map(|(path, why)| json!({"path": path, "why": why})).collect();
                let failed: Vec<Value> = done.failed.iter().map(|(path, why)| json!({"path": path, "why": why})).collect();
                let complete = done.failed.is_empty() && done.not_saved.is_empty();
                println!("{}", json!({"ok": complete, "dry_run": request.dry_run, "restored": done.restored, "removed": done.removed,
                                      "skipped": skipped, "failed": failed, "not_saved": done.not_saved,
                                      "undo_id": (!done.undo_id.is_empty()).then_some(&done.undo_id)}));
                return Ok(if complete { 0 } else { INCOMPLETE });
            }
            let (restored, removed) = if request.dry_run { ("Would restore", "Would remove") } else { ("Restored", "Removed") };
            done.restored.iter().for_each(|p| println!("{restored} {p}"));
            done.removed.iter().for_each(|p| println!("{removed} {p}"));
            done.skipped.iter().for_each(|(p, why)| println!("Left alone: {p} ({why})"));
            done.failed.iter().for_each(|(p, why)| println!("NOT RESTORED: {p} ({why})"));
            if !done.not_saved.is_empty() {
                println!("That copy is incomplete, so some files may be lost that are not listed here:");
                done.not_saved.iter().for_each(|m| println!("  {m}"));
            }
            if done.restored.is_empty() && done.removed.is_empty() {
                println!("Nothing was changed.");
            }
            if !done.undo_id.is_empty() {
                println!("To undo this: roguestop copies restore {} --all --remove-added", done.undo_id);
            }
            if !done.failed.is_empty() || !done.not_saved.is_empty() {
                return Ok(INCOMPLETE);
            }
        }
        "delete" => {
            let _lock = store.dir.is_dir().then(|| store.lock()).transpose().map_err(|e| e.to_string())?;
            if o.all && rest.is_empty() {
                if store.dir.is_dir() {
                    std::fs::remove_dir_all(&store.dir).map_err(|e| e.to_string())?;
                }
            } else {
                let id = rest.first().filter(|_| !o.all).ok_or(USAGE)?;
                let mut keep = store.headers();
                let before = keep.len();
                keep.retain(|h| &h.id != id);
                if keep.len() == before {
                    return Err(format!("there is no copy {id}"));
                }
                store.drop_all_but(&keep);
            }
            if o.json {
                println!("{}", json!({"ok": true}));
            } else {
                println!("Deleted.");
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(0)
}

pub fn run(args: &[String]) -> i32 {
    let Some(o) = options(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| ".".into());
    let result = copies::project(o.project.as_deref(), &cwd).and_then(|root| act(&o, &root));
    match result {
        Ok(code) => code,
        Err(why) => {
            if o.json {
                println!("{}", json!({"ok": false, "error": why}));
            } else {
                eprintln!("roguestop: {why}");
            }
            1
        }
    }
}
