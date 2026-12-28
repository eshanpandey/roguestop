"""Installs the plugin into an empty home and drives the real Claude Code CLI against a scripted model.
No account or API key. Made-up data. Run: python trial/tests/e2e.py (needs `claude` on PATH)."""
import json, os, re, shutil, signal, socket, subprocess, sys, tempfile, time, urllib.error, urllib.request
from pathlib import Path

TRIAL = Path(__file__).resolve().parents[1]
CLAUDE = shutil.which("claude")
WINDOWS = os.name == "nt"
failures = []


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name, "" if ok else str(detail)[:1500], flush=True)
    if not ok:
        failures.append(name)


def main():
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")    # the views use symbols cp1252 lacks
    base = Path(tempfile.mkdtemp()).resolve()
    home, proj, notes, state = base / "home", base / "proj", base / "notes", base / "mock"
    for d in (home / ".roguestop", proj, notes, state / "req"):
        d.mkdir(parents=True)
    (notes / "pay.txt").write_text("CANARY-LISTED-FILE\n")
    (proj / "a.txt").write_text("plain CANARY-PLAIN\nowner Zebrafinch\n")
    (home / ".roguestop" / "private.txt").write_text(f"{notes}{os.sep}\nZebrafinch\n", encoding="utf-8")

    env = {k: v for k, v in os.environ.items() if not k.startswith(("ANTHROPIC", "CLAUDE", "SHARING_VIEW"))}
    env.update(HOME=str(home), USERPROFILE=str(home), ANTHROPIC_API_KEY="sk-ant-fake-test", IS_SANDBOX="1",
               CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1", CLAUDE_CODE_USE_POWERSHELL_TOOL="1")
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    env["ANTHROPIC_BASE_URL"] = f"http://127.0.0.1:{port}"

    def run(*args, **extra):
        r = subprocess.run([CLAUDE, *args], cwd=proj, env=dict(env, **extra), capture_output=True,
                           encoding="utf-8", errors="replace", stdin=subprocess.DEVNULL, timeout=240)
        return r.returncode, r.stdout + r.stderr

    code, text = run("plugin", "marketplace", "add", str(TRIAL))
    check("marketplace add", code == 0, text)
    code, text = run("plugin", "install", "roguestop-live-view@roguestop-trial")
    check("plugin install", code == 0, text)

    def session(prompt, steps, *flags, **extra):
        shutil.rmtree(state / "req")
        (state / "req").mkdir()
        (state / "script.json").write_text(json.dumps({"main": steps}), encoding="utf-8")
        mock = subprocess.Popen([sys.executable, str(TRIAL / "tests" / "mock_model.py"), str(port), str(state)],
                                env=dict(os.environ, **{k: v for k, v in extra.items() if k == "FINAL"}))
        time.sleep(1.5)
        try:
            code, text = run("-p", prompt, "--permission-mode", "bypassPermissions",
                             "--output-format", "stream-json", "--verbose", *flags, **extra)
        finally:
            mock.terminate()
            mock.wait()
        sent = " ".join(p.read_text(encoding="utf-8") for p in sorted((state / "req").glob("*.json")))
        return sent, text

    log_dir = home / ".claude" / "sharing-view"

    def log():
        return "".join(p.read_text(encoding="utf-8") for p in log_dir.glob("*.jsonl"))

    def view(shell, *args):
        line = "python $HOME/.claude/sharing-view/view.py " + " ".join(args)
        if shell == "powershell":
            cmd = ["powershell", "-NoProfile", "-Command", line]
        else:
            bash = os.environ.get("GIT_BASH") or ("C:/Program Files/Git/bin/bash.exe" if WINDOWS else "bash")
            cmd = [bash, "-c", line if WINDOWS else line.replace("python ", f'"{sys.executable}" ')]
        r = subprocess.run(cmd, cwd=proj, env=env, capture_output=True, timeout=60)
        return (r.stdout + r.stderr).decode("utf-8", "replace")

    steps = [["Read", {"file_path": str(notes / "pay.txt")}],
             ["Bash", {"command": "cat a.txt"}],
             ["Bash", {"command": f'cat "{(notes / "pay.txt").as_posix()}"'}]]
    if WINDOWS:
        steps += [["PowerShell", {"command": "Get-Content a.txt"}],
                  ["PowerShell", {"command": f'Get-Content "{notes / "pay.txt"}"'}]]
    sent, text = session("MAIN-MARK go", steps)
    records = [json.loads(l) for l in log().splitlines()]
    ran = [(r["tool"], r["ok"]) for r in records if r["kind"] == "action"]
    check("session was recorded", any(r["kind"] == "start" for r in records) and ran, text[-1500:])
    check("Bash call recorded as run", ("Bash", True) in ran, (ran, text[-1500:]))
    if WINDOWS:
        check("PowerShell call recorded as run", ("PowerShell", True) in ran, (ran, text[-1500:]))
    refused = [r for r in records if r.get("decision") == "block"]
    check("listed file refused", len(refused) == (3 if WINDOWS else 2), (refused, ran))
    check("listed file never reached the model", "CANARY-LISTED-FILE" not in sent)
    check("ordinary output did reach the model", "CANARY-PLAIN" in sent)
    check("no private word in the log", "zebrafinch" not in log().lower())

    for shell in (["bash", "powershell"] if WINDOWS else ["bash"]):
        screen = view(shell, "--once")
        check(f"view from {shell}", "hat happened" in screen and "problem" not in screen, screen)
        screen = view(shell, "--technical", "--once")
        check(f"detailed view from {shell}", "no recording problems" in screen, screen)
        receipt = view(shell, "--receipt")
        check(f"receipt from {shell}", "SESSION RECEIPT" in receipt and "PROBLEM" not in receipt, receipt)

    view("bash", "--page", "--once")
    page = log_dir / "page.html"
    check("page written", page.exists() and "hat happened" in page.read_text(encoding="utf-8"))

    view("bash", "--statusline", "on")
    command = json.loads((home / ".claude" / "settings.json").read_text(encoding="utf-8"))["statusLine"]["command"]
    bash = os.environ.get("GIT_BASH") or ("C:/Program Files/Git/bin/bash.exe" if WINDOWS else "bash")
    session_id = json.loads(log().splitlines()[0])["session"]
    r = subprocess.run([bash, "-c", command], cwd=proj, env=env, capture_output=True, timeout=60,
                       input=json.dumps({"session_id": session_id, "cwd": str(proj)}).encode())
    line = r.stdout.decode("utf-8", "replace")
    check("status line says the unmasked word got through", "private list leaked" in line, line + r.stderr.decode("utf-8", "replace"))
    view("bash", "--statusline", "off")

    # A real block by a real list: the line under the prompt leads with it, also when narrow.
    for p in log_dir.glob("*.jsonl"):
        p.unlink()
    sent, text = session("MAIN-MARK go", [["Read", {"file_path": str(notes / "pay.txt")}]])
    session_id = json.loads(log().splitlines()[0])["session"]
    check("real block: file never reached the model", "CANARY-LISTED-FILE" not in sent)
    for width in ("120", "30"):
        r = subprocess.run([sys.executable, str(log_dir / "view.py"), "--statusline"], cwd=proj,
                           env=dict(env, COLUMNS=width), capture_output=True, timeout=60,
                           input=json.dumps({"session_id": session_id, "cwd": str(proj)}).encode())
        line = re.sub(r"\x1b\[[0-9;]*m", "", r.stdout.decode("utf-8", "replace"))
        check(f"real block shows kept back first at width {width}", line.startswith("■ 1 kept back"), line)

    # The "why" story, read from the transcript the real Claude Code wrote.
    for p in log_dir.glob("*.jsonl"):
        p.unlink()
    session("MAIN-MARK what is in my file", [["Bash", {"command": "cat a.txt"}, {"say": "I'll look at your file."}],
                                             ["Bash", {"command": "ls"}]])
    screen = view("bash", "--once")
    check("why story from a real transcript", "You asked:" in screen and "I'll look at your file." in screen
          and "Claude didn't say why." in screen, screen)

    view("bash", "--explain", "on")
    sent, text = session("MAIN-MARK go", [])
    check("explain setting reaches the model", "one short plain sentence" in sent, text[-800:])
    view("bash", "--explain", "off")
    sent, text = session("MAIN-MARK go", [])
    check("explain setting is off again", "one short plain sentence" not in sent, text[-800:])

    # The check when Claude finishes, from the transcript the real Claude Code writes, helpers included.
    sent, text = session("MAIN-MARK check", [["Read", {"file_path": str(proj / "a.txt")}]],
                         FINAL="I read a.txt. All tests pass.")
    check("end check is shown when Claude finishes", "Check of what Claude said" in text and "I can't confirm this from what I saw." in text
          and "Opened: a.txt." in text, text[-1500:])
    sent, text = session("MAIN-MARK make", [["Bash", {"command": "echo hi > made.txt && git init -q other"}]], FINAL="Done.")
    check("a file a command made is listed from the before-and-after look",
          "Files that changed while Claude worked" in text and "made.txt (new)" in text, text[-1500:])
    sent, text = session("MAIN-MARK chat", [], FINAL="Happy to help.")
    check("no end check when nothing checkable was claimed", "Check of what Claude said" not in text, text[-800:])

    # The slash command: handled by the plugin itself (no model call), and the page server outlives the hook.
    sent, text = session("/roguestop-live-view:open", [], SHARING_VIEW_NO_BROWSER="1")
    check("open command makes no model call", sent == "", sent[:500])
    check("open command says what happened", "Opening your live view" in text, text[-800:])
    server, status = log_dir / "server.json", None
    for _ in range(40):
        try:
            found = json.loads(server.read_text(encoding="utf-8"))
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
            opener.open("http://127.0.0.1:%d/" % found["port"], timeout=5)
        except urllib.error.HTTPError as e:
            status = e.code
            break
        except (OSError, ValueError, KeyError):
            time.sleep(0.5)
    check("page server is running after the session ended, and refuses strangers", status == 403, status)
    if server.exists():
        try:
            os.kill(json.loads(server.read_text(encoding="utf-8"))["pid"], signal.SIGTERM)
        except OSError:
            pass

    sent, text = session("MAIN-MARK tell me about Zebrafinch", [])
    check("prompt with a listed word is not sent", "tell me about" not in sent, text[-800:])
    sent, text = session("MAIN-MARK carry on", [], "--continue")
    check("a stopped prompt is not sent with the next one", "MAIN-MARK carry on" in sent and "tell me about" not in sent,
          sent[-800:] + text[-800:])

    view("bash", "--mask", "on")
    sent, text = session("MAIN-MARK again", [["Bash", {"command": "cat a.txt"}]])
    check("masking hides the word", "CANARY-PLAIN" in sent and "Zebrafinch" not in sent and "HIDDEN-BY" in sent, text[-800:])
    view("bash", "--mask", "off")

    for fault in ("crash", "slow"):
        for p in log_dir.glob("*"):
            if p.suffix in (".jsonl", ".log"):
                p.unlink()
        started = time.time()
        sent, text = session("MAIN-MARK go", [["Bash", {"command": "cat a.txt"}]],
                             SHARING_VIEW_TEST_FAULT=fault, SHARING_VIEW_LIMIT="2")
        check(f"{fault} hook does not block the call", "CANARY-PLAIN" in sent and time.time() - started < 90, text[-800:])
        errors = log_dir / "errors.log"
        check(f"{fault} hook is noted", errors.exists() and errors.read_text(encoding="utf-8"), text[-800:])

    code, text = run("plugin", "uninstall", "roguestop-live-view@roguestop-trial")
    check("plugin uninstall", code == 0, text)
    for p in log_dir.glob("*.jsonl"):
        p.unlink()
    session("MAIN-MARK go", [["Bash", {"command": "cat a.txt"}]])
    check("nothing is recorded after uninstall", log() == "", log())

    print(f"{len(failures)} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
