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
mod shell_text;
mod supply_chain;
mod tainted;
mod unsafe_deserialization;

use crate::models::{Finding, ToolCall};
use crate::policy::Policy;
use crate::re::is_match;
use crate::shell::paths::{real, Paths};
use crate::shell::{self, Analysis, Known};
use crate::state::SessionState;
use std::cell::OnceCell;

pub use custom::custom_rules;
pub use self_protect::RESTORES;

/// What a rule looks at.
pub struct Context<'a> {
    pub call: &'a ToolCall,
    pub policy: &'a Policy,
    pub state: &'a SessionState,
    analysis: OnceCell<Analysis>,
}

impl<'a> Context<'a> {
    pub fn new(call: &'a ToolCall, policy: &'a Policy, state: &'a SessionState) -> Context<'a> {
        Context { call, policy, state, analysis: OnceCell::new() }
    }

    /// The command, parsed and followed (done once per call).
    pub fn shell(&self) -> &Analysis {
        self.analysis.get_or_init(|| {
            let digests = &self.state.written;
            let digest = |path: &String| digests.get(path).and_then(|d| d.as_str()).map(String::from);
            let known = Known {
                downloads: self.state.downloads.clone(),
                own: self.state.clean.iter().filter_map(|p| Some((p.clone(), digest(p)?))).collect(),
                written: digests.keys().filter_map(|p| Some((p.clone(), digest(p)?))).collect(),
            };
            let paths = self.shell_paths();
            let powershell = is_match(re!(r"(?i)powershell|pwsh"), &self.call.tool);
            shell::analyse(&kinds::command_text(self.call), &paths.workspace, &paths.cwd, powershell, &known)
        })
    }

    /// The folder the agent works in. What is inside may change; what is outside is worth a question.
    pub fn workspace(&self) -> String {
        let here = || std::env::current_dir().map_or(".".into(), |p| p.to_string_lossy().into_owned());
        let named = self.policy.workspace.clone().or_else(|| self.call.cwd.clone()).filter(|w| !w.is_empty());
        real(&expand_user(&named.unwrap_or_else(here)))
    }

    pub fn shell_paths(&self) -> Paths {
        let workspace = self.workspace();
        let cwd = self.call.cwd.as_deref().filter(|c| !c.is_empty()).map_or_else(|| workspace.clone(), real);
        Paths::new(&workspace, &cwd)
    }

    pub fn absolute(&self, path: &str) -> String {
        let path = expand_user(path.strip_prefix("file://").unwrap_or(path));
        let folder = self.call.cwd.clone().filter(|c| !c.is_empty()).unwrap_or_else(|| self.workspace());
        std::path::Path::new(&folder).join(path).to_string_lossy().into_owned()
    }

    pub fn outside_workspace(&self, path: &str) -> bool {
        let spelled = |p: String| if cfg!(windows) { p.replace('\\', "/").to_lowercase() } else { p };
        let (path, workspace) = (spelled(real(&self.absolute(path))), spelled(self.workspace()));
        path != workspace && !path.starts_with(&format!("{}/", workspace.trim_end_matches('/')))
    }
}

/// `~` and `~/x` as a full path.
pub fn expand_user(path: &str) -> String {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', std::path::MAIN_SEPARATOR]) => {
            format!("{}{rest}", crate::home::user_home().to_string_lossy().trim_end_matches('/'))
        }
        _ => path.into(),
    }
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
