//! Port of `undo/`. Not ported yet: WORKLIST.md, item W8. The engine already calls `before`.

pub mod targets;

use crate::rules::Context;
use serde_json::Value;

/// Copy what a call is about to delete or overwrite. Returns what `Verdict::undo` records.
pub fn before(_ctx: &Context) -> Option<Value> {
    None
}

/// Is there a finished copy of this file inside the project, so that losing it needs no question?
///
/// Always false until the copies of `copies/` (PR 60) are in this branch. Whoever joins the two: answer
/// true only for a copy of this project that finished, holds the file as it is now, and is not itself
/// among what the command deletes.
pub fn covers(_ctx: &Context, _path: &str) -> bool {
    false
}
