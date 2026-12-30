//! Port of `destructive_command` in detectors.py. So far only the guard on RogueStop itself, read from
//! the command's words; the rest is WORKLIST.md, item W3.

use super::{self_protect, Context};
use crate::models::Finding;

pub fn check(ctx: &Context) -> Vec<Finding> {
    self_protect::command(ctx)
}
