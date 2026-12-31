"""Temporary: runs the steps of docs/claude-deleted-my-files.md on throwaway files. Removed before review."""
import json, os, platform, re, shutil, subprocess, sys, tempfile
from pathlib import Path

WIN = os.name == "nt"
SHELLS = {"cmd": ["cmd", "/d", "/c"], "pwsh": ["pwsh", "-NoProfile", "-Command"]} if WIN else {"bash": ["bash", "-c"], "zsh": ["zsh", "-f", "-c"]}
ROOT = Path(tempfile.mkdtemp(prefix="rec-"))
PAGE = Path("docs/claude-deleted-my-files.md").read_text(encoding="utf-8")
SCRIPT = ROOT / "find_in_claude_logs.py"
SCRIPT.write_text(re.search(r"```python\n(.*?)```", PAGE, re.S).group(1), encoding="utf-8")
os.environ.update(GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.invalid", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@example.invalid")
failed = []

def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[-600:]}]"), flush=True)
    if not ok:
        failed.append(name)

def sh(shell, command, cwd):
    args = f'cmd /d /s /c "{command}"' if shell == "cmd" else SHELLS[shell] + [command]
    p = subprocess.run(args, cwd=cwd, capture_output=True, text=True, errors="replace")
    return p.returncode, p.stdout + p.stderr

def git(cwd, *a):
    return subprocess.run(["git", *a], cwd=cwd, capture_output=True, text=True, check=True).stdout.strip()

def text(p):
    return p.read_text().replace("\r\n", "\n") if p.exists() else None

def repo(shell, name):
    d = ROOT / shell / name
    d.mkdir(parents=True)
    git(d, "init", "-q")
    (d / "sub").mkdir()
    (d / "sub" / "a.txt").write_text("base\n")
    git(d, "add", "-A")
    git(d, "commit", "-qm", "base")
    return d

for s in SHELLS:
    d = repo(s, "deleted")
    (d / "sub" / "a.txt").unlink()
    rc, out = sh(s, "git status && git reflog && git ls-files --deleted", d)if s != "pwsh" else sh(s, "git status; git reflog; git ls-files --deleted", d)
    check(f"{s}: list deleted", "sub/a.txt" in out, out)
    rc, out = sh(s, "git restore -- sub/a.txt", d)
    check(f"{s}: git restore", text(d / "sub" / "a.txt") == "base\n", out)

    git(d, "rm", "-q", "sub/a.txt"); git(d, "commit", "-qm", "remove")
    rc, out = sh(s, "git log --diff-filter=D --oneline -- sub/a.txt", d)
    h = out.split()[0] if out.split() else "none"
    rc, out = sh(s, f"git restore --source={h}~1 -- sub/a.txt", d)
    check(f"{s}: restore from before a committed delete", text(d / "sub" / "a.txt") == "base\n", out)

    d = repo(s, "staged")
    (d / "s.txt").write_text("STAGED-ONLY\n"); git(d, "add", "s.txt"); git(d, "reset", "-q", "--hard")
    rc, out = sh(s, "git fsck --lost-found", d)
    found = list((d / ".git" / "lost-found" / "other").glob("*"))
    check(f"{s}: staged file found in lost-found/other", any("STAGED-ONLY" in f.read_text() for f in found), out)

    d = repo(s, "reset")
    (d / "b.txt").write_text("c2\n"); git(d, "add", "b.txt"); git(d, "commit", "-qm", "two"); h = git(d, "rev-parse", "--short", "HEAD")
    git(d, "reset", "-q", "--hard", "HEAD~1")
    rc, out = sh(s, "git reflog", d)
    check(f"{s}: reflog shows lost commit", h in out, out)
    rc, out = sh(s, f"git branch rescue {h}", d)
    check(f"{s}: rescue branch", rc == 0 and git(d, "show", "rescue:b.txt") == "c2", out)

    d = repo(s, "stash")
    (d / "sub" / "a.txt").write_text("work\n"); git(d, "stash", "-q"); git(d, "stash", "drop", "-q")
    rc, out = sh(s, "git fsck --lost-found", d)
    ids = [f.name for f in (d / ".git" / "lost-found" / "commit").glob("*")]
    wip = [i for i in ids if "WIP on" in sh(s, f"git show {i}", d)[1]]
    check(f"{s}: dropped stash found", len(wip) == 1, out)
    rc, out = sh(s, f"git stash apply {wip[0] if wip else 'none'}", d)
    check(f"{s}: stash apply", text(d / "sub" / "a.txt") == "work\n", out)

    d = repo(s, "clean")
    (d / "u.txt").write_text("NEVER\n"); git(d, "clean", "-qfd"); sh(s, "git fsck --lost-found", d)
    check(f"{s}: untracked file is NOT recoverable", not any("NEVER" in f.read_text(errors="replace") for f in (d / ".git" / "lost-found").rglob("*") if f.is_file()))

