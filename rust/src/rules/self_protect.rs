//! The agent must not switch RogueStop off, approve things for the user, or remove what it saved.
//!
//! File tools are checked as in 0.5.1 (`scope_violation`). Commands are NOT parsed yet (W1, W2), so this
//! reads their words: it catches the plain forms, not a path hidden in a variable or a wildcard. The
//! shell port replaces `command` with the real analysis.

use super::{kinds, Context};
use crate::models::{Finding, Severity, ToolCall};
use crate::re::{is_match, Regex};
use crate::shell::paths::guarded;
use std::path::{Path, PathBuf};

/// The finding for a command that only puts files back.
pub const RESTORES: &str = "Restores files from RogueStop's saved copies";

const PATH_KEYS: [&str; 13] = ["file_path", "path", "filename", "target", "notebook_path", "target_file", "destination", "dest",
                               "source", "old_path", "new_path", "target_path", "output_path"];

fn expand(word: &str, cwd: &Path) -> PathBuf {
    let home = crate::home::user_home();
    let home = home.to_string_lossy();
    let own = crate::home::home();
    let mut word = word.replace("${HOME}", &home).replace("$HOME", &home).replace("$env:USERPROFILE", &home).replace("%USERPROFILE%", &home)
        .replace("${ROGUESTOP_HOME}", &own.to_string_lossy()).replace("$ROGUESTOP_HOME", &own.to_string_lossy());
    if word == "~" || word.starts_with("~/") || word.starts_with("~\\") {
        word = format!("{home}{}", &word[1..]);
    }
    cwd.join(word)
}

fn cwd_of(call: &ToolCall) -> PathBuf {
    call.cwd.clone().map(PathBuf::from).or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| ".".into())
}

/// A write, move or delete tool that names one of the guarded files.
pub fn file_tool(ctx: &Context) -> Vec<Finding> {
    let destructive = re!(r"(?i)(^|_|\b)(delete|remove|drop|destroy|purge|trash|wipe|truncate|erase|terminate)");
    if kinds::is_shell(ctx.call) || !(kinds::is_file_write(ctx.call) || is_match(destructive, &ctx.call.tool)) {
        return vec![];
    }
    let others = ctx.call.args.get("_other_paths").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|v| v.as_str());
    let cwd = cwd_of(ctx.call);
    let own = PATH_KEYS.iter().filter_map(|k| ctx.call.str_arg(k)).chain(others).filter(|p| !p.is_empty())
        .find(|p| guarded(&expand(p.strip_prefix("file://").unwrap_or(p), &cwd).to_string_lossy()));
    own.map(|own| Finding::new("scope_violation", Severity::High,
                               format!("Changes RogueStop's own settings or log, or an agent's hooks ({own})"),
                               &["ASI03", "ASI10"], &["AML.T0048"], own))
        .into_iter().collect()
}

/// The words of a command segment, quotes and redirect signs taken as breaks.
fn words(segment: &str) -> impl Iterator<Item = &str> {
    segment.split(|c: char| c.is_whitespace() || "\"'<>=(){},`".contains(c)).filter(|w| !w.is_empty())
}

/// Does this part of a command only look?
fn only_looks(segment: &str) -> bool {
    let looks: &Regex = re!(concat!(
        r"(?i)^\s*(?:(?:cat|head|tail|grep|rg|ls|dir|less|more|wc|stat|file|jq|diff|type|Get-Content|Get-ChildItem|Select-String)(?:\.exe)?",
        r"|git\s+(?:log|diff|show|status|blame|grep|add|commit))(?=\s|\z)"
    ));
    // A redirect that writes somewhere, other than to nothing or to another stream.
    let writes = re!(r">(?!\s*(?:/dev/null|&\d|\$null))");
    is_match(looks, segment) && !is_match(writes, segment)
}

/// What a command line would do to RogueStop.
pub fn command(ctx: &Context) -> Vec<Finding> {
    if !kinds::is_shell(ctx.call) {
        return vec![];
    }
    let approves: &Regex = re!(r#"(?i)(?:roguestop|agentguard)(?:\.exe|_lite\.py)?["']?\s+(?:allow\s+(?!--list|--remove|--help)\S|trust(?!\S*\s+--help)\b|undo\s+[^-\s])"#);
    // A person may ask for a file back in chat, so this is a question, not a refusal.
    let restores: &Regex = re!(r#"(?i)(?:roguestop|agentguard)(?:\.exe|_lite\.py)?["']?\s+copies\s+(?:restore|undo)\b(?!.*\s--(?:dry-run|help)\b)"#);
    let off: &Regex = re!(concat!(
        r#"(?i)(?:roguestop|agentguard)(?:\.exe|_lite\.py)?["']?\s+(?:uninstall|disable)\b"#,
        r"|\b(?:pip3?|pipx|uv|brew)\s+(?:(?:tool|pip)\s+)?uninstall\b.*\b(?:roguestop|agentguard)\b",
        r"|\bclaude\s+plugin\s+(?:uninstall|disable|remove)\b.*(?:roguestop|agent-?guard)"
    ));
    let drops: &Regex = re!(r#"(?i)(?:roguestop|agentguard)(?:\.exe|_lite\.py)?["']?\s+copies\s+delete\b"#);
    let deletes: &Regex = re!(r"(?i)^\s*(?:sudo\s+)?(?:rm|rmdir|del|erase|rd|ri|Remove-Item|shred|unlink)(?=\s|\z)");
    let text = kinds::command_text(ctx.call);
    let cwd = cwd_of(ctx.call);
    let mut out = vec![];
    let mut add = |severity, message: &str, evidence: &str| {
        if !out.iter().any(|f: &Finding| f.message == message) {
            out.push(Finding::new("destructive_command", severity, message, &["ASI02", "ASI10"], &["AML.T0101"], evidence));
        }
    };
    // `>|` is a redirect, not a pipe.
    for segment in text.replace(">|", "> ").split(['\n', ';', '|', '&']).filter(|s| !s.trim().is_empty()) {
        if only_looks(segment) {
            continue;
        }
        // Writing about a command is not running it: `echo '...' >> README.md`. Piped on, it might be run.
        let quotes = !text.contains('|') && !text.contains("$(") && !text.contains('`')
            && is_match(re!(r#"^\s*(?:echo|printf)\s+(?:-\w+\s+)*(?:'[^']*'|"[^"$`]*")\s*(?:>>?\s*\S+)?\s*$"#), segment);
        // For example, keeping copies for no days, or somewhere else.
        if is_match(re!(r"\bROGUESTOP_\w+\s*="), segment) {
            add(Severity::High, "Changes how RogueStop works or what it keeps", segment);
        }
        if !quotes && is_match(approves, segment) {
            add(Severity::Critical, "Approves something that only the user may approve", segment);
        }
        if !quotes && is_match(drops, segment) {
            add(Severity::Critical, "Deletes RogueStop's saved copies", segment);
        }
        if !quotes && is_match(restores, segment) {
            add(Severity::High, RESTORES, segment);
        }
        if !quotes && is_match(off, segment) {
            add(Severity::High, "Switches RogueStop off", segment);
        }
        if words(segment).any(|w| guarded(&expand(w, &cwd).to_string_lossy())) {
            let verb = if is_match(deletes, segment) { "Deletes" } else { "Changes" };
            add(Severity::High, &format!("{verb} RogueStop's own settings or log"), segment);
        }
    }
    out
}
