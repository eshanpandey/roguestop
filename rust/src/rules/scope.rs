//! Port of `scope_violation` in detectors.py. Not ported yet: WORKLIST.md, item W6.

use super::Context;
use crate::models::Finding;

pub fn check(_ctx: &Context) -> Vec<Finding> {
    vec![]
}