# A made-up session log in the shape Claude Code writes.
logs = ROOT / "claude copy" / "projects" / "C--Users-x-proj"
logs.mkdir(parents=True)
src = (r"C:\Users\someone\Documents\a fairly long folder name for a project\services\reporting\report.py" if WIN
       else "/Users/someone/Documents/a fairly long folder name for a project/services/reporting/report.py")
body = "print('caf\u00e9 \u2192 ok')\nline two\n"
def row(n, role, block):
    return json.dumps({"type": role, "timestamp": f"2026-12-30T10:00:0{n}.000Z", "message": {"content": [block]}}, ensure_ascii=False)
(logs / "s.jsonl").write_text("\n".join([
    row(1, "assistant", {"type": "tool_use", "id": "w", "name": "Write", "input": {"file_path": src, "content": body}}),
    row(2, "assistant", {"type": "tool_use", "id": "e", "name": "Edit", "input": {"file_path": src, "old_string": "line two", "new_string": "line 2"}}),
    row(3, "assistant", {"type": "tool_use", "id": "r", "name": "Read", "input": {"file_path": src}}),
    row(4, "user", {"type": "tool_result", "tool_use_id": "r", "content": "1\tprint('caf\u00e9 \u2192 ok')\n2\tline 2\n"}),
]) + "\n", encoding="utf-8")
projects = logs.parent
pythons = ["python"] if WIN else ["python3", "/usr/bin/python3"]
n = 0
for s in SHELLS:
    for py in pythons:
        for wanted in ["report.py", "reporting\\report.py", "reporting/report.py"]:
            n += 1
            out_dir = ROOT / "recovered files on another drive" / f"run-{n}"
            rc, out = sh(s, f'{py} "{SCRIPT}" "{wanted}" "{out_dir}" "{projects}"', ROOT)
            got = [p.read_bytes().decode("utf-8") for p in out_dir.glob("*__written.txt")] if out_dir.exists() else []
            reads = [p.read_bytes().decode("utf-8") for p in out_dir.glob("*__read.txt")] if out_dir.exists() else []
            check(f"{s}: script with {py}, searching {wanted}", rc == 0 and got == [body] and reads == [body.replace("line two", "line 2")] and all(len(p.name) <= 100 for p in out_dir.iterdir()), out + repr((got, reads)))

# No-install search commands (candidates for the page).
if WIN:
    os.environ["USERPROFILE"] = str(ROOT / "home")
    shutil.copytree(projects, ROOT / "home" / ".claude" / "projects")
    rc, out = sh("pwsh", 'Get-ChildItem "$env:USERPROFILE\\.claude\\projects" -Recurse -Filter *.jsonl | Select-String -SimpleMatch "report.py" -List | ForEach-Object Path', ROOT)
    check("pwsh: search logs without Python", "s.jsonl" in out, out)
