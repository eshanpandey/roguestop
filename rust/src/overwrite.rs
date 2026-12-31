//! A write tool putting new text over a file whose content would then be gone for good. Port of `overwrite.py`.
//!
//! Agents rewrite files all day, so few are asked about: `.env` files and other data (see precious.rs),
//! files of the user's outside the project, and any file that would be left empty. For these it takes all of the
//! following: most of the content disappears, git can't give it back, and the agent did not write it itself in
//! this session.

use crate::models::ToolCall;
use crate::re::is_match;
use crate::rules::{kinds, Context};
use crate::shell::paths::{basename, real, relpath};
use crate::state::SessionState;
use crate::{gitstate, precious};
use serde_json::Value;
use std::collections::HashMap;

/// More than this share of the old lines disappears.
const MOST: f64 = 0.5;
const MAX_READ: u64 = 2_000_000;
const MAX_REMEMBERED: usize = 500;

fn edits(call: &ToolCall) -> bool {
    is_match(re!(r"(?i)edit|str_replace|patch"), &call.tool)
}

fn path_of(call: &ToolCall) -> Option<String> {
    let given = ["file_path", "path", "filename", "target_file"].iter().find_map(|k| call.str_arg(k).filter(|v| !v.is_empty()))?;
    let given = crate::rules::expand_user(given.strip_prefix("file://").unwrap_or(given));
    let folder = call.cwd.clone().filter(|c| !c.is_empty()).map(Into::into).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    Some(real(&folder.join(given).to_string_lossy()))
}

/// What a call that replaces a whole file would put there; None for every other call.
pub fn new_content(call: &ToolCall) -> Option<&str> {
    let creates = call.str_arg("command") == Some("create"); // str_replace_based_edit_tool
    if !creates && (!is_match(re!(r"(?i)write|create_file|save_file"), &call.tool) || call.args.contains_key("command")) {
        return None;
    }
    call.str_arg("content").or_else(|| call.str_arg("file_text"))
}

fn size(path: &str) -> Option<u64> {
    std::fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len())
}

fn read(path: &str) -> Option<String> {
    size(path).filter(|n| *n <= MAX_READ)?;
    Some(String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned())
}

/// What Python's `strip` takes off.
fn blank(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

/// How often each line is in a text, not counting empty ones.
fn pieces(text: &str) -> HashMap<&str, usize> {
    // Where Python ends a line.
    let ends = |c: char| matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
    let mut out = HashMap::new();
    for line in text.split(ends) {
        // A one-line JSON or minified file is compared piece by piece.
        let long = line.chars().nth(300).is_some();
        for piece in line.split_inclusive(|c| long && matches!(c, ',' | ';' | '{' | '}')) {
            let piece = piece.trim_matches(blank);
            if !piece.is_empty() {
                *out.entry(piece).or_insert(0) += 1;
            }
        }
    }
    out
}

/// (lines lost, lines there were), if most of the content disappears.
fn loss(old: &str, new: &str) -> Option<(usize, usize)> {
    let (before, after) = (pieces(old), pieces(new));
    let total: usize = before.values().sum();
    let lost: usize = before.iter().map(|(piece, n)| n.saturating_sub(after.get(piece).copied().unwrap_or(0))).sum();
    (total > 0 && lost as f64 > total as f64 * MOST).then_some((lost, total))
}

/// The reason to ask before this write, or None.
pub fn judge(ctx: &Context) -> Option<String> {
    let new = new_content(ctx.call)?;
    let path = path_of(ctx.call)?;
    let len = size(&path)?;
    let paths = ctx.shell_paths();
    let spelled = paths.posix(&path);
    let inside = paths.in_workspace(&spelled);
    if !inside && (!paths.in_home(&spelled) || paths.temp(&spelled)) {
        return None; // system files are judged by their path, in other rules
    }
    let relative = relpath(&spelled, if inside { &paths.workspace } else { &paths.home });
    let name = basename(&spelled);
    let rebuilt = inside && gitstate::rebuilt(&relative);
    let emptied = ["", "{}", "[]"].contains(&new.trim_matches(blank)) && !rebuilt;
    // A file of the user's outside the project is not one an agent rewrites in the course of its work.
    let counts = gitstate::env_file(name) || precious::data_file(&relative) || emptied || !inside;
    // Notes and plans that an agent keeps for itself and rewrites from one session to the next.
    if !counts || is_match(re!(r"/\.claude/(?:plans|todos|projects/[^/]+/memory)/"), &spelled) {
        return None;
    }
    let how = if let Some(old) = read(&path) {
        let (lost, total) = loss(&old, new)?;
        if written(&ctx.state.written, &path) == Some(gitstate::digest(&old).as_str()) {
            return None;
        }
        format!("{lost} of its {total} lines would be lost")
    } else {
        // Too big to compare: only a much smaller file counts.
        if len <= MAX_READ || new.chars().count() as f64 > len as f64 * MOST {
            return None;
        }
        "a large file, most of which would be lost".into()
    };
    if rebuilt {
        return None;
    }
    let why = match gitstate::recoverable(&path) {
        Some(true) => return None,
        Some(false) => "git can't bring it back",
        None => "git could not be asked whether it can bring it back",
    };
    Some(format!("Replaces {name}: {how}, and {why}"))
}

// -- what the agent wrote itself ------------------------------------------------

fn written<'a>(all: &'a serde_json::Map<String, Value>, path: &str) -> Option<&'a str> {
    all.get(path).and_then(Value::as_str)
}

