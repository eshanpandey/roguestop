"""What the project's files looked like when a request began, to see what changed by the end of it.

Nothing is read out of commands: a file is new, changed or gone because it was looked at twice. That also
picks up changes the user or another program made meanwhile, so the report says "while Claude worked".
"""
import hashlib, os, subprocess, time

MOST_FILES = 4000
SECONDS = 1.5                   # to list and date the files; past this they are not compared at all
READ_SECONDS = 0.3              # for reading contents. A first read can be slow (antivirus on Windows).
HASH_UP_TO = 256 * 1024         # per file
SKIP = {".git", "node_modules", "__pycache__", ".venv", "venv", ".pytest_cache", ".mypy_cache", ".ruff_cache", ".claude"}


def _names(root):
    """Files under root, relative, without what git ignores; outside a repository, without tool folders."""
    try:
        g = subprocess.run(["git", "-C", root, "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
                           capture_output=True, timeout=SECONDS, stdin=subprocess.DEVNULL)
        if g.returncode == 0:
            yield from (os.fsdecode(n) for n in g.stdout.split(b"\0") if n)
            return
    except OSError:
        pass                    # no git
    for here, dirs, files in os.walk(root):
        dirs[:] = [d for d in dirs if d not in SKIP]
        for name in files:
            yield os.path.relpath(os.path.join(here, name), root).replace("\\", "/")


def _digest(path):
    try:
        with open(path, "rb") as f:
            return hashlib.sha256(f.read()).hexdigest()
    except OSError:
        return ""


def take(root, read=True):
    """{root, complete, why, files: {name: [size, mtime, digest]}}. Not complete means: do not compare.

    Size and date are what is compared. Contents are read only to clear a file whose date moved but whose size
    did not, so the most recently written files are read first, for as long as READ_SECONDS allows.
    """
    root = os.path.abspath(root)
    out = {"root": root.replace("\\", "/"), "complete": False, "why": "big", "files": {}}
    if root in (os.path.expanduser("~"), os.path.dirname(root)):
        return out              # the home folder or a whole drive
    began, seen = time.monotonic(), 0
    try:
        for name in _names(root):
            seen += 1
            if seen > MOST_FILES:
                return out
            if time.monotonic() - began > SECONDS:
                return dict(out, why="time")
            try:
                s = os.stat(os.path.join(root, name))
            except OSError:
                continue        # listed by git but deleted
            out["files"][name] = [s.st_size, s.st_mtime_ns, ""]
    except subprocess.TimeoutExpired:
        return dict(out, why="time")
    except OSError:
        return dict(out, why="unreadable")
    out.update(complete=True, why="")
    if read:
        began = time.monotonic()
        for name, known in sorted(out["files"].items(), key=lambda kv: -kv[1][1]):
            if time.monotonic() - began > READ_SECONDS:
                break
            if known[0] <= HASH_UP_TO:
                known[2] = _digest(os.path.join(root, name))
    return out


def compare(before):
    """{root, complete, why, new, changed, removed, known} between `before` and now."""
    now = take(before["root"], read=False)
    out = {"root": before["root"], "complete": bool(before["complete"] and now["complete"]),
           "why": before.get("why") or now["why"], "new": [], "changed": [], "removed": [], "known": []}
    if not out["complete"]:
        return out
    old, new = before["files"], now["files"]
    began = time.monotonic()

    def rewritten(path, digest):
        """Same size, new date: the same content if that can be shown in time, otherwise a change."""
        return not digest or time.monotonic() - began > READ_SECONDS or _digest(path) != digest

    for name in sorted(set(old) | set(new)):
        path = os.path.join(before["root"], name)
        was, is_ = old.get(name), new.get(name)
        if was and not is_:
            if not os.path.exists(path):        # it may only have become ignored
                out["removed"].append(name)
        elif not was:
            out["new"].append(name)
        elif was[0] != is_[0] or was[1] != is_[1] and rewritten(path, was[2]):
            out["changed"].append(name)
    out["known"] = sorted(set(old) | set(new))
    return out
