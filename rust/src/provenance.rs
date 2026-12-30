//! Port of `provenance.py` and of the engine's `observe` halves. Not ported yet: WORKLIST.md, item W7.

use crate::engine::Engine;
use crate::models::{Decision, ToolCall, Verdict};
use serde_json::Value;

/// After a tool returns: look for instructions planted in its output.
pub fn observe(_engine: &Engine, _call: &ToolCall, _result: &Value) -> Verdict {
    Verdict::new(Decision::Allow, vec![])
}

/// The user's own words. Returns what could not be done, for the user to see.
pub fn observe_user(_engine: &Engine, _session_id: &str, _prompt: &str) -> Vec<String> {
    vec![]
}
