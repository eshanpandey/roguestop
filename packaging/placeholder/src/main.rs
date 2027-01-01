//! Placeholder for the Rust port: just enough to prove that packaging works.
use std::io::Read;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["--version"] => println!("roguestop, version {}", env!("CARGO_PKG_VERSION")),
        ["--help"] => println!("roguestop placeholder"),
        ["hook", "claude-code"] => {
            let mut event = String::new();
            let _ = std::io::stdin().read_to_string(&mut event);
            if event.contains("PreToolUse") && event.contains("--dangerously-skip-permissions") {
                println!(
                    r#"{{"hookSpecificOutput":{{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"RogueStop (placeholder): permission_bypass"}}}}"#
                );
            }
        }
        _ => {
            eprintln!("roguestop placeholder: not implemented: {args:?}");
            std::process::exit(2);
        }
    }
}
