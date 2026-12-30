//! Port of `tainted_action` in detectors.py. Not ported yet: WORKLIST.md, item W7.

use super::Context;
use crate::models::Finding;

pub fn check(_ctx: &Context) -> Vec<Finding> {
    vec![]
}
