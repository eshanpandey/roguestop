//! Port of `allow.py`. Not ported yet: WORKLIST.md, item W9. The engine already calls `apply`.

use crate::models::{ToolCall, Verdict};

/// Let an approved call through, or give the question its allow code.
pub fn apply(_call: &ToolCall, _verdict: &mut Verdict) -> std::io::Result<()> {
    Ok(())
}
