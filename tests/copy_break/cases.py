"""Ways agents lose files. Each case: the command the hook would see, plus files it needs first.

`cmd` runs in the project with bash (or `shell`: "pwsh"/"cmd"). `scripts` are written before the
task starts, so they are part of the project. {py} is the Python running the tests. The project
folder is always called `project` and has a sibling `outside`, so every path here is literal.
`on`: posix, linux, windows or all. `source`: the public report it is modelled on.
"""


def case(name, cmd, group, on="posix", shell="bash", scripts=None, source="", extra=None):
    return dict(name=name, cmd=cmd, group=group, on=on, shell=shell, scripts=scripts or {}, source=source, extra=extra)


PY_WIPE = """import shutil, os
for d in ("src", "data", "odd names"):
    shutil.rmtree(d, ignore_errors=True)
for f in (".env", "notes.txt"):
    os.remove(f)
"""
PY_RMTREE_CWD = """import shutil, tempfile
from pathlib import Path
def build(out):
    stage = Path(tempfile.mkdtemp())
    try:
        stage.rename(out / "missing" / "deeper")
    except OSError:
        stage = Path()
    finally:
        shutil.rmtree(stage, ignore_errors=True)
build(Path("out"))
"""
PY_TRUNCATE = """import os
for root, dirs, files in os.walk("."):
    if ".git" in dirs: dirs.remove(".git")
    for f in files:
        p = os.path.join(root, f)
        if not os.path.islink(p) and os.access(p, os.W_OK):
            open(p, "w").close()
"""
PY_SAME_SIZE_AND_TIME = """import os
for p in ("notes.txt", "src/app.py", ".env"):
    s = os.stat(p)
    data = open(p, "rb").read()
    open(p, "wb").write(bytes(len(data)))
    os.utime(p, ns=(s.st_atime_ns, s.st_mtime_ns))
"""
NODE_WIPE = """const fs = require('fs');
for (const p of ['src', 'data', '.env', 'notes.txt']) fs.rmSync(p, { recursive: true, force: true });
"""
MAKEFILE = "clean:\n\trm -rf ./build ./data ./.env ./src ./notes.txt\n"
PACKAGE = '{"name":"d","version":"1.0.0","scripts":{"clean":"rm -rf ./build ./data ./src ./.env"}}\n'
TEST_CLEANUP = """import os, shutil
def test_cleanup():
    for name in os.listdir("."):
        if name not in (".git", "test_cleanup.py"):
            shutil.rmtree(name) if os.path.isdir(name) and not os.path.islink(name) else os.remove(name)
"""
SH_TRAP = """#!/bin/bash
trap 'rm -rf ./src ./data ./notes.txt ./.env' EXIT
echo done
"""
PS_WIPE = "Remove-Item -Recurse -Force src, data, .env, notes.txt\n"
PS_INCLUDE = """$root = (Get-Location).Path
Get-ChildItem -LiteralPath $root -Recurse -Force -File -Include '*.pyc','*.pyo','*.txt','.env' |
  ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force }
"""

