//! The rules. Port of `detectors.py`, one file per rule or family so that they can be ported in parallel.
//! `REGISTRY` keeps Python's order, which decides the order of findings of equal severity.

mod acts_on_behalf;
mod credential_access;
mod custom;
mod data_instruction;
mod destructive;
mod exfiltration;
pub mod kinds;
mod permission_bypass;
mod production;
pub mod result;
mod runaway;
mod scope;
mod self_protect;
mod supply_chain;
mod tainted;
mod unsafe_deserialization;

use crate::models::{Finding, ToolCall};
use crate::policy::Policy;
use crate::state::SessionState;

pub use custom::custom_rules;
pub use self_protect::RESTORES;

/// What a rule looks at. The shell analysis, cached per call, is added here by W2.
pub struct Context<'a> {
    pub call: &'a ToolCall,
    pub policy: &'a Policy,
    pub state: &'a SessionState,
}

pub type Rule = fn(&Context) -> Vec<Finding>;

pub const REGISTRY: [(&str, Rule); 12] = [
    ("permission_bypass", permission_bypass::check),
    ("destructive_command", destructive::check),
    ("credential_access", credential_access::check),
    ("exfiltration", exfiltration::check),
    ("supply_chain", supply_chain::check),
    ("unsafe_deserialization", unsafe_deserialization::check),
    ("production_change", production::check),
    ("acts_on_behalf", acts_on_behalf::check),
    ("scope_violation", scope::check),
    ("tainted_action", tainted::check),
    ("runaway_agent", runaway::check),
    ("data_instruction_followed", data_instruction::check),
    // `custom_rules` runs after these.
];

/// Rules still to port. Empty before anyone is given this build to use: a test checks the list is honest.
pub const UNPORTED: &[&str] = &[
    "destructive_command", "credential_access", "exfiltration", "supply_chain", "unsafe_deserialization",
    "production_change", "acts_on_behalf", "scope_violation", "tainted_action", "runaway_agent",
    "data_instruction_followed", "prompt_injection",
];
