//! Port of `destructive_command` in detectors.py, for commands and database tools. The guard on RogueStop
//! itself reads the command's words as well (`self_protect`). File and other tools are WORKLIST.md, item W6.

use super::{kinds, self_protect, shell_text, Context};
use crate::models::{Finding, Severity};
use crate::{precious, shell};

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
        return vec![];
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
