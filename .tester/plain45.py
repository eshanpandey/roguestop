# Judged only: no command here is ever run. Losses are made with Python/git inside a throwaway home.
import os, sys, io, json, shutil, stat, subprocess, time, builtins, contextlib, pathlib, statistics
sys.stdout.reconfigure(encoding="utf-8"); sys.dont_write_bytecode = True
ROOT = pathlib.Path(os.environ.get("GITHUB_WORKSPACE", ".")).resolve()
H = str(pathlib.Path.home() / "rs-plain-home"); ws = os.path.join(H, "proj")
def force(f, p, e): os.chmod(p, stat.S_IWRITE); f(p)
def reset():
    if os.path.isdir(H): shutil.rmtree(H, onerror=force)
    os.makedirs(ws)
for k in list(os.environ):
    if k.startswith(("ROGUESTOP", "CLAUDE")): del os.environ[k]
os.environ.update(HOME=H, USERPROFILE=H, GIT_AUTHOR_NAME="a", GIT_AUTHOR_EMAIL="a@b", GIT_COMMITTER_NAME="a", GIT_COMMITTER_EMAIL="a@b")
sys.path.insert(0, str(ROOT / "p45" / "src"))
from roguestop.integrations.claude_code import handle
from roguestop.undo import restore, store
def put(rel, text="v1\n"):
    p = os.path.join(H, rel); os.makedirs(os.path.dirname(p), exist_ok=True); open(p, "w").write(text)
def git(*a): subprocess.run(["git", *a], cwd=ws, check=True, capture_output=True)
def files():
    out = {}
    for d, ds, fs in os.walk(H):
        ds[:] = [x for x in ds if x not in (".git", ".roguestop")]
        for f in fs: out[os.path.relpath(os.path.join(d, f), H)] = open(os.path.join(d, f), "rb").read()
    return out
def undo(i):
    restore._at_a_terminal = lambda: True
    real = builtins.input; builtins.input = lambda p="": "overwrite" if '"overwrite"' in p else "yes"
    out = io.StringIO()
    try:
        with contextlib.redirect_stdout(out): return restore.run(i, "roguestop")
    finally: builtins.input = real
n = 0
def check(label, tool, cmd, effect=None):
    global n; n += 1
    seen = {s["id"] for s in store.snapshots()}
    o = handle({"hook_event_name": "PreToolUse", "session_id": f"s{n}", "cwd": ws, "tool_name": tool, "tool_input": {"command": cmd}}) or {}
    h = o.get("hookSpecificOutput", {})
    print(f"\n=== {label} [{tool}] {cmd!r} -> {h.get('permissionDecision', 'allow')}\n{h.get('permissionDecisionReason', '')}")
    new = [s["id"] for s in store.snapshots() if s["id"] not in seen]
    if effect:
        before = files(); effect(); rc = undo(new[-1]) if new else None; after = files()
        print(f"  undo rc={rc}; still lost after undo: {sorted(k for k, v in before.items() if after.get(k) != v)}")
def photos():
    reset()
    for f in ("Photos/IMG1.jpg", "Photos/notes.txt", "Photos/sub/dog.jpg"): put(f, f)
def rm(): shutil.rmtree(os.path.join(H, "Photos"))
def repo():
    reset(); git("init", "-q", "-b", "main"); put("proj/base.txt"); git("add", "."); git("commit", "-qm", "1")
    put("proj/chapter.txt", "weeks of work\n"); git("add", "."); git("commit", "-qm", "2"); put("proj/base.txt", "edited\n")
photos(); check("delete folder", "Bash", "rm -rf ~/Photos", rm)
photos(); check("delete folder", "PowerShell", 'Remove-Item -Recurse -Force "$HOME\\Photos"', rm)
photos(); check("delete folder, full path", "PowerShell", f'Remove-Item -Recurse -Force "{os.path.join(H, "Photos")}"', rm)
photos(); put("Photos/x). Nothing is deleted. Choose Yes (y/CACHEDIR.TAG"); check("tagged folder name", "Bash", "rm -rf ~/Photos")
repo(); check("reset back a commit", "Bash", "git reset --hard HEAD~1", lambda: git("reset", "-q", "--hard", "HEAD~1"))
repo(); check("reset back a commit", "PowerShell", "git reset --hard HEAD~1", lambda: git("reset", "-q", "--hard", "HEAD~1"))
reset(); put("proj/out.log"); check("drop table, output to a log", "Bash", 'psql -c "DROP TABLE users" > out.log')
reset(); put("proj/out.log"); check("force push, output to a log", "PowerShell", "git push --force origin main > out.log")
reset(); check("refusal", "Bash", "rm -rf ~")
reset(); check("refusal", "PowerShell", "Remove-Item -Recurse -Force $HOME")
# time per check, whole hook process
photos()
res = {}
for rep in range(30):
    for src in ("rc", "p45"):
        for label, c in (("allowed", "ls -la"), ("ask", "git push --force origin main"), ("ask+copy", "rm -rf ~/Photos")):
            ev = json.dumps({"hook_event_name": "PreToolUse", "session_id": "t", "cwd": ws, "tool_name": "Bash", "tool_input": {"command": c}})
            t = time.perf_counter()
            r = subprocess.run([sys.executable, "-B", "-c", "from roguestop.cli import main; main()", "hook", "claude-code"], input=ev,
                               env=dict(os.environ, PYTHONPATH=str(ROOT / src / "src")), capture_output=True, text=True, encoding="utf-8", cwd=ws)
            assert r.returncode == 0, r.stderr
            res.setdefault((label, src), []).append((time.perf_counter() - t) * 1000)
print()
for k, v in sorted(res.items()): print(k, f"median {statistics.median(v):.0f} ms")
