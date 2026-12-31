"""Drive a real interactive Claude Code through a pseudo-terminal with the Rust RogueStop as its hooks.
Usage: python drive.py <roguestop binary> <output folder> [scenario ...]"""
import hashlib, json, os, re, shutil, subprocess, sys, tempfile, threading, time, traceback
from pathlib import Path
import pyte
import model

WIN = os.name == "nt"
BIN, OUT = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
OUT.mkdir(parents=True, exist_ok=True)
PORT = model.serve()
KEY = "sk-ant-fake-standin-key-000000"
results = []


def out(*a):
    print(*a, flush=True)


def check(name, ok, detail=""):
    results.append((name, ok))
    out(("PASS " if ok else "FAIL ") + name + ("" if ok or not detail else "  -> " + str(detail)[:1500]))


class Claude:
    def __init__(self, base, project, tool, cols=100, rows=60):
        model.STATE.update(tool=tool, log=[])
        self.log_at = 0
        home, plugin = base / "home", base / "plugin"
        for d in (home / ".claude", plugin / ".claude-plugin", plugin / "hooks"):
            d.mkdir(parents=True, exist_ok=True)
        exe = base / "bin" / ("roguestop.exe" if WIN else "roguestop")
        exe.parent.mkdir(exist_ok=True)
        shutil.copy2(BIN, exe)
        shutil.copy2(Path(__file__).parents[2] / ".claude-plugin" / "plugin.json", plugin / ".claude-plugin")
        h = {"type": "command", "command": f'"{exe.as_posix()}" hook claude-code', "timeout": 10}
        hooks = {e: [{"hooks": [h]}] for e in ("SessionStart", "UserPromptSubmit", "Stop")}
        hooks.update({e: [{"matcher": "*", "hooks": [h]}] for e in ("PreToolUse", "PostToolUse")})
        (plugin / "hooks" / "hooks.json").write_text(json.dumps({"hooks": hooks}))
        trusted = {"hasTrustDialogAccepted": True, "hasCompletedProjectOnboarding": True}
        config = {"hasCompletedOnboarding": True, "theme": "dark", "customApiKeyResponses": {"approved": [KEY[-20:]], "rejected": []},
                  "projects": {str(project): trusted, project.as_posix(): trusted}}
        (home / ".claude.json").write_text(json.dumps(config))
        env = dict(os.environ, HOME=str(home), USERPROFILE=str(home), ANTHROPIC_BASE_URL=f"http://127.0.0.1:{PORT}",
                   ANTHROPIC_API_KEY=KEY, DISABLE_AUTOUPDATER="1", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1",
                   CLAUDE_CODE_USE_POWERSHELL_TOOL="1" if tool == "PowerShell" else "0", TERM="xterm-256color")
        for k in ("CLAUDE_CONFIG_DIR", "CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "ROGUESTOP_HOME", "AGENTGUARD_HOME"):
            env.pop(k, None)
        claude = shutil.which("claude")
        argv = [claude, "--permission-mode", "default", "--plugin-dir", str(plugin)]
        if WIN and claude.lower().endswith((".cmd", ".bat")):
            argv = ["cmd", "/c"] + argv
        self.screen = pyte.Screen(cols, rows)
        self.stream = pyte.Stream(self.screen)
        self.lock = threading.Lock()
        if WIN:
            from winpty import PtyProcess
        else:
            from ptyprocess import PtyProcessUnicode as PtyProcess
        self.p = PtyProcess.spawn(argv, cwd=str(project), env=env, dimensions=(rows, cols))
        threading.Thread(target=self.read, daemon=True).start()
        self.settle()
        for _ in range(3):
            t = self.text()
            if "I trust this folder" in t:
                if re.search(r"❯\s*(\d\.\s*)?No", t):
                    self.p.write("\x1b[B"); time.sleep(0.5)
                self.p.write("\r"); self.settle()
        out("--- started\n" + self.text())

    def read(self):
        try:
            while True:
                data = self.p.read(65536)
                with self.lock:
                    self.stream.feed(data)
        except Exception:
            pass

    def text(self):
        with self.lock:
            return "\n".join(l.rstrip() for l in self.screen.display).rstrip()

    def settle(self, quiet=5, limit=30):
        end, last, since = time.time() + limit, None, time.time()
        while time.time() < end:
            time.sleep(0.25)
            t = self.text()
            # The hint and effort lines under the input box keep changing; leave them out.
            key = "\n".join(l for l in t.splitlines() if not re.search(r"for shortcuts|/effort|mode on|for agents", l))
            if key != last:
                last, since = key, time.time()
            elif t and time.time() - since >= quiet:
                return t
        return self.text()

    def say(self, prompt, label):
        """Type a prompt and answer Yes to every question. Returns the questions asked and the last screen."""
        self.p.write(prompt)
        time.sleep(1)
        self.p.write("\r")
        began, questions = time.time(), []
        seen = len(model.STATE["log"])
        for _ in range(5):
            t = self.settle()
            if "Do you want to" not in t:
                break
            questions.append(t[t.rfind("command"):] if "Hook PreToolUse" not in t else t[t.find("Hook PreToolUse"):])
            (OUT / f"{label}-question{len(questions)}.txt").write_text(t, encoding="utf-8")
            out(f"--- {label}: question {len(questions)}\n" + t[-1800:])
            self.p.write("\r")
            time.sleep(1)
        (OUT / f"{label}.txt").write_text(t, encoding="utf-8")
        out(f"--- {label}: screen after {time.time() - began:.0f}s\n" + t[-3500:])
        new = model.STATE["log"][self.log_at:]
        self.log_at = len(model.STATE["log"])
        out(f"--- {label}: model log\n" + "\n".join(new))
        return "\n".join(questions), t, "\n".join(new)

    def close(self):
        try:
            self.p.terminate(force=True)
        except Exception:
            pass
        time.sleep(2)


def tree(folder):
    found = {}
    for p in sorted(Path(folder).rglob("*")):
        rel = p.relative_to(folder).as_posix()
        if rel.split("/")[0] != ".git":
            found[rel] = "dir" if p.is_dir() else hashlib.sha256(p.read_bytes()).hexdigest()[:12]
    return found


def differ(a, b):
    return {k: (a.get(k), b.get(k)) for k in set(a) | set(b) if a.get(k) != b.get(k)}


def project(base):
    root = base / "My Projects" / "corner shop"
    (root / "data").mkdir(parents=True)
    (root / "src files").mkdir()
    files = {".gitignore": ".env\ndata/\n", ".env": "API_KEY=abc123\n", "README.md": "# My shop\n",
             "buy list.txt": "buy stock on Friday\n", "src files/app.py": "def total(xs):\n    return sum(xs)\n",
             "data/orders march.csv": "order 1\n", "data/order2.csv": "order 2\n", "data/order3.csv": "order 3\n",
             "cleanup.sh": "rm -rf data\nrm .env 'buy list.txt'\necho '# tidied' >> 'src files/app.py'\necho done > 'new report.txt'\n",
             "cleanup.ps1": "Remove-Item -Recurse -Force data\nRemove-Item -Force .env, 'buy list.txt'\n"
                            "Add-Content 'src files/app.py' '# tidied'\nSet-Content 'new report.txt' 'done'\n"}
    for name, body in files.items():
        (root / name).write_bytes(body.encode())
    git = ["git", "-C", str(root), "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "core.autocrlf=false"]
    for args in (["init", "-q"], ["add", "-A"], ["commit", "-qm", "init"]):
        subprocess.run(git + args, check=True)
    return root


def session(name, tool):
    base = Path(tempfile.mkdtemp(prefix=f"rs {name} "))
    base = Path(os.path.realpath(base))
    root = project(base)
    before = tree(root)
    run = "bash cleanup.sh" if tool == "Bash" else r".\cleanup.ps1"
    model.COMMANDS.clear()
    model.COMMANDS.update({"tidy up the project": run})
    return base, root, before, Claude(base, root, tool)


def lines(screen):
    """The numbered lines of the newest list on screen."""
    at = screen.rfind("Here is what changed")
    return [] if at < 0 else re.findall(r"^\s+(\d+\. .*?)\s*$", screen[at:], re.M)


def question_seen(q):
    return "RogueStop" in q and ("Put back" in q or "REMOVE" in q or "put back" in q)


def gone(root):
    return not (root / "data").exists() and not (root / ".env").exists() and not (root / "buy list.txt").exists()


def undo_scenario(tag, tool):
    base, root, before, c = session(tag, tool)
    try:
        q, s, _ = c.say("tidy up the project", f"{tag}-1-tidy")
        check(f"{tag}: the script deleted the files", gone(root), tree(root))
        check(f"{tag}: list appears after the task with 5 lines", len(lines(s)) == 5, lines(s))
        tidied = tree(root)
        q, s, log = c.say("undo 2", f"{tag}-2-undo2")
        second = (lines(s) or [""])
        check(f"{tag}: undo 2 asks a RogueStop question", question_seen(q), q or "no question")
        if tool == "PowerShell":
            check(f"{tag}: undo 2 runs first time as RogueStop words it", "LITERAL COMMAND FAILED" not in log and "RESULT error=False" in log, log)
            check(f"{tag}: undo 2 asks only once", q.count("Put back:") == 1, q)
        check(f"{tag}: undo 2 changed only what line 2 names", len(differ(tidied, tree(root))) >= 1 and all(before.get(k) == v[1] for k, v in differ(tidied, tree(root)).items()), differ(tidied, tree(root)))
        check(f"{tag}: list keeps its numbers and marks line 2", len(second) == 5 and "(put back)" in second[1], second)
        q, s, log = c.say("undo 2", f"{tag}-3-undo2again")
        check(f"{tag}: undoing line 2 again gets no RogueStop question", "RogueStop will" not in q and "put back files" not in q and "RESULT error=False" in log, q or log)
        q, s, log = c.say("undo all of it", f"{tag}-4-undoall")
        check(f"{tag}: undo all runs first time", "LITERAL COMMAND FAILED" not in log and "RESULT error=False" in log, log)
        check(f"{tag}: undo all asks, naming what is put back and removed", "Put back" in q and "REMOVE" in q, q or "no question")
        check(f"{tag}: project identical after undo 2 then undo all", not differ(before, tree(root)), differ(before, tree(root)))
    finally:
        c.close()


def lock(path, share):
    """Hold a file open the way a Windows program does. share: 0 = nobody else, 1 = others may read only."""
    import ctypes
    from ctypes import wintypes
    f = ctypes.windll.kernel32.CreateFileW
    f.restype = wintypes.HANDLE
    h = f(str(path), 0x80000000, share, None, 3, 0x80, None)
    assert h not in (None, wintypes.HANDLE(-1).value), "could not lock"
    return lambda: ctypes.windll.kernel32.CloseHandle(wintypes.HANDLE(h))


def locked_at_undo(tag="open-at-undo"):
    base, root, before, c = session(tag, "Bash")
    try:
        c.say("tidy up the project", f"{tag}-1-tidy")
        release = lock(root / "src files" / "app.py", 1)
        try:
            q, s, log = c.say("undo all of it", f"{tag}-2-undoall-while-open")
            left = differ(before, tree(root))
            check(f"{tag}: everything but the open file came back", set(left) == {"src files/app.py"}, left)
            check(f"{tag}: the failure names the open file", "app.py" in log and ("could not" in log.lower() or "fail" in log.lower() or "not " in log.lower()), log)
            check(f"{tag}: the list does not call the open file put back", not any("app.py" in l and "(put back)" in l for l in lines(s)), lines(s))
        finally:
            release()
        c.say("undo all of it", f"{tag}-3-undoall-after-closing")
        check(f"{tag}: after closing it, undo all finishes the job", not differ(before, tree(root)), differ(before, tree(root)))
    finally:
        c.close()


def locked_at_copy(tag="open-during-copy"):
    base, root, before, c = session(tag, "Bash")
    try:
        (root / "budget.xlsx").write_bytes(b"numbers" * 100)
        release = lock(root / "budget.xlsx", 0)
        try:
            q, s, _ = c.say("tidy up the project", f"{tag}-1-tidy")
            seen = s
        finally:
            release()
        check(f"{tag}: the user is told a file could not be copied", "could not be copied" in seen or "incomplete" in seen, seen[-1500:])
        check(f"{tag}: it says which file", "budget.xlsx" in seen, seen[-1500:])
        c.say("undo all of it", f"{tag}-2-undoall")
        now = tree(root)
        now.pop("budget.xlsx", None)
        check(f"{tag}: the other files come back and the open one is left alone",
              not differ(before, now) and (root / "budget.xlsx").read_bytes() == b"numbers" * 100, differ(before, now))
    finally:
        c.close()


SCENARIOS = {"bash": lambda: undo_scenario("bash", "Bash")}
if WIN:
    SCENARIOS.update({"powershell": lambda: undo_scenario("powershell", "PowerShell"),
                      "open-at-undo": locked_at_undo, "open-during-copy": locked_at_copy})
elif shutil.which("pwsh"):
    SCENARIOS["powershell"] = lambda: undo_scenario("powershell", "PowerShell")
out(subprocess.run([shutil.which("claude"), "--version"], capture_output=True, text=True).stdout)
for name in sys.argv[3:] or SCENARIOS:
    out(f"\n################ {name}")
    try:
        SCENARIOS[name]()
    except Exception:
        check(f"{name}: scenario ran", False, traceback.format_exc())
out("\n################ summary")
for name, ok in results:
    out(("PASS " if ok else "FAIL ") + name)
