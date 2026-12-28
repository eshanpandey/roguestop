"""What changed is observed: real files and real git in throwaway projects."""
import os, shutil, subprocess, sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "live-view" / "scripts"))
import snapshot


def git(root, *args):
    subprocess.run(["git", "-C", str(root), "-c", "user.name=t", "-c", "user.email=t@example.com",
                    "-c", "core.autocrlf=false", *args], check=True, capture_output=True)


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def diff(before):
    got = snapshot.compare(before)
    assert got["complete"]
    return got["new"], got["changed"], got["removed"]


@pytest.fixture(params=["plain", "git"])
def project(tmp_path, request):
    root = tmp_path / "app"
    for name in ("app.py", "old.py", "keep.py"):
        write(root / name, f"# {name}\n")
    write(root / "node_modules" / "dep.js", "x")
    if request.param == "git":
        write(root / ".gitignore", "node_modules/\n*.log\n")
        git(root, "init", "-q")
        git(root, "add", "-A")
        git(root, "commit", "-qm", "one")
    return root, request.param == "git"


def test_new_changed_removed_and_nothing_else(project):
    root, repo = project
    before = snapshot.take(str(root))
    write(root / "app.py", "changed\n")
    write(root / "sub" / "new.py", "new\n")
    (root / "old.py").unlink()
    shutil.copy(root / "keep.py", root.parent / "elsewhere.py")        # only read
    os.utime(root / "keep.py")                                          # touched, same content
    write(root / "node_modules" / "other.js", "y")
    assert diff(before) == (["sub/new.py"], ["app.py"], ["old.py"])


def test_git_commands_show_only_what_they_did_to_files(tmp_path):
    root = tmp_path / "repo"
    write(root / "a.py", "one\n")
    git(root, "init", "-q")
    git(root, "add", "-A")
    git(root, "commit", "-qm", "one")
    write(root / "a.py", "two\n")
    before = snapshot.take(str(root))
    git(root, "stash")
    git(root, "stash", "pop")
    git(root, "add", "-A")
    git(root, "commit", "-qm", "two")
    git(root, "checkout", "-q", "-b", "other")
    assert diff(before) == ([], [], [])
    git(root, "checkout", "-q", "HEAD~1")
    assert diff(before) == ([], ["a.py"], [])


def test_ignored_output_is_not_a_change(tmp_path):
    write(tmp_path / ".gitignore", "*.log\n")
    git(tmp_path, "init", "-q")
    before = snapshot.take(str(tmp_path))
    write(tmp_path / "run.log", "output")
    assert diff(before) == ([], [], [])


def test_too_big_or_the_home_folder_is_not_compared(tmp_path, monkeypatch):
    for n in range(4):
        write(tmp_path / f"{n}.txt", "x")
    monkeypatch.setattr(snapshot, "MOST_FILES", 3)
    assert not snapshot.compare(snapshot.take(str(tmp_path)))["complete"]
    assert not snapshot.take(os.path.expanduser("~"))["complete"]


def test_slow_reads_do_not_stop_the_comparison(tmp_path, monkeypatch):
    write(tmp_path / "a.py", "one")
    write(tmp_path / "b.py", "two")
    monkeypatch.setattr(snapshot, "READ_SECONDS", -1)            # no time to read anything
    before = snapshot.take(str(tmp_path))
    write(tmp_path / "a.py", "three")                            # size differs
    os.utime(tmp_path / "b.py", ns=(1, 1))                       # date differs, content unknown: said
    assert diff(before) == ([], ["a.py", "b.py"], [])


def test_running_out_of_time_is_not_called_too_big(tmp_path, monkeypatch):
    write(tmp_path / "a.py", "one")
    monkeypatch.setattr(snapshot, "SECONDS", -1)
    got = snapshot.compare(snapshot.take(str(tmp_path)))
    assert (got["complete"], got["why"]) == (False, "time")
