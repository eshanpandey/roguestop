//! Runs every rule on a tool call and turns findings into a decision. Port of `engine.py`.
//! The parts still to port are called from here already, each in its own module, so porting one
//! does not mean editing this file.

use crate::audit::AuditLog;
use crate::models::{Decision, Finding, Severity, ToolCall, Verdict};
use crate::policy::{unattended_env, Policy};
use crate::rules::{self, kinds, Context};
use crate::state::{FileStateStore, SessionState};
use crate::{allow, overwrite, provenance, shell, undo};
use serde_json::Value;

/// Without a way to stop a pattern mid-match, 0.5.1 refused to check longer commands on Windows.
/// The supervisor can kill the checking process, so this build has no such limit.
pub fn decide(mode: &str, findings: &[Finding]) -> Decision {
    let Some(top) = findings.iter().map(|f| f.severity).max() else { return Decision::Allow };
    match mode {
        "enforce" if top >= Severity::High => Decision::Block,
        "enforce" if top >= Severity::Medium => Decision::Ask,
        "guard" if top >= Severity::Critical => Decision::Block,
        "guard" if top >= Severity::High => Decision::Ask,
        _ => Decision::Flag,
    }
}

/// Same rule and message: keep the more severe. Most severe first.
fn dedupe(findings: Vec<Finding>) -> Vec<Finding> {
    let mut seen: Vec<Finding> = vec![];
    for f in findings {
        match seen.iter_mut().find(|s| s.rule_id == f.rule_id && s.message == f.message) {
            Some(old) if f.severity > old.severity => *old = f,
            Some(_) => {}
            None => seen.push(f),
        }
    }
    seen.sort_by_key(|f| std::cmp::Reverse(f.severity));
    seen
}

fn short(why: &str) -> String {
    why.lines().next().unwrap_or("").chars().take(160).collect()
}

pub struct Engine {
    pub policy: Policy,
    pub store: Option<FileStateStore>,
    /// `None` for `roguestop check` and replays: nothing is logged.
    pub audit: Option<AuditLog>,
}

impl Engine {
    pub fn evaluate(&self, call: &ToolCall) -> Verdict {
        let _lock = self.store.as_ref().and_then(|s| s.lock(&call.session_id));
        let before = self.load(call);
        let mut state = before.clone();
        let ctx = Context::new(call, &self.policy, &before);
        let mut findings = vec![];
        let mut problems = vec![];
        for (rule_id, rule) in rules::REGISTRY {
            if self.policy.disabled(rule_id) {
                continue;
            }
            // One broken rule must not switch the others off.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rule(&ctx))) {
                Ok(found) => findings.extend(found.into_iter().filter(|f| !self.policy.disabled(&f.rule_id))),
                Err(_) => problems.push(format!("the {rule_id} rule failed on this call")),
            }
        }
        findings.extend(rules::custom_rules(&ctx));
        let findings = dedupe(findings);
        let rule_failed = !problems.is_empty();
        let mut verdict = Verdict::new(decide(&self.policy.mode, &findings), findings);
        verdict.problems = problems;
        if self.audit.is_some() {
            // A real call, not `roguestop check` or a replay.
            if let Err(e) = allow::apply(call, &mut verdict) {
                verdict.problems.push(format!("the commands you have allowed could not be checked ({})", short(&e.to_string())));
            }
        }
        if rule_failed && self.policy.mode != "monitor" && matches!(verdict.decision, Decision::Allow | Decision::Flag) {
            // Unlike 0.5.1, a failure of ours asks instead of letting the call through.
            verdict.findings.insert(0, Finding::new("not_checked", Severity::High, "Part of this check failed, so it has not been fully checked", &[], &[], ""));
            verdict.decision = Decision::Ask;
        }
        if self.policy.unattended || unattended_env() {
            verdict.unattended = true;
            if verdict.decision == Decision::Ask {
                verdict.decision = Decision::Block;
                verdict.unanswered = true;
            }
        }
        shell::remember_downloads(&ctx, &mut state);
        // A refused call makes nothing that could count as the agent's own.
        if verdict.decision != Decision::Block {
            overwrite::before(&ctx, &mut state);
        }
        if verdict.findings.iter().any(|f| f.rule_id == "credential_access") {
            state.secret_touched = true;
        }
        state.record(call, kinds::is_message_send(call), self.policy.window_seconds as f64);
        self.save(call, &state, &mut verdict);
        drop(_lock);
        // Copying can take a second, so it happens once the session is saved and the lock is free.
        if self.audit.is_some() && self.policy.undo && verdict.decision != Decision::Block {
            verdict.undo = undo::before(&ctx);
        }
        self.log("tool_call", call, &mut verdict);
        verdict
    }

    /// After a tool returns.
    pub fn observe(&self, call: &ToolCall, result: &Value) -> Verdict {
        if let Some(store) = &self.store {
            let _lock = store.lock(&call.session_id);
            let mut state = store.load(&call.session_id);
            if overwrite::after(&mut state, call) {
                let _ = store.save(&call.session_id, &state); // not noted only means a later rewrite may be asked about
            }
        }
        provenance::observe(self, call, result)
    }

    /// The user's own words. Returns what could not be done, for the user to see.
    pub fn observe_user(&self, session_id: &str, prompt: &str) -> Vec<String> {
        provenance::observe_user(self, session_id, prompt)
    }

    fn load(&self, call: &ToolCall) -> SessionState {
        self.store.as_ref().map_or_else(SessionState::default, |s| s.load(&call.session_id))
    }

    fn save(&self, call: &ToolCall, state: &SessionState, verdict: &mut Verdict) {
        if let Some(Err(e)) = self.store.as_ref().map(|s| s.save(&call.session_id, state)) {
            verdict.problems.push(format!("this session's history could not be saved ({})", short(&e.to_string())));
        }
    }

    fn log(&self, event: &str, call: &ToolCall, verdict: &mut Verdict) {
        if let Some(Err(e)) = self.audit.as_ref().map(|a| a.append(event, call, verdict)) {
            verdict.problems.push(format!("this call could not be written to the log ({})", short(&e.to_string())));
        }
    }
}
