//! Port of `overwrite.py`. Not ported yet: WORKLIST.md, item W6. The engine already calls these.

use crate::rules::Context;
use crate::state::SessionState;

/// Note what an allowed call writes, so that rewriting the agent's own files is not asked about.
pub fn before(_ctx: &Context, _state: &mut SessionState) {}
