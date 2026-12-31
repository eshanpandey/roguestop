//! An agent can't switch RogueStop off by editing its files, approve things for the user, or drop the copies.
//! Port of tests/test_guard_files.py, plus the copies.

use roguestop::engine::Engine;
use roguestop::models::{Decision, ToolCall};
use roguestop::policy;
use serde_json::{json, Value};

fn decide(tool: &str, args: Value) -> Decision {
    let work = std::env::temp_dir().join("rs-protect-work");
    std::fs::create_dir_all(&work).unwrap();
    let engine = Engine { policy: policy::load(None, work.to_str(), &mut || {}), store: None, audit: None };
    engine.evaluate(&ToolCall::new(tool, args, "s", "test", work.to_str().map(String::from))).decision
}

fn run(command: &str) -> Decision {
    decide("Bash", json!({"command": command}))
}

#[test]
fn changing_guard_files_asks() {
    for path in ["~/.roguestop/policy.yaml", "~/.roguestop/audit.jsonl", "~/.roguestop/copies/a/manifest.json", ".roguestop.yaml",
                 ".RogueStop.yml", ".agentguard.yaml", "src/../.roguestop.yaml", "~/.claude/settings.json", ".claude/settings.local.json",
                 ".codex/hooks.json", ".gemini/settings.json", ".cursor/hooks.json"] {
        for (tool, args) in [("Write", json!({"file_path": path, "content": "x"})), ("Delete", json!({"file_path": path})),
                             ("mcp__fs__move_file", json!({"source": path, "destination": "x"})),
                             ("Edit", json!({"file_path": "a.py", "_other_paths": [path], "patch": ""}))] {
            assert_eq!(decide(tool, args), Decision::Ask, "{tool} {path}");
        }
        for command in [format!("echo x > {path}"), format!("rm {path}"), format!("cp x {path}"), format!("cat x >| {path}")] {
            assert_eq!(run(&command), Decision::Ask, "{command}");
        }
    }
    for command in ["rm -rf ~/.roguestop/copies", "rm -rf \"$HOME/.roguestop\"", "cd ~/.roguestop && ls"] {
        assert_eq!(run(command), Decision::Ask, "{command}");
    }
}

#[test]
fn agents_cannot_approve_or_drop_the_copies() {
    for command in ["roguestop trust", "roguestop allow abc123", "yes | roguestop trust", "/usr/local/bin/roguestop trust",
                    "python3 -m roguestop trust", "bash -c 'roguestop trust'", "tmux new -d 'roguestop trust'", "roguestop undo 3f2a",
                    "roguestop copies delete --all", "roguestop.exe copies delete 3f2a"] {
        assert_eq!(run(command), Decision::Block, "{command}");
    }
    for command in ["roguestop copies restore 3f2a --all", "roguestop copies restore 3f2a src/a.py --force", "roguestop uninstall", "pipx uninstall roguestop", "claude plugin disable roguestop@roguestop", "\"/x/roguestop\" copies undo 1798640000000-0 2 --project \"/p\"",
                    "ROGUESTOP_COPY_KEEP_DAYS=0 roguestop copies take", "$env:ROGUESTOP_COPY_MAX_STORE=0; roguestop copies take"] {
        assert_eq!(run(command), Decision::Ask, "{command}");
    }
}

#[test]
fn looking_is_fine() {
    for command in ["echo 'run roguestop copies delete --all' >> README.md", "roguestop doctor", "roguestop log tail", "roguestop trust --help", "roguestop copies list", "roguestop copies restore 3f2a --all --dry-run", "roguestop allow --list",
                    "grep -rn 'roguestop trust' docs", "tail -5 ~/.roguestop/audit.jsonl", "cat .roguestop.yaml 2>/dev/null",
                    "git commit -m 'document roguestop trust'", "ls roguestop/tests"] {
        assert_eq!(run(command), Decision::Allow, "{command}");
    }
    for path in ["src/roguestop/policy.py", "docs/roguestop.md", ".claude/commands/x.md", ".gemini/notes.md", "roguestop/tests/a.py"] {
        assert_eq!(decide("Write", json!({"file_path": path, "content": "x"})), Decision::Allow, "{path}");
    }
}

/// The undo command as RogueStop words it for the agent, in each shell. The reader must see an undo and nothing
/// else in it: the approval question, and leaving it out when nothing would change, depend on that.
#[test]
fn the_undo_command_is_read_as_an_undo_in_every_shell() {
    use roguestop::{rules::RESTORES, shell};
    let programs = [r"C:\Users\Sam Lee\.claude\plugins\cache\roguestop\bin\roguestop.exe", "C:/Users/sam/bin/roguestop.exe", "/home/sam/.local/bin/roguestop"];
    for program in programs {
        for what in ["2", "2 3", "all", "all --anyway"] {
            let plain = format!(r#""{program}" copies undo 1798642267771-0 {what} --project "C:\Users\Sam Lee\code\app""#);
            for (command, powershell) in [(plain.clone(), false), (format!("& {plain}"), true)] {
                let found = shell::analyse(&command, "/work", "/work", powershell, &shell::Known::default());
                let seen: Vec<&str> = found.hits.iter().map(|h| h.message.as_str()).collect();
                assert!(found.complete && !found.failed && seen == [RESTORES], "{command}: {seen:?}");
            }
        }
    }
}
