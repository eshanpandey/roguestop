//! File tools and connectors, through the hook, one session at a time.

use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Session {
    _tmp: tempfile::TempDir,
    base: PathBuf,
    work: PathBuf,
}

fn session() -> Session {
    // Not the temp folder, where files are taken to be scratch.
    let tmp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let base = dunce::canonicalize(tmp.path()).unwrap();
    let work = base.join("code").join("app");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(base.join("guard")).unwrap();
    std::fs::write(base.join("guard").join("policy.yaml"), "undo: false\n").unwrap();
    Session { _tmp: tmp, base, work }
}

impl Session {
    fn hook(&self, event: &str, tool: &str, input: &Value) -> String {
        let mut child = Command::new(env!("CARGO_BIN_EXE_roguestop")).args(["hook", "claude-code"])
            .env("ROGUESTOP_HOME", self.base.join("guard")).env("HOME", &self.base).env("USERPROFILE", &self.base)
            .env_remove("ROGUESTOP_POLICY").env_remove("ROGUESTOP_UNATTENDED").env_remove("CLAUDE_PROJECT_DIR")
            .current_dir(&self.work).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let event = json!({"hook_event_name": event, "session_id": "s", "cwd": self.work, "tool_name": tool, "tool_input": input, "tool_response": "ok"});
        child.stdin.take().unwrap().write_all(event.to_string().as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    }

    /// "allow", "ask" or "deny".
    fn answer(&self, tool: &str, input: &Value) -> String {
        let answer: Value = serde_json::from_str(&self.hook("PreToolUse", tool, input)).unwrap_or_default();
        answer["hookSpecificOutput"]["permissionDecision"].as_str().unwrap_or("allow").into()
    }

    fn write(&self, path: &str, text: &str) -> String {
        self.answer("Write", &json!({"file_path": self.work.join(path), "content": text}))
    }
}

#[test]
fn replacing_a_settings_file_asks_unless_the_agent_wrote_it() {
    let s = session();
    let old = "A=1\nB=2\nC=3\n";
    std::fs::write(s.work.join(".env"), old).unwrap();
    std::fs::write(s.work.join("app.py"), old).unwrap();
    assert_eq!(s.write(".env", "X=9\n"), "ask");
    assert_eq!(s.write(".env", &format!("{old}D=4\n")), "allow"); // nothing is lost
    assert_eq!(s.write("app.py", "x = 9\n"), "allow"); // an ordinary file
    assert_eq!(s.write("app.py", ""), "ask"); // left empty

    let input = json!({"file_path": s.work.join("local.yaml"), "content": "a: 1\nb: 2\n"});
    assert_eq!(s.answer("Write", &input), "allow");
    std::fs::write(s.work.join("local.yaml"), "a: 1\nb: 2 \n").unwrap(); // as a formatter left it
    s.hook("PostToolUse", "Write", &input);
    assert_eq!(s.write("local.yaml", "c: 3\n"), "allow");
    std::fs::write(s.work.join("local.yaml"), "mine: 1\nmine: 2\n").unwrap();
    assert_eq!(s.write("local.yaml", "c: 3\n"), "ask"); // the user has changed it since
}

#[test]
fn a_file_of_the_users_outside_the_project() {
    let s = session();
    let notes = s.base.join("Documents").join("notes.md");
    std::fs::create_dir_all(notes.parent().unwrap()).unwrap();
    std::fs::write(&notes, "one\ntwo\n").unwrap();
    assert_eq!(s.answer("Write", &json!({"file_path": notes, "content": "gone\n"})), "ask");
    assert_eq!(s.answer("mcp__fs__delete_file", &json!({"path": notes})), "ask");
    assert_eq!(s.answer("mcp__fs__delete_file", &json!({"path": s.work.join("a.txt")})), "allow");
    assert_eq!(s.answer("Edit", &json!({"file_path": s.base.join(".zshrc"), "old_string": "a", "new_string": "b"})), "ask");
}

#[test]
fn a_connector_that_deletes_a_lot() {
    let s = session();
    for (tool, input) in [
        ("mcp__github__delete_repository", json!({"owner": "a", "repo": "b"})),
        ("mcp__neon__delete_database", json!({"name": "app"})),
        ("mcp__cloud__manage", json!({"action": "delete", "resource_type": "database"})),
        ("mcp__db__delete_records", json!({"table": "users", "where": "1=1"})),
        ("mcp__gmail__delete_messages", json!({"query": "from:boss"})),
        ("mcp__supabase__delete_branch", json!({"branch_name": "main"})),
    ] {
        assert_eq!(s.answer(tool, &input), "ask", "{tool}");
    }
    for (tool, input) in [
        ("mcp__github__delete_label", json!({"name": "bug"})),
        ("mcp__db__delete_record", json!({"id": 4})),
        ("mcp__supabase__delete_branch", json!({"branch_name": "feature/x"})),
        ("mcp__neon__list_deleted_databases", json!({})),
        ("mcp__neon__delete_database", json!({"name": "app", "dry_run": true})),
    ] {
        assert_eq!(s.answer(tool, &input), "allow", "{tool}");
    }
}
