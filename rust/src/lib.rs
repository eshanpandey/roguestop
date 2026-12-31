//! RogueStop, the Rust build. Modules follow the Python packages in `src/roguestop/`; see DESIGN.md.
//! Every module of the finished port is declared here already, so porting one edits only its own file.

#[macro_use]
pub mod re;
pub mod allow;
pub mod audit;
pub mod big_deletes;
pub mod cli;
pub mod commands;
pub mod copies;
pub mod embedded;
pub mod engine;
pub mod gitstate;
pub mod home;
pub mod hooks;
pub mod models;
pub mod overwrite;
pub mod plain;
pub mod policy;
pub mod precious;
pub mod provenance;
pub mod pyjson;

pub mod rules;
pub mod shell;
pub mod state;
pub mod supervisor;
pub mod undo;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