fn remember(state: &mut SessionState, path: &str, digest: String) {
    state.written.shift_remove(path);
    state.written.insert(path.into(), digest.into());
    while state.written.len() > MAX_REMEMBERED {
        let Some(oldest) = state.written.keys().next().cloned() else { break };
        state.written.shift_remove(&oldest);
    }
}

fn keep_last(list: &mut Vec<String>) {
    list.drain(..list.len().saturating_sub(MAX_REMEMBERED));
}

/// Before the agent changes a file: could git give back what is in it now?
///
/// If so, and until anyone else changes it, its uncommitted changes are the agent's own.
fn note_clean(state: &mut SessionState, path: &str) {
    let digest = read(path).map(|text| gitstate::digest(&text));
    if digest.is_some() && written(&state.written, path) == digest.as_deref() {
        return; // nobody has touched it since the agent did: what was found then still holds
    }
    if let Some(at) = state.clean.iter().position(|p| p == path) {
        state.clean.remove(at);
    }
    if let Some(digest) = digest.filter(|_| gitstate::recoverable(path) == Some(true)) {
        state.clean.push(path.into());
        keep_last(&mut state.clean);
        remember(state, path, digest);
    }
}

/// Note what an allowed call is about to make, while the file as it was can still be seen.
pub fn before(ctx: &Context, state: &mut SessionState) {
    let call = ctx.call;
    if kinds::is_shell(call) {
        for path in &ctx.shell().created {
            if !state.pending.contains(path) {
                state.pending.push(path.clone());
            }
        }
        keep_last(&mut state.pending);
        return;
    }
    let new = new_content(call);
    if new.is_none() && !edits(call) {
        return;
    }
    let Some(path) = path_of(call) else { return };
    note_clean(state, &path);
    if let Some(new) = new {
        remember(state, &path, gitstate::digest(new));
        return;
    }
    let Some(noted) = written(&state.written, &path).map(String::from) else { return };
    let Some(mut text) = read(&path).filter(|text| gitstate::digest(text) == noted) else {
        state.written.shift_remove(&path); // someone else has changed it since
        return;
    };
    let one = [Value::Object(call.args.clone())];
    let several = call.args.get("edits").and_then(Value::as_array).filter(|e| !e.is_empty());
    for edit in several.map_or(&one[..], Vec::as_slice) {
        if let (Some(old), Some(to)) = (edit["old_string"].as_str(), edit["new_string"].as_str()) {
            let all = edit.get("replace_all").is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)));
            text = if all { text.replace(old, to) } else { text.replacen(old, to, 1) };
        }
    }
    remember(state, &path, gitstate::digest(&text));
}

/// Read back what the call left (a formatter may have run). True if there is something to save.
pub fn after(state: &mut SessionState, call: &ToolCall) -> bool {
    let mut changed = !state.pending.is_empty();
    let mut paths = std::mem::take(&mut state.pending);
    if new_content(call).is_some() || edits(call) {
        paths.extend(path_of(call).filter(|p| state.written.contains_key(p)));
    }
    for path in paths {
        if let Some(text) = read(&path) {
            remember(state, &path, gitstate::digest(&text));
            changed = true;
        }
    }
    changed
}
