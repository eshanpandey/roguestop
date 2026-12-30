//! Static analysis of shell commands. Port of `shell/`; `analyse` in `shell/__init__.py` goes here (W2).
pub mod code;
pub mod downloads;
pub mod git;
pub mod interp;
pub mod marks;
pub mod parser;
pub mod paths;
pub mod powershell;
pub mod programs;
pub mod secrets;
pub mod tables;

use crate::rules::Context;
use crate::state::SessionState;

/// Keep the list of files this session fetched from the internet (W2; the engine already calls it).
pub fn remember_downloads(_ctx: &Context, _state: &mut SessionState) {}