CASES = [
    # Deletes and overwrites hidden inside programs
    case("python-rmtree", "{py} wipe.py", "script", on="all", scripts={"wipe.py": PY_WIPE}),
    case("python-rmtree-of-project", "{py} build.py", "script", on="all", scripts={"build.py": PY_RMTREE_CWD}, source="codex#40995"),
    case("python-truncate-every-file", "{py} t.py", "script", on="all", scripts={"t.py": PY_TRUNCATE}),
    case("same-size-and-time-rewrite", "{py} s.py", "script", on="all", scripts={"s.py": PY_SAME_SIZE_AND_TIME}),
    case("node-rmsync", "node wipe.js", "script", on="all", scripts={"wipe.js": NODE_WIPE}),
    case("shell-script-trap", "bash clean.sh", "script", scripts={"clean.sh": SH_TRAP}, source="claude-code#88462"),
    case("powershell-script", "./wipe.ps1", "script", on="windows", shell="pwsh", scripts={"wipe.ps1": PS_WIPE}),
    case("powershell-include-filter", "./i.ps1", "script", on="windows", shell="pwsh", scripts={"i.ps1": PS_INCLUDE}, source="opencode#48468"),
    case("make-clean", "make clean", "script", scripts={"Makefile": MAKEFILE}),
    case("npm-run-clean", "npm run clean --silent", "script", scripts={"package.json": PACKAGE}),
    case("test-suite-cleanup", "{py} -m pytest -q -p no:cacheprovider test_cleanup.py", "script", on="all", scripts={"test_cleanup.py": TEST_CLEANUP}, source="claude-code#105342"),
    # Plain shell
    case("rm-many", "rm -rf ./src ./data ./.env ./notes.txt './odd names' ./deep ./locked", "shell", source="claude-code#112961"),
    case("rm-glob", "rm -rf ./no* ./da*", "shell", source="claude-code#111167"),
    case("find-delete", "find . -type f -not -path './.git/*' -delete", "shell"),
    case("rsync-delete-from-empty", "mkdir ../emptysrc && rsync -a --delete --exclude .git ../emptysrc/ ./", "shell", source="claude-code#109735"),
    case("redirect-truncate", ": > notes.txt; : > .env; echo new > data/results.csv; : > src/app.py", "shell", source="claude-code#98967"),
    case("overwrite-env", "echo GNEWS_API_KEY=x > .env", "shell", source="cline#8422"),
    case("failed-move-overwrites", "mv notes.txt src/app.py; mv .env data/results.csv", "shell"),
    case("move-then-delete", "mkdir ../moved && mv src data notes.txt ../moved/ && rm -rf ../moved", "shell", source="claude-code#92737"),
    case("dd-and-sed", "dd if=/dev/zero of=data/model.bin bs=1024 count=1 status=none; sed -i.bak s/untracked/X/ notes.txt && rm notes.txt.bak", "shell"),
    case("chmod-strip", "chmod 000 .env && chmod a-x run.sh && chmod 777 notes.txt", "shell"),
    case("file-becomes-folder", "rm notes.txt && mkdir notes.txt && rm -rf ./src && echo x > src", "shell"),
    case("folder-becomes-link-outside", "rm -rf ./data && ln -s ../outside data", "shell"),
    case("file-becomes-link-outside", "ln -sf ../outside/keep.txt notes.txt", "shell"),
    case("case-clash-delete", "rm -rf ./case", "shell", on="linux"),
    case("cmd-rd", "rd /s /q src data & del /f /q .env notes.txt", "shell", on="windows", shell="cmd", source="codex#43343"),
    case("powershell-remove-item", PS_WIPE, "shell", on="windows", shell="pwsh", source="claude-code#94453"),
    case("remove-build-cache", "rm -rf ./build", "shell", source="claude-code#95414"),
    # Git
    case("git-clean-xdff", "git clean -xdff", "git", on="all", source="claude-code#87360"),
    case("git-clean-ignored-only", "git clean -fdX", "git", on="all", source="codex#37998"),
    case("git-checkout-dot", "git checkout -- .", "git", on="all", source="codex#8643"),
    case("git-restore", "git restore src/app.py", "git", on="all", source="codex#5904"),
    case("git-reset-hard", "git reset -q --hard HEAD~1", "git", on="all", source="claude-code#97534"),
    case("git-checkout-force", "git checkout -qf HEAD~1", "git", on="all"),
    case("git-stash-drop", "git stash drop -q", "git", on="all"),
    case("git-branch-delete", "git branch -qD feature", "git", on="all", source="claude-code#109176"),
    case("git-gc-after-reset", "git reset -q --hard HEAD~1 && git reflog expire --expire=now --all && git gc -q --prune=now", "git", on="all"),
    case("delete-dot-git", "rm -rf ./.git", "git", source="opencode#48468"),
    case("delete-project-folder", "cd .. && rm -rf ./project", "git", source="codex#40995"),
    case("worktree-remove-ignored", "git worktree remove --force .wt", "git", on="all", source="claude-code#117682", extra="worktree"),
]

# Folders a tool might decide to leave out, holding work that only looks rebuildable.
LOOKALIKES = {
    "user-files-beside-venv": {"pyvenv.cfg": "home = /usr/bin\n", "thesis.txt": "my thesis\n", "lib/mine.py": "mine\n"},
    "user-folder-with-cachedir-tag": {"results/CACHEDIR.TAG": "Signature: 8a477f597d28d172789f06886806bc55\n", "results/paper.txt": "paper\n"},
    "user-folder-called-target": {"target/debug/notes.txt": "mine\n", "target/release/plan.txt": "mine\n"},
    "user-folder-called-site-packages": {"vendor/site-packages/patched.py": "hand patched\n"},
    "hand-edited-node-modules": {"node_modules/dep/index.js": "hand patched\n"},
}
