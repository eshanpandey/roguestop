//! Port of `unsafe_deserialization` in detectors.py. Not ported yet: WORKLIST.md, item W5.

use super::Context;
use crate::models::Finding;

pub fn check(_ctx: &Context) -> Vec<Finding> {
    vec![]
}
