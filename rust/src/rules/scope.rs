//! Port of `scope_violation` in detectors.py. So far only the guard on RogueStop's own files; writes to
//! startup files and outside the workspace are WORKLIST.md, item W6.

use super::{self_protect, Context};
use crate::models::Finding;

pub fn check(ctx: &Context) -> Vec<Finding> {
    self_protect::file_tool(ctx)
}
