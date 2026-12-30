//! Agents run with every approval switched off (Amazon Q wiper, Nx "s1ngularity").

use super::{kinds, Context};
use crate::models::{Finding, Severity};
use crate::re::first;

pub fn check(ctx: &Context) -> Vec<Finding> {
    let bypass = re!(concat!(
        r"--dangerously-skip-permissions|--trust-all-tools|--dangerously-bypass-approvals-and-sandbox",
        r"|--yolo\b|--approval-mode[= ]yolo|--allow-all-tools|--full-auto|--permission-mode[= ]bypassPermissions"
    ));
    let text = if kinds::is_shell(ctx.call) { kinds::command_text(ctx.call) } else { ctx.call.text() };
    let Some(hit) = first(bypass, &text) else { return vec![] };
    vec![Finding::new("permission_bypass", Severity::Critical,
                      format!("Launches an AI agent with its safety approvals disabled ({hit})"),
                      &["ASI02", "ASI03"], &["AML.T0053"], hit)]
}
