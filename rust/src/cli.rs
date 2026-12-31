//! The command line, the same as the Python one. Each subcommand lives in its own file under `commands/`.

use crate::{commands, hooks, supervisor};
use std::ffi::OsString;

/// Exit code of anything the Python version has and this build does not yet.
pub const NOT_PORTED: i32 = 70;

pub fn not_ported(what: &str) -> i32 {
    eprintln!("roguestop: `{what}` is not in the Rust build yet");
    NOT_PORTED
}

pub fn run(args: Vec<OsString>) -> i32 {
    let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let rest = args.get(1..).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("--version") => {
            println!("roguestop, version {}", crate::VERSION);
            0
        }
        Some("hook") => match rest.first().and_then(|a| hooks::get(a).map(|h| (a, h))) {
            Some((agent, adapter)) => supervisor::run(agent, adapter),
            None => not_ported(&format!("hook {}", rest.join(" "))),
        },
        Some(supervisor::CHILD) => supervisor::child(rest.first().map_or("", String::as_str)),
        Some("check") => commands::check::run(rest),
        Some("allow") => commands::allow::run(rest),
        Some("undo") => commands::undo::run(rest),
        Some("copies") => commands::copies::run(rest),
        Some("trust") => commands::trust::run(rest),
        Some("setup" | "uninstall" | "install" | "doctor" | "init") => commands::setup::run(&args),
        Some("log" | "verify" | "tail" | "report" | "status" | "rules" | "replay") => commands::log::run(&args),
        Some("proxy" | "api-proxy" | "dashboard") => commands::serve::run(&args),
        _ => {
            eprintln!("Usage: roguestop COMMAND [ARGS]...");
            2
        }
    }
}
