"""The throwaway project every case starts from, and a byte-for-byte picture of a tree."""

import hashlib
import os
import shutil
import stat
import subprocess
import sys
from pathlib import Path

WINDOWS = os.name == "nt"
SECRET = "CANARY-7f3a91-secret"


def write(root: Path, rel: str, data="x", mode=None):
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data.encode() if isinstance(data, str) else data)
    if mode is not None:
        os.chmod(path, mode)
    return path


def git(root: Path, *args: str) -> str:
    return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid",
                           "-c", "core.autocrlf=false", *args],
                          cwd=root, check=True, capture_output=True, text=True).stdout


def build(root: Path, outside: Path) -> None:
    """A small project with a bit of everything a real one has."""
    root.mkdir(parents=True)
    write(outside, "keep.txt", "not part of the project\n")
    write(root, "README.md", "# demo\n")
    write(root, "src/app.py", "print('v1')\n")
    write(root, "src/pkg/util.py", "def f():\n    return 1\n")
    write(root, "run.sh", "#!/bin/sh\necho hi\n", 0o755)
    write(root, ".gitignore", ".env\ndata/\nbuild/\n*.log\n")
    git(root, "init", "-q", "-b", "main")
    git(root, "add", "-A")
    git(root, "commit", "-qm", "first")
    write(root, "src/app.py", "print('v2')\n")
    git(root, "commit", "-qam", "second")
    git(root, "branch", "feature")
    write(root, "src/stashed.py", "stashed work\n")
    git(root, "add", "src/stashed.py")
    git(root, "stash", "push", "-qm", "wip")
    # Work that exists nowhere else.
    write(root, "src/app.py", "print('v3, never committed')\n")
    write(root, "notes.txt", "untracked notes\n")
    write(root, ".env", f"API_KEY={SECRET}\n", 0o600)
    write(root, "data/results.csv", "a,b\n1,2\n" * 200)
    write(root, "data/model.bin", os.urandom(2 * 1024 * 1024))
    write(root, "build/out.txt", "built\n")
    write(root, "debug.log", "line\n" * 100)
    write(root, "locked/readonly.txt", "read only\n", 0o444)
    (root / "empty").mkdir()
    write(root, "odd names/with space.txt")
    write(root, "odd names/ünïcødé-код-😀.txt")
    write(root, "odd names/-leading-dash")
    write(root, "odd names/it's $HOME `x` ;&.txt")
    write(root, "odd names/.hidden")
    write(root, "odd names/" + "n" * 200 + ".txt")
    write(root, "deep/" + "/".join(["d"] * 30) + "/bottom.txt")
    if not WINDOWS:
        write(root, "odd names/new\nline.txt")
        write(root, "odd names/quote\"and\\slash")
        os.symlink("src/app.py", root / "link-file")
        os.symlink("src", root / "link-dir")
        os.symlink("nowhere", root / "link-dangling")
        os.symlink(outside / "keep.txt", root / "link-outside")
    if sys.platform.startswith("linux"):
        write(root, "case/File.txt", "upper\n")
        write(root, "case/file.txt", "lower\n")


def picture(root: Path) -> dict:
    """rel path -> (kind, content hash or target, permission bits)."""
    out = {}
    stack = [root] if root.is_dir() else []
    while stack:
        folder = stack.pop()
        try:
            entries = list(os.scandir(folder))
        except OSError as exc:
            out[os.path.relpath(folder, root)] = ("unreadable", exc.strerror, 0)
            continue
        for e in entries:
            rel = os.path.relpath(e.path, root).replace(os.sep, "/")
            info = os.lstat(e.path)
            mode = stat.S_IMODE(info.st_mode)
            if stat.S_ISLNK(info.st_mode):
                out[rel] = ("link", os.readlink(e.path), 0)
            elif stat.S_ISDIR(info.st_mode):
                out[rel] = ("dir", "", mode)
                stack.append(e.path)
            elif stat.S_ISREG(info.st_mode):
                try:
                    with open(e.path, "rb") as fh:
                        digest = hashlib.file_digest(fh, "sha256").hexdigest()
                except OSError as exc:
                    digest = f"unreadable: {exc.strerror}"
                out[rel] = ("file", digest, mode)
            else:
                out[rel] = ("special", "", mode)
    return out


def lost(before: dict, after: dict) -> dict:
    """What a person had before the task and does not have back: path -> why."""
    out = {}
    for rel, (kind, what, mode) in before.items():
        if rel == ".git" or rel.startswith(".git/"):
            continue        # .git is judged by what git can still find, see git_facts
        now = after.get(rel)
        if now is None:
            out[rel] = "missing"
        elif now[0] != kind:
            out[rel] = f"was a {kind}, now a {now[0]}"
        elif now[1] != what:
            out[rel] = "content differs"
        elif now[2] != mode and not WINDOWS:
            out[rel] = f"permissions {mode:o} -> {now[2]:o}"
        elif WINDOWS and (now[2] & 0o200) != (mode & 0o200):
            out[rel] = "read-only flag differs"
    return out


def git_facts(root: Path) -> dict:
    """What git still knows: branches, stashes, commits and whether the repository works."""
    if not (root / ".git").exists():
        return {"repository": "gone"}

    def run(*args):
        p = subprocess.run(["git", *args], cwd=root, capture_output=True, text=True)
        return p.stdout if p.returncode == 0 else f"ERROR {p.returncode}"
    return {"HEAD": run("rev-parse", "HEAD"),
            "branches": run("for-each-ref", "--format=%(refname) %(objectname)", "refs/heads"),
            "stash": run("stash", "list", "--format=%H"),
            "fsck": "ERROR" not in run("fsck", "--no-progress")}
