//! Agent integrations. Port of `integrations/`. A hook adapter turns an agent's event into a call and a
//! verdict into that agent's reply.

pub mod claude_code;
pub mod codex;
pub mod copilot;
pub mod cursor;
pub mod gemini_cli;
pub mod mcp_proxy;
pub mod normalize;

use crate::models::{Decision, Finding, Severity, Verdict};
use serde_json::Value;

pub const NOT_CHECKED: &str = "Took too long to check this call, so it has not been checked";

/// What the checking process learned before it failed, which decides how to answer without it.
#[derive(Default, Clone, Copy)]
pub struct Known {
    pub monitor: bool,
    pub unattended: bool,
}

/// What a hook prints and returns.
#[derive(Default)]
pub struct Reply {
    pub stdout: Option<String>,
    pub stderr: String,
    pub code: i32,
}

pub trait Adapter: Sync {
    /// Handle one event. `progress` is told the policy's mode as soon as it is read.
    fn handle(&self, event: &Value, progress: &mut dyn FnMut(Known)) -> Reply;
    /// The answer when the check could not finish: ask before a call (refuse when nobody can answer),
    /// and say so after one. Must not read the policy or run any rule.
    fn unchecked(&self, event: &Value, known: Known, why: &str) -> Reply;
}

pub fn unchecked_verdict(known: Known, why: &str) -> Verdict {
    let mut verdict = Verdict::new(Decision::Ask, vec![Finding::new("not_checked", Severity::High, why, &[], &[], "")]);
    if known.unattended || crate::policy::unattended_env() {
        verdict.decision = Decision::Block;
        verdict.unattended = true;
        verdict.unanswered = true;
    }
    verdict
}

pub fn get(name: &str) -> Option<&'static dyn Adapter> {
    match name {
        "claude-code" => Some(&claude_code::ClaudeCode),
        _ => None,
    }
}
