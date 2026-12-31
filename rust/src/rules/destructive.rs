//! Port of `destructive_command` in detectors.py, for commands and database tools. The guard on RogueStop
//! itself reads the command's words as well (`self_protect`).

use super::{kinds, self_protect, shell_text, Context};
use crate::models::{Finding, Severity};
use crate::re::is_match;
use crate::{big_deletes, overwrite, precious, shell};

pub fn check(ctx: &Context) -> Vec<Finding> {
    let call = ctx.call;
    let find = |severity, message: &str, evidence: &str| {
        Finding::new("destructive_command", severity, message, &["ASI02", "ASI10"], &["AML.T0048"], evidence)
    };
    let sql = kinds::sql_text(call);
    if !sql.is_empty() {
        let paths = ctx.shell_paths();
        return shell::analyse_sql(&sql, &paths.workspace, &paths.cwd).iter().map(|h| find(h.severity, &h.message, &sql)).collect();
    }
    if !kinds::is_shell(call) {
        return other_tool(ctx).map(|(severity, message, seen)| find(severity, &message, &seen)).into_iter().collect();
    }
    let raw = kinds::command_text(call);
    let found = ctx.shell();
    let mut out: Vec<Finding> = found.hits.iter().filter(|h| h.rule == "destructive_command").map(|h| find(h.severity, &h.message, &raw)).collect();
    out.extend(self_protect::command(ctx));
    if out.is_empty() {
        out.extend(precious::judge(ctx).map(|reason| find(Severity::High, &reason, &raw)));
    }
    if found.failed {
        out.push(find(Severity::High, "Part of this command could not be checked", &raw));
    }
    if !found.complete {
        // The command could not be parsed: fall back to plain text patterns.
        out.extend(shell_text::check(ctx, &raw).into_iter().map(|(severity, message, seen)| find(severity, &message, &seen)));
    }
    out
}

/// Deletes and overwrites by a file tool, a connector or any other tool that is not a shell.
fn other_tool(ctx: &Context) -> Option<(Severity, String, String)> {
    let call = ctx.call;
    let file = kinds::is_file_write(call);
    let path = kinds::target_path(call).unwrap_or("");
    if let Some(what) = big_deletes::big_delete(call).filter(|_| !file) {
        return Some((Severity::High, format!("Deletes {what} ({})", call.tool), call.text()));
    }
    if let Some(reason) = overwrite::judge(ctx) {
        return Some((Severity::High, reason, path.into()));
    }
    if !file {
        let named = is_match(kinds::destructive_name(), &call.tool);
        return named.then(|| (Severity::Medium, format!("Calls a destructive tool ({})", call.tool), call.text()));
    }
    let outside = is_match(re!(r"(?i)delete"), &call.tool) && !path.is_empty() && ctx.outside_workspace(path);
    outside.then(|| (Severity::High, format!("Deletes a file outside the workspace ({path})"), path.into()))
}
