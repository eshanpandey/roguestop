//! The words the user sees. Port of `plain.py` (W9). So far: refusals, the "not checked" question and
//! `permission_bypass`; every other finding gets `_say`'s fallback, which quotes its message.

use crate::models::{Decision, Finding, Verdict};

const WHO: &str = "Claude";

struct Said {
    ask: String,
    clause: String,
    lost: &'static str,
    choose: &'static str,
}

fn say(f: &Finding) -> Said {
    let choose = "Choose No if you didn't ask for this.";
    if f.rule_id == "not_checked" {
        return Said {
            ask: "This could not be checked in time, so RogueStop doesn't know if it's safe.".into(),
            clause: "it could not be checked, so it may not be safe.".into(),
            lost: "Yes runs it unchecked. No stops it.",
            choose: "Choose No if you're not sure what it does.",
        };
    }
    if f.message == "Restores files from RogueStop's saved copies" {
        let verb = "put back files from a saved copy";
        return Said { ask: format!("{WHO} wants to {verb}."), clause: format!("it would {verb}."),
                      lost: "A copy of the files as they are now is taken first.", choose: "Choose No if you didn't ask for this." };
    }
    if (f.rule_id == "scope_violation" || f.rule_id == "destructive_command") && f.message.contains("RogueStop's own") {
        let verb = "change RogueStop's own settings or records";
        return Said { ask: format!("{WHO} wants to {verb}."), clause: format!("it would {verb}."), lost: "That could switch off these questions.", choose };
    }
    if f.rule_id == "permission_bypass" {
        let verb = "start another AI with its safety questions switched off";
        return Said { ask: format!("{WHO} wants to {verb}."), clause: format!("it would {verb}."), lost: "Nothing would ask you before it acts.", choose };
    }
    let line: String = f.message.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = line.chars().collect();
    let line = if chars.len() > 200 { chars[..99].iter().chain(&['…']).chain(&chars[chars.len() - 99..]).collect() } else { line };
    let quoted = format!("\"{}\"", line.trim_end_matches('.').replace('"', "'"));
    Said { ask: format!("This needs your OK: {quoted}."), clause: format!("it is risky. {quoted}."), lost: "RogueStop can't undo this.", choose }
}

/// The whole text for Claude Code: a question, or a refusal.
pub fn reason(verdict: &Verdict) -> String {
    let mut said: Vec<Said> = vec![];
    for f in verdict.top() {
        let one = say(f);
        if !said.iter().any(|s| s.ask == one.ask) {
            said.push(one);
        }
    }
    let Some((first, more)) = said.split_first() else { return "RogueStop: no findings".into() };
    let also = more.iter().map(|s| format!("Also, {}", s.clause));
    let head = || std::iter::once(format!("RogueStop stopped this: {}", first.clause)).chain(also.clone()).collect::<Vec<_>>().join(" ");
    if verdict.unanswered {
        return format!("{}, and nobody is there to approve it.\n{WHO}: do the job a safer way or leave this step for later, \
                        without trying to get the same effect by other means.", head().trim_end_matches('.'));
    }
    if verdict.decision == Decision::Block {
        return format!("{}\n{WHO}: do not try to get the same result another way. The user can run it themselves.", head());
    }
    let mut lines = vec![format!("RogueStop: {}", first.ask), first.lost.to_string()];
    lines.extend(also);
    lines.push(first.choose.to_string());
    lines.join("\n")
}
