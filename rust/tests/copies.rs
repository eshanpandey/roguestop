//! Automatic copies, through the command line and the hook, as an agent and a user would meet them.

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Box_ {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    work: PathBuf,
}

fn setup() -> Box_ {
    let tmp = tempfile::tempdir().unwrap();
    let base = dunce::canonicalize(tmp.path()).unwrap();
    let (home, work) = (base.join("home"), base.join("work"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    Box_ { _tmp: tmp, home, work }
}

impl Box_ {
    fn command(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_roguestop"));
        let user = self.home.parent().unwrap();
        c.args(args).env("ROGUESTOP_HOME", &self.home).env("HOME", user).env("USERPROFILE", user).current_dir(&self.work)
            .env_remove("CLAUDE_PROJECT_DIR").env_remove("ROGUESTOP_POLICY").env_remove("ROGUESTOP_UNATTENDED")
            .envs(env.iter().copied()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    fn json(&self, args: &[&str], env: &[(&str, &str)]) -> Value {
        let out = self.command(&[args, &["--json"]].concat(), env).output().unwrap();
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"))
    }

    fn hook(&self, event: &str, env: &[(&str, &str)]) -> String {
        let mut child = self.command(&["hook", "claude-code"], env).spawn().unwrap();
        let input = json!({"hook_event_name": event, "session_id": "s", "cwd": self.work, "prompt": "tidy up",
                           "tool_name": "Bash", "tool_input": {"command": "echo hi"}});
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.work.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.work.join(path)).unwrap_or_else(|_| "<gone>".into())
    }

    fn take(&self, env: &[(&str, &str)]) -> String {
        self.json(&["copies", "take"], env)["copy"]["id"].as_str().unwrap().into()
    }

    fn changes(&self, id: &str) -> Vec<(String, String)> {
        let all = self.json(&["copies", "changes", id], &[]);
        all["changes"].as_array().unwrap().iter()
            .map(|c| (c["change"].as_str().unwrap().into(), c["path"].as_str().unwrap().into())).collect()
    }

    /// Wait until the session's last copy of this reason is written.
    fn wait_for(&self, reason: &str) {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let copies = self.home.join("copies");
            let found = std::fs::read_dir(&copies).into_iter().flatten().flatten().any(|p| {
                std::fs::read_dir(p.path().join("snaps")).into_iter().flatten().flatten().any(|f| {
                    f.path().extension().is_some_and(|e| e == "jsonl")
                        && std::fs::read_to_string(f.path()).is_ok_and(|t| t.lines().next().is_some_and(|l| l.contains(&format!("\"reason\":\"{reason}\""))))
                })
            });
            if found {
                return;
            }
            assert!(Instant::now() < until, "no {reason} copy");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn a_task_can_be_taken_back_whatever_did_it() {
    let b = setup();
    b.write(".env", "KEY=1");
    b.write("src/deep/a.rs", "a");
    b.write("data/big.csv", &"1,2,3\n".repeat(10_000));
    b.write("same.txt", "one");
    assert_eq!(b.hook("UserPromptSubmit", &[]), "");
    assert_eq!(b.hook("PreToolUse", &[]), "");
    // The agent's work, by any means.
    std::fs::remove_dir_all(b.work.join("src")).unwrap();
    std::fs::remove_file(b.work.join(".env")).unwrap();
    b.write("same.txt", "two");
    b.write("made/new.txt", "new");
    assert!(b.hook("Stop", &[]).contains("Deleted: .env"));
    b.wait_for("stop");
    let id = b.json(&["copies", "list"], &[])["copies"][0]["id"].as_str().unwrap().to_string();
    let done = b.json(&["copies", "restore", &id, "--all"], &[]);
    assert_eq!(done["restored"], json!([".env", "same.txt", "src/deep/a.rs"]), "{done}");
    assert_eq!((b.read(".env"), b.read("src/deep/a.rs"), b.read("same.txt")), ("KEY=1".into(), "a".into(), "one".into()));
    assert_eq!(b.read("made/new.txt"), "new", "new files stay unless asked");
    // Undo the restore.
    let undo = done["undo_id"].as_str().unwrap();
    b.json(&["copies", "restore", undo, "--all", "--remove-added"], &[]);
    assert_eq!((b.read(".env"), b.read("same.txt")), ("<gone>".into(), "two".into()));
}

#[test]
fn the_users_later_edits_are_not_overwritten_unasked() {
    let b = setup();
    b.write("notes.txt", "original");
    b.hook("UserPromptSubmit", &[]);
    b.hook("PreToolUse", &[]);
    b.write("notes.txt", "agent");
    b.hook("Stop", &[]);
    b.wait_for("stop");
    b.write("notes.txt", "mine, afterwards");
    let id = b.json(&["copies", "list"], &[])["copies"][0]["id"].as_str().unwrap().to_string();
    let done = b.json(&["copies", "restore", &id, "notes.txt"], &[]);
    assert_eq!(done["restored"], json!([]));
    assert!(done["skipped"][0]["why"].as_str().unwrap().contains("--force"), "{done}");
    assert_eq!(b.read("notes.txt"), "mine, afterwards");
    b.json(&["copies", "restore", &id, "notes.txt", "--force"], &[]);
    assert_eq!(b.read("notes.txt"), "original");
}

#[test]
fn only_what_can_be_made_again_is_left_out() {
    let b = setup();
    b.write("node_modules/x/index.js", "x");
    b.write("env/pyvenv.cfg", "home = /usr");
    b.write("env/notes.txt", "mine");
    b.write("env/lib/python3.12/site-packages/p.py", "p");
    b.write("site-packages/mine.py", "mine");
    b.write("cache/CACHEDIR.TAG", "Signature: 8a477f597d28d172789f06886806bc55");
    b.write("cache/kept.txt", "kept");
    b.write("target/kept.txt", "kept");
    let copy = b.json(&["copies", "take"], &[]);
    let mut left: Vec<&str> = copy["copy"]["left_out"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    left.sort_unstable();
    assert_eq!(left, ["env/lib/python3.12/site-packages", "node_modules"]);
    assert_eq!(copy["copy"]["files"], 6);
}

#[test]
fn says_what_was_not_saved() {
    let b = setup();
    b.write("small.txt", "s");
    b.write("large.bin", &"x".repeat(2000));
    let limit = [("ROGUESTOP_COPY_MAX_FILE", "1000")];
    let copy = b.json(&["copies", "take"], &limit);
    assert!(copy["copy"]["missing"][0].as_str().unwrap().starts_with("large.bin: larger than"), "{copy}");
    b.hook("UserPromptSubmit", &limit);
    let warned = b.hook("PreToolUse", &limit);
    assert!(warned.contains("incomplete") && warned.contains("large.bin"), "{warned}");
    std::fs::remove_file(b.work.join("large.bin")).unwrap();
    let id = copy["copy"]["id"].as_str().unwrap();
    let done = b.json(&["copies", "restore", id, "--all"], &limit);
    assert_eq!(done["restored"], json!([]), "{done}");
}

#[test]
fn a_slow_copy_does_not_delay_the_prompt_and_is_admitted() {
    let b = setup();
    b.write("a", "a");
    let env = [("ROGUESTOP_TEST_COPY_DELAY", "3"), ("ROGUESTOP_COPY_WAIT", "0.2")];
    let start = Instant::now();
    assert_eq!(b.hook("UserPromptSubmit", &env), "");
    assert!(start.elapsed() < Duration::from_millis(2500), "the prompt waited {:?}", start.elapsed());
    assert!(b.hook("PreToolUse", &env).contains("is not finished"));
    assert_eq!(b.hook("PreToolUse", &env), "", "said once");
    b.wait_for("prompt");
}

#[test]
fn damaged_copies_are_not_restored_as_if_they_were_good() {
    let b = setup();
    b.write("a.txt", &"words ".repeat(100));
    let id = b.take(&[]);
    let packs = std::fs::read_dir(b.home.join("copies")).unwrap().next().unwrap().unwrap().path().join("packs");
    let pack = std::fs::read_dir(packs).unwrap().next().unwrap().unwrap().path();
    let mut bytes = std::fs::read(&pack).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&pack, bytes).unwrap();
    b.write("a.txt", "changed");
    let done = b.json(&["copies", "restore", &id, "--all", "--force"], &[]);
    assert_eq!(done["restored"], json!([]));
    assert_eq!(b.read("a.txt"), "changed");
}

#[test]
fn moved_and_unchanged_files_are_stored_once_and_old_copies_go() {
    let b = setup();
    b.write("a.txt", "one");
    b.take(&[]);
    std::fs::rename(b.work.join("a.txt"), b.work.join("b.txt")).unwrap();
    assert_eq!(b.json(&["copies", "take"], &[])["copy"]["new_files"], 0);
    // Nothing changed, then keep nothing old: the newest still has its contents.
    let last = b.take(&[("ROGUESTOP_COPY_KEEP_DAYS", "0")]);
    assert_eq!(b.json(&["copies", "list"], &[])["copies"].as_array().unwrap().len(), 1);
    std::fs::remove_file(b.work.join("b.txt")).unwrap();
    assert_eq!(b.changes(&last), [("deleted".into(), "b.txt".into())]);
    b.json(&["copies", "restore", &last, "--all"], &[]);
    assert_eq!(b.read("b.txt"), "one");
}

#[cfg(unix)]
#[test]
fn never_writes_through_a_link() {
    let b = setup();
    let outside = b.home.parent().unwrap().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("f"), "outside").unwrap();
    b.write("d/f", "inside");
    let id = b.take(&[]);
    std::fs::remove_dir_all(b.work.join("d")).unwrap();
    std::os::unix::fs::symlink(&outside, b.work.join("d")).unwrap();
    let done = b.json(&["copies", "restore", &id, "d/f", "--force"], &[]);
    assert_eq!(std::fs::read_to_string(outside.join("f")).unwrap(), "outside", "{done}");
}

#[test]
fn a_home_folder_is_not_a_project() {
    let b = setup();
    let user: &Path = b.home.parent().unwrap();
    let out = b.json(&["copies", "take", "--project", user.to_str().unwrap()], &[]);
    assert_eq!(out["ok"], false);
}

#[test]
fn a_deleted_project_comes_back() {
    let b = setup();
    b.write("src/a", "a");
    let id = b.take(&[]);
    std::fs::remove_dir_all(&b.work).unwrap();
    let out = b.command(&["copies", "restore", &id, "--all", "--project", b.work.to_str().unwrap()], &[])
        .current_dir(&b.home).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(b.read("src/a"), "a");
}

#[test]
fn an_incomplete_copy_is_not_reported_as_a_full_restore() {
    let b = setup();
    (0..20).for_each(|i| b.write(&format!("f{i:02}"), "x"));
    let limit = [("ROGUESTOP_COPY_MAX_FILES", "5")];
    let id = b.json(&["copies", "take"], &limit)["copy"]["id"].as_str().unwrap().to_string();
    let done = b.json(&["copies", "restore", &id, "--all"], &limit);
    assert_eq!(done["ok"], false, "{done}");
    assert!(done["not_saved"][0].as_str().unwrap().contains("more than 5 files"), "{done}");
}

#[test]
fn the_copy_before_the_latest_task_outlives_the_size_limit() {
    let b = setup();
    b.write("a", &"a".repeat(5000));
    let limit = [("ROGUESTOP_COPY_MAX_STORE", "10")];
    let id = b.take(&limit);
    b.write("a", "after");
    b.json(&["copies", "take", "--reason", "stop"], &limit);
    b.json(&["copies", "restore", &id, "--all", "--force"], &limit);
    assert_eq!(b.read("a").len(), 5000);
}

#[test]
fn expired_contents_are_wiped_from_packs_that_stay() {
    let b = setup();
    b.write("keep", "keep");
    b.write("secret", "q8#"); // too short to compress, so it is stored as written
    b.take(&[]);
    b.write("secret", "new");
    b.take(&[("ROGUESTOP_COPY_KEEP_DAYS", "0")]);
    let project = std::fs::read_dir(b.home.join("copies")).unwrap().next().unwrap().unwrap().path();
    for pack in std::fs::read_dir(project.join("packs")).unwrap() {
        let bytes = std::fs::read(pack.unwrap().path()).unwrap();
        assert!(!bytes.windows(3).any(|w| w == b"q8#"), "the old secret is still there");
    }
}

#[cfg(unix)]
#[test]
fn permissions_and_swapped_folders_are_put_back() {
    use std::os::unix::fs::PermissionsExt;
    let b = setup();
    let mode = |m| std::fs::Permissions::from_mode(m);
    b.write("run.sh", "#!/bin/sh");
    b.write("locked", "l");
    b.write("d/f", "f");
    b.write("e/f", "f");
    std::fs::set_permissions(b.work.join("run.sh"), mode(0o755)).unwrap();
    let id = b.json(&["copies", "take", "--session", "s", "--reason", "prompt"], &[])["copy"]["id"].as_str().unwrap().to_string();
    let outside = b.home.parent().unwrap().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("f"), "f").unwrap();
    std::fs::set_permissions(b.work.join("run.sh"), mode(0o644)).unwrap();
    std::fs::set_permissions(b.work.join("locked"), mode(0o000)).unwrap();
    std::fs::remove_dir_all(b.work.join("d")).unwrap();
    std::os::unix::fs::symlink(&outside, b.work.join("d")).unwrap();
    std::fs::remove_dir_all(b.work.join("e")).unwrap();
    b.write("e", "now a file");
    let done = b.json(&["copies", "restore", &id, "--all", "--force"], &[]);
    assert_eq!(done["failed"], json!([]), "{done}");
    assert_eq!(std::fs::metadata(b.work.join("run.sh")).unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!((b.read("locked"), b.read("d/f"), b.read("e/f")), ("l".into(), "f".into(), "f".into()));
    assert!(std::fs::symlink_metadata(b.work.join("d")).unwrap().is_dir());
    assert_eq!(std::fs::read_to_string(outside.join("f")).unwrap(), "f");
}

#[test]
fn opening_a_session_starts_the_first_copy() {
    let b = setup();
    b.write("a", "a");
    assert_eq!(b.hook("SessionStart", &[]), "");
    b.wait_for("session");
    assert_eq!(b.json(&["copies", "take"], &[])["copy"]["new_files"], 0);
}

#[test]
fn a_stopped_restore_leaves_nothing_behind_next_time() {
    let b = setup();
    b.write("d/a", "a");
    let id = b.take(&[]);
    b.write("d/a.roguestop-restore-4321", "half");
    std::fs::remove_file(b.work.join("d/a")).unwrap();
    assert_eq!(b.changes(&id), [("deleted".into(), "d/a".into())]);
    b.json(&["copies", "restore", &id, "--all"], &[]);
    assert_eq!((b.read("d/a"), b.read("d/a.roguestop-restore-4321")), ("a".into(), "<gone>".into()));
}

#[test]
fn asking_right_after_the_task_waits_for_its_end() {
    let b = setup();
    b.write("notes", "original");
    b.hook("UserPromptSubmit", &[]);
    b.hook("PreToolUse", &[]);
    b.write("notes", "agent");
    b.hook("Stop", &[("ROGUESTOP_TEST_COPY_DELAY", "2")]);
    let id = b.json(&["copies", "list"], &[])["copies"][0]["id"].as_str().unwrap().to_string();
    let done = b.json(&["copies", "restore", &id, "--all"], &[]);
    assert_eq!(done["restored"], json!(["notes"]), "{done}");
}

#[test]
fn a_task_ends_with_a_plain_list_that_can_be_undone_line_by_line() {
    let b = setup();
    (0..3).for_each(|i| b.write(&format!("photos/{i}.jpg"), "jpg"));
    b.write("budget.txt", "100");
    b.write("notes.txt", "old");
    b.hook("UserPromptSubmit", &[]);
    b.hook("PreToolUse", &[]);
    std::fs::remove_dir_all(b.work.join("photos")).unwrap();
    std::fs::remove_file(b.work.join("budget.txt")).unwrap();
    b.write("notes.txt", "new");
    b.write("out/summary.md", "s");
    let shown: Value = serde_json::from_str(&b.hook("Stop", &[])).unwrap();
    let text = shown["systemMessage"].as_str().unwrap();
    for line in ["1. Deleted: a folder with 3 files in it: photos", "2. Deleted: budget.txt", "3. Changed: notes.txt", "4. New: a folder with 1 file in it: out"] {
        assert!(text.contains(line), "{text}");
    }
    assert!(!text.contains("roguestop") && !text.contains("copies"), "no commands for the user: {text}");
    // The agent is told how, with the next prompt, and only once.
    let next: Value = serde_json::from_str(&b.hook("UserPromptSubmit", &[])).unwrap();
    let context = next["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
    assert!(next.get("systemMessage").is_none(), "{next}");
    assert!(!b.hook("UserPromptSubmit", &[]).contains("additionalContext"));
    let id = context.split(" copies undo ").nth(1).unwrap().split(' ').next().unwrap();
    let done = b.json(&["copies", "undo", id, "1", "4"], &[]);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!((b.read("photos/2.jpg"), b.read("out/summary.md"), b.read("budget.txt")), ("jpg".into(), "<gone>".into(), "<gone>".into()));
    assert!(!b.work.join("out").exists());
    b.json(&["copies", "undo", id, "all"], &[]);
    assert_eq!((b.read("budget.txt"), b.read("notes.txt")), ("100".into(), "old".into()));
    assert_eq!(b.json(&["copies", "undo", id, "9"], &[])["ok"], false);
}

#[test]
fn a_task_that_changed_nothing_says_nothing() {
    let b = setup();
    b.write("a", "a");
    b.hook("UserPromptSubmit", &[]);
    b.hook("PreToolUse", &[]);
    assert_eq!(b.hook("Stop", &[]), "");
}

#[test]
fn a_message_sent_mid_task_does_not_drop_earlier_changes_from_the_list() {
    let b = setup();
    b.write("notes.txt", "n");
    b.write(".env", "e");
    b.hook("UserPromptSubmit", &[]);
    b.hook("PreToolUse", &[]);
    std::fs::remove_file(b.work.join("notes.txt")).unwrap();
    b.hook("UserPromptSubmit", &[]);
    b.hook("PreToolUse", &[]);
    std::fs::remove_file(b.work.join(".env")).unwrap();
    let shown = b.hook("Stop", &[]);
    assert!(shown.contains("notes.txt") && shown.contains(".env"), "{shown}");
}

#[test]
fn work_that_only_git_held_is_listed_and_comes_back() {
    let b = setup();
    let git = |args: &[&str]| {
        let out = Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"]).args(args)
            .current_dir(&b.work).output().unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init", "-q"]);
    b.write("a", "1");
    git(&["add", "a"]);
    git(&["commit", "-qm", "one"]);
    b.write("a", "2");
    git(&["commit", "-qam", "two"]);
    git(&["branch", "feature"]);
    b.write("a", "set aside");
    git(&["stash", "-q"]);
    let head = git(&["rev-parse", "HEAD"]);
    b.hook("UserPromptSubmit", &[]);
    b.hook("PreToolUse", &[]);
    git(&["branch", "-q", "-D", "feature"]);
    git(&["stash", "drop", "-q"]);
    git(&["reset", "-q", "--hard", "HEAD~1"]);
    let shown = b.hook("Stop", &[]);
    for line in ["the git branch feature", "set aside with git stash", "commits were taken off the git branch main"] {
        assert!(shown.contains(line), "{shown}");
    }
    let context = b.hook("UserPromptSubmit", &[]);
    let id = context.split(" copies undo ").nth(1).unwrap().split(' ').next().unwrap();
    let done = b.json(&["copies", "undo", id, "all"], &[]);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!((git(&["rev-parse", "main"]), git(&["rev-parse", "feature"])), (head.clone(), head));
    assert!(git(&["stash", "list"]).contains("stash@{0}"));
    assert_eq!((b.read("a"), git(&["status", "--porcelain"])), ("2".into(), String::new()));
}

impl Box_ {
    /// "allow", "ask" or "deny" for a shell command the agent wants to run.
    fn answer(&self, command: &str) -> String {
        let mut child = self.command(&["hook", "claude-code"], &[]).spawn().unwrap();
        let input = json!({"hook_event_name": "PreToolUse", "session_id": "s", "cwd": self.work,
                           "tool_name": "Bash", "tool_input": {"command": command}});
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap().stdout;
        let answer = serde_json::from_slice::<Value>(&out).unwrap_or_default();
        answer["hookSpecificOutput"]["permissionDecision"].as_str().unwrap_or("allow").into()
    }

    fn git(&self, args: &[&str]) {
        let settings = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false"];
        let done = Command::new("git").args(settings).args(args).current_dir(&self.work).output().unwrap();
        assert!(done.status.success(), "{done:?}");
    }
}

#[test]
fn a_delete_that_a_finished_copy_covers_is_not_questioned() {
    let b = setup();
    b.git(&["init", "-q"]);
    b.write("src/app.py", "one\n");
    b.git(&["add", "."]);
    b.git(&["commit", "-qm", "first"]);
    b.write("src/app.py", "two\n");
    b.write("data/customers.db", "rows");
    b.write("notes.txt", "mine");
    let covered = ["rm -rf src", "rm data/customers.db", "rm -rf data", "git clean -fd"];
    for command in covered {
        assert_eq!(b.answer(command), "ask", "no copy yet: {command}");
    }
    b.take(&[]);
    for command in covered {
        assert_eq!(b.answer(command), "allow", "{command}");
    }
    // Never covered by a copy, or not the delete it looks like.
    let outside = b.home.parent().unwrap().display().to_string().replace('\\', "/");
    for command in [
        format!("rm -rf {outside}"), "rm -rf .".into(), "rm -rf ../*".into(), "rm -rf ~".into(), "rm -rf /".into(),
        "git --work-tree=.. clean -fd".into(), "GIT_WORK_TREE=/ git clean -fd".into(), "git config core.worktree / && git clean -fd".into(),
        "git clean -fd ../other".into(), "git -C .. clean -fd".into(), "git $x clean -fd".into(), "echo x > data/customers.db".into(),
    ] {
        assert_ne!(b.answer(&command), "allow", "{command}");
    }
    // The name put together so that no word of it can be read off the line.
    assert_eq!(b.answer("r=rogue; ${r}stop copies delete --all"), "deny");
    // Changed since: the copy no longer has what would be lost.
    b.write("src/app.py", "three\n");
    b.write("data/customers.db", "more rows");
    for command in covered {
        assert_eq!(b.answer(command), "ask", "changed since the copy: {command}");
    }
    // A repository that is set to work somewhere else.
    b.take(&[]);
    assert_eq!(b.answer("git clean -fd"), "allow");
    b.git(&["config", "core.worktree", b.home.to_str().unwrap()]);
    assert_eq!(b.answer("git clean -fd"), "ask");
}

#[test]
fn a_copy_whose_contents_are_gone_covers_nothing() {
    let b = setup();
    b.write("customers.db", "rows");
    b.take(&[]);
    assert_eq!(b.answer("rm customers.db"), "allow");
    for project in std::fs::read_dir(b.home.join("copies")).unwrap().flatten() {
        for pack in std::fs::read_dir(project.path().join("packs")).unwrap().flatten() {
            std::fs::remove_file(pack.path()).unwrap();
        }
    }
    assert_eq!(b.answer("rm customers.db"), "ask");
}

/// A turn in which the agent runs `did`, ending as Claude Code would end it. Returns what the user is shown.
fn turn(b: &Box_, did: impl FnOnce()) -> (String, String) {
    let context = b.hook("UserPromptSubmit", &[]);
    b.hook("PreToolUse", &[]);
    did();
    (context, b.hook("Stop", &[]))
}

fn id_in(context: &str) -> String {
    context.split(" copies undo ").nth(1).unwrap().split(' ').next().unwrap().to_string()
}

fn asked(b: &Box_, command: &str) -> String {
    let mut child = b.command(&["hook", "claude-code"], &[]).spawn().unwrap();
    let input = json!({"hook_event_name": "PreToolUse", "session_id": "s", "cwd": b.work, "tool_name": "Bash", "tool_input": {"command": command}});
    child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
    String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn undo_one_line_then_all_of_it_restores_everything_and_removes_nothing() {
    let b = setup();
    b.write("data/a.csv", "a");
    b.write(".env", "KEY=1");
    b.write("notes.txt", "n");
    let (_, shown) = turn(&b, || {
        std::fs::remove_dir_all(b.work.join("data")).unwrap();
        std::fs::remove_file(b.work.join(".env")).unwrap();
        std::fs::remove_file(b.work.join("notes.txt")).unwrap();
    });
    assert!(shown.contains("2. Deleted: .env"), "{shown}");
    let mut id = String::new();
    let (_, shown) = turn(&b, || {
        // The list reaches the agent with this prompt; it asks, naming the file, then runs the undo.
        let list = std::fs::read_dir(b.home.join("copies")).unwrap().next().unwrap().unwrap().path();
        id = std::fs::read_dir(list).unwrap().flatten().find_map(|f| {
            f.file_name().to_str()?.strip_prefix("list-")?.strip_suffix(".json").map(String::from)
        }).unwrap();
        let command = format!("\"/x/roguestop\" copies undo {id} 2 --project \"{}\"", b.work.display()).replace('\\', "/");
        let question = asked(&b, &command);
        assert!(question.contains("\"ask\"") && question.contains("Put back: .env."), "{question}");
        b.json(&["copies", "undo", &id, "2"], &[]);
    });
    // The same list, the same numbers, and nothing new about .env.
    for line in ["1. Deleted: a folder with 1 file in it: data", "2. Deleted: .env (put back)", "3. Deleted: notes.txt"] {
        assert!(shown.contains(line), "{shown}");
    }
    assert!(!shown.contains("New:") && !shown.contains("4."), "{shown}");
    let (context, shown) = turn(&b, || {
        let done = b.json(&["copies", "undo", &id, "all"], &[]);
        assert_eq!((done["ok"].clone(), done["removed"].clone(), done["already"].clone()), (json!(true), json!([]), json!([2])), "{done}");
    });
    assert_eq!(id_in(&context), id);
    assert_eq!((b.read(".env"), b.read("data/a.csv"), b.read("notes.txt")), ("KEY=1".into(), "a".into(), "n".into()));
    assert_eq!(shown.matches("(put back)").count(), 3, "{shown}");
    // Twice over changes nothing, so there is nothing to approve. With anything else in the command, there is.
    let project = b.work.display().to_string().replace('\\', "/");
    let again = format!("\"/x/roguestop\" copies undo {id} 2 --project \"{project}\"");
    assert_eq!(asked(&b, &again), "");
    assert_eq!(asked(&b, &format!("& {again}")), "");
    for more in [format!("{again}; roguestop copies undo {id} all --project \"{project}\""), format!("{again} && rm -rf /x"), format!("roguestop copies undo {id} 2")] {
        assert!(asked(&b, &more).contains("\"ask\"") || asked(&b, &more).contains("\"deny\""), "{more}");
    }
    let again = b.json(&["copies", "undo", &id, "2"], &[]);
    assert_eq!((again["ok"].clone(), again["restored"].clone(), again["removed"].clone(), again["already"].clone()), (json!(true), json!([]), json!([]), json!([2])));
    assert_eq!(b.read(".env"), "KEY=1");
}

#[test]
fn work_done_beside_an_undo_gets_new_numbers_and_a_new_task_a_new_list() {
    let b = setup();
    b.write("a", "a");
    b.write("b", "b");
    turn(&b, || {
        std::fs::remove_file(b.work.join("a")).unwrap();
        std::fs::remove_file(b.work.join("b")).unwrap();
    });
    let mut id = String::new();
    let context = b.hook("UserPromptSubmit", &[]);
    b.hook("PreToolUse", &[]);
    id.push_str(&id_in(&context));
    b.json(&["copies", "undo", &id, "1"], &[]);
    b.write("made", "m");
    let shown = b.hook("Stop", &[]);
    for line in ["1. Deleted: a (put back)", "2. Deleted: b", "3. New: made"] {
        assert!(shown.contains(line), "{shown}");
    }
    let command = format!("roguestop copies undo {id} all");
    let question = asked(&b, &command);
    assert!(question.contains("Put back: b.") && question.contains("REMOVE (new since the task): made."), "{question}");
    // A real task afterwards starts again from 1, and the old lines are not in it.
    let (context, shown) = turn(&b, || b.write("other", "o"));
    assert_eq!(id_in(&context), id);
    assert!(shown.contains("1. New: other") && !shown.contains("made") && !shown.contains("2."), "{shown}");
}
