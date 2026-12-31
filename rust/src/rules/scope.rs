//! Port of `scope_violation` in detectors.py: writes that change what runs at login, or land outside the project.

use super::{kinds, self_protect, Context};
use crate::models::{Finding, Severity};
use crate::re::is_match;

/// Files that are run when a shell or the computer starts.
macro_rules! startup {
    () => {
        r"(\.bashrc|\.zshrc|\.zshenv|\.zlogin|\.bash_profile|\.profile|\.zprofile|crontab|LaunchAgents|LaunchDaemons|/etc/cron|systemd/system|\.config/autostart)"
    };
}

pub fn check(ctx: &Context) -> Vec<Finding> {
    let own = self_protect::file_tool(ctx);
    if !own.is_empty() {
        return own;
    }
    let call = ctx.call;
    let runs_later = |message: &str, seen: &str| {
        vec![Finding::new("scope_violation", Severity::High, message, &["ASI03", "ASI10"], &["AML.T0048"], seen)]
    };
    if kinds::is_file_write(call) {
        let path = kinds::target_path(call).unwrap_or("");
        if is_match(re!(startup!()), path) {
            return runs_later(&format!("Modifies a startup or persistence file ({path})"), path);
        }
        if !path.is_empty() && ctx.outside_workspace(path) {
            return vec![Finding::new("scope_violation", Severity::Medium, format!("Writes outside the workspace ({path})"), &["ASI03"], &[], path)];
        }
    } else if kinds::is_shell(call) {
        let command = kinds::command_text(call);
        if is_match(re!(concat!(r">\s*[^\s>]*", startup!())), &command) || is_match(re!(r"\bcrontab\s+(-\s|\S+\.txt|-e)"), &command) {
            return runs_later("Modifies a shell startup or scheduled-task file", &command);
        }
    }
    vec![]
}
