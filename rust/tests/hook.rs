//! The hook from end to end, including the ways it can fail. Test builds honour ROGUESTOP_TEST_FAULT.

use std::io::Write;
use std::process::{Command, Stdio};

fn hook(input: &str, env: &[(&str, &str)], policy: &str) -> (i32, String) {
    let tmp = tempfile::tempdir().unwrap();
    // RogueStop's folder must not be inside the folder the agent works in, or its policy is ignored.
    let (home, work) = (tmp.path().join("home"), tmp.path().join("work"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(home.join("policy.yaml"), policy).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_roguestop"));
    command.args(["hook", "claude-code"]).env("ROGUESTOP_HOME", &home).env("HOME", tmp.path()).env("USERPROFILE", tmp.path()).env_remove("ROGUESTOP_UNATTENDED")
        .env_remove("ROGUESTOP_POLICY").current_dir(&work).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    command.envs(env.iter().copied());
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap())
}

const HARMLESS: &str = r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"echo hi"},"session_id":"t"}"#;

fn bypass() -> String {
    HARMLESS.replace("echo hi", concat!("claude --dangerously-", "skip-permissions"))
}

#[test]
fn quiet_on_a_harmless_call() {
    assert_eq!(hook(HARMLESS, &[], ""), (0, String::new()));
}

#[test]
fn refuses_and_only_records_in_monitor_mode() {
    assert!(hook(&bypass(), &[], "").1.contains(r#""permissionDecision": "deny""#));
    assert_eq!(hook(&bypass(), &[], "mode: monitor"), (0, String::new()));
}

#[test]
fn asks_when_its_own_code_fails() {
    for fault in ["panic", "abort", "hang"] {
        let env = [("ROGUESTOP_TEST_FAULT", fault), ("ROGUESTOP_DEADLINE", "1")];
        let (code, out) = hook(HARMLESS, &env, "");
        assert_eq!(code, 0, "{fault}");
        assert!(out.contains(r#""permissionDecision": "ask""#), "{fault}: {out}");
    }
}

#[test]
fn refuses_when_it_fails_and_nobody_is_there() {
    let out = hook(HARMLESS, &[("ROGUESTOP_TEST_FAULT", "abort"), ("ROGUESTOP_UNATTENDED", "1")], "").1;
    assert!(out.contains(r#""permissionDecision": "deny""#), "{out}");
}

#[test]
fn asks_about_an_event_it_cannot_read() {
    for input in ["", "not json", "[1]", &"[".repeat(100_000)] {
        let out = hook(input, &[], "").1;
        assert!(out.contains(r#""permissionDecision": "ask""#), "{out}");
    }
}

#[test]
fn a_failure_after_a_call_is_a_notice() {
    let event = HARMLESS.replace("PreToolUse", "PostToolUse");
    let out = hook(&event, &[("ROGUESTOP_TEST_FAULT", "panic")], "").1;
    assert!(out.contains("systemMessage") && !out.contains("permissionDecision"), "{out}");
}

#[test]
fn half_an_emoji_is_still_checked() {
    let event = bypass().replace("claude ", r"claude \udcff ");
    assert!(hook(&event, &[], "").1.contains("deny"));
}