else:
    os.environ["HOME"] = str(ROOT / "home")
    shutil.copytree(projects, ROOT / "home" / ".claude" / "projects")
    for s in SHELLS:
        rc, out = sh(s, 'grep -rlF "report.py" ~/.claude/projects', ROOT)
        check(f"{s}: search logs without Python", "s.jsonl" in out, out)
    rc, out = sh("bash", f'python3 "{SCRIPT}" report.py "{ROOT}/default-out"', ROOT)
    check("script finds ~/.claude/projects by itself", rc == 0 and "pieces saved" in out, out)

# Do shell deletes use the Recycle Bin / Trash? Each case has a control that should land there.
tag = "rectest" + ROOT.name[-6:]
def victim(kind):
    d = ROOT / "victims"
    d.mkdir(exist_ok=True)
    p = d / f"{tag}-{kind}.txt"
    p.write_text(f"{tag}-{kind}\n")
    return p
if WIN:
    def in_bin():
        rc, out = sh("pwsh", "Get-ChildItem -LiteralPath 'C:\\$Recycle.Bin','D:\\$Recycle.Bin' -Recurse -Force -File -ErrorAction SilentlyContinue | Where-Object Name -like '$R*' | Get-Content -ErrorAction SilentlyContinue", ROOT)
        return out
    p = victim("control")
    sh("pwsh", f"Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile('{p}','OnlyErrorDialogs','SendToRecycleBin')", ROOT)
    check("control: a Recycle Bin delete is visible", not p.exists() and f"{tag}-control" in in_bin())
    for kind, s, cmd in [("removeitem", "pwsh", "Remove-Item -Force '{}'"), ("del", "cmd", "del /q {}"), ("rmdir", "cmd", "rmdir /s /q {}")]:
        p = victim(kind)
        target = p
        if kind == "rmdir":
            target = p.parent / f"{tag}-dir"; target.mkdir(); p = Path(shutil.move(p, target / p.name))
        rc, out = sh(s, cmd.format(target), ROOT)
        check(f"{kind} skips the Recycle Bin", not p.exists() and f"{tag}-{kind}" not in in_bin(), out)
    p = victim("gitbashrm")
    bash = str(Path(shutil.which("git")).resolve().parent.parent / "bin" / "bash.exe")
    r = subprocess.run([bash, "-c", f"rm '{p.as_posix()}'"], capture_output=True, text=True)
    check("Git Bash rm skips the Recycle Bin", not p.exists() and f"{tag}-gitbashrm" not in in_bin(), r.stderr)
    for c in ["winfr", "where winfr"]:
        print("INFO winfr:", sh("cmd", "where winfr", ROOT)[1].strip()); break
    print("INFO", sh("pwsh", "(Get-CimInstance Win32_OperatingSystem).Caption; Get-Service fhsvc -ErrorAction SilentlyContinue | Out-String", ROOT)[1])
else:
    trash = Path(os.path.expanduser("~" + os.environ.get("USER", "runner"))) / ".Trash"
    def in_trash():
        return sh("bash", f"ls '{trash}'", ROOT)
    p = victim("control")
    if Path("/usr/bin/trash").exists():
        sh("bash", f"/usr/bin/trash '{p}'", ROOT)
        rc, out = in_trash()
        ok = rc == 0 and f"{tag}-control" in out
        print("INFO control visible in Trash:", ok, out[-300:])
        p = victim("rm"); sh("bash", f"rm '{p}'", ROOT); rc, out = in_trash()
        if ok:
            check("rm skips the Trash", not p.exists() and f"{tag}-rm" not in out, out)
        else:
            print("INFO cannot read the Trash here, rm claim not checked")
    print("INFO", sh("bash", "sw_vers; tmutil destinationinfo; tmutil localsnapshot; tmutil listlocalsnapshots /", ROOT)[1])

print("\nFAILED:", failed if failed else "nothing")
sys.exit(1 if failed else 0)
