//! Port of `undo/`. Not ported yet: WORKLIST.md, item W8. The engine already calls `before`.

pub mod targets;

use crate::rules::Context;
use serde_json::Value;

/// Copy what a call is about to delete or overwrite. Returns what `Verdict::undo` records.
pub fn before(_ctx: &Context) -> Option<Value> {
    None
}
