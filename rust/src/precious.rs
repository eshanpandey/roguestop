//! Losing a file that holds data: whatever the command, is one of these overwritten or deleted?
//! Port of `precious.py`.
//!
//! A database, an office document, model weights, a local or secret settings file, anything in
//! `uploads/`. It is asked about only when git can't give it back and the agent did not write it.

use crate::rules::Context;
use crate::re::is_match;
use crate::shell::marks::{active, is_glob, plain};
use crate::shell::paths::{basename, real, relpath};
use crate::undo::targets::{deleted, glob};
use crate::copies::saved::Saved;
use crate::gitstate;
use std::path::Path;

const LOOK: usize = 2000;
const ASK_GIT: usize = 6;

/// Is this path, taken from the project or home folder, one whose loss is worth a question?
pub fn data_file(relative: &str) -> bool {
    let relative = relative.replace('\\', "/");
    let name = basename(&relative);
    // A test database or a scratch copy is made to be thrown away.
    let throwaway = re!(r"(?i)(?:^|[/._-])(?:tests?|tmp|temp|cache|scratch|mock|fixtures?|samples?|examples?)(?:\n?\z|[/._-])");
    if gitstate::rebuilt(&relative) || is_match(throwaway, &relative) {
        return false;
    }
    is_match(re!(r"(?i)\.(?:db|db3|sqlite3?|mdb|docx?|xlsx?|pptx?|odt|ods|pdf|pt|pth|ckpt|safetensors|h5|onnx|gguf)\n?\z"), name)
        || is_match(re!(r"(?i)^(?:(?:secrets?|credentials)\.(?:json|ya?ml|toml)|(?:[\w.-]+\.)?local\.(?:json|ya?ml|toml|md|py))\n?\z"), name)
        || gitstate::env_file(name)
        || relative.split('/').rev().skip(1).any(|part| part == "uploads")
}

/// The files below a folder, leaving out what is rebuilt.
fn below(folder: &str) -> Vec<String> {
    let (mut looked, mut queue, mut out) = (0, vec![folder.to_string()], vec![]);
    while let Some(folder) = queue.pop().filter(|_| looked < LOOK) {
        for e in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            looked += 1;
            let name = e.file_name().to_string_lossy().into_owned();
            let path = format!("{}/{name}", folder.trim_end_matches('/'));
            match e.file_type() {
                Ok(t) if t.is_dir() && name != ".git" && !gitstate::rebuilt(&name) => queue.push(path),
                Ok(t) if t.is_file() => out.push(path),
                _ => {}
            }
        }
    }
    out
}

/// (file, "Deletes" or "Replaces") for every file on this machine that the command would destroy.
fn touched(ctx: &Context) -> Vec<(String, &'static str)> {
    let mut out = vec![];
    for path in deleted(&ctx.shell().changes, &ctx.shell_paths()) {
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            out.extend(below(&path).into_iter().map(|p| (p, "Deletes")));
        } else {
            out.push((path, "Deletes"));
        }
    }
    for (_, path) in &ctx.shell().over {
        // A `.env` file is judged where it is written (Shell::env_lost), which knows a first-run guard.
        if gitstate::env_file(basename(path)) {
            continue;
        }
        // `for f in models/*.pt; do : > "$f"; done`: every file the pattern means.
        let native = real(&plain(path)); // on Windows the list spells `C:\x` as `/c/x`
        if Path::new(&native).exists() {
            out.push((native, "Replaces"));
        } else if native.contains(['*', '?', '[']) {
            let marked: String = native.chars().map(active).collect();
            debug_assert!(marked.contains(is_glob));
            out.extend(glob(&marked).into_iter().take(LOOK).map(|p| (p, "Replaces")));
        }
    }
    out
}

/// The reason to ask before this command, or None.
pub fn judge(ctx: &Context) -> Option<String> {
    let found = ctx.shell();
    if ctx.call.cwd.as_deref().is_none_or(str::is_empty) || (found.changes.is_empty() && found.over.is_empty()) {
        return None;
    }
    let (paths, mut asked) = (ctx.shell_paths(), 0);
    let saved = Saved::new(ctx.call.cwd.as_deref().unwrap_or("."));
    for (path, verb) in touched(ctx) {
        let spelled = paths.posix(&path);
        let inside = paths.in_workspace(&spelled);
        let relative = if inside {
            relpath(&spelled, &paths.workspace)
        } else if paths.in_home(&spelled) && !paths.temp(&spelled) {
            relpath(&spelled, &paths.home)
        } else {
            continue;
        };
        let link = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_symlink());
        if !data_file(&relative) || link || !gitstate::has_content(&path, None) {
            continue;
        }
        let written = ctx.state.written.get(&path).and_then(|d| d.as_str());
        if gitstate::holds(&path, written) || (verb == "Deletes" && inside && saved.holds(&path)) {
            continue;
        }
        asked += 1;
        if gitstate::recoverable(&path) != Some(true) {
            return Some(format!("{verb} {}, a data or local settings file that git can't bring back", basename(&spelled)));
        }
        if asked >= ASK_GIT {
            break;
        }
    }
    None
}
