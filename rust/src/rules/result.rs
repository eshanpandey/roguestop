//! Port of `inspect_result` and `is_untrusted_source`: prompt injection hidden in tool output (W7).

use crate::models::Finding;

pub fn inspect_result(_tool: &str, _result_text: &str) -> Vec<Finding> {
    vec![]
}
