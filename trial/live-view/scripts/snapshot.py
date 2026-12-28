"""What the project's files looked like when a request began, to see what changed by the end of it.

Nothing is read out of commands: a file is new, changed or gone because it was looked at twice. That also
picks up changes the user or another program made meanwhile, so the report says "while Claude worked".
"""
import hashlib, os, subprocess, time

MOST_FILES = 4000
SECONDS = 1.5                   # for one look; a bigger folder is not compared at all
HASH_UP_TO = 256 * 1024         # per file, so a rewrite with the same content is not a change
HASH_TOTAL = 16 * 1024 * 1024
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


def take(root):
    """{root, complete, files: {name: [size, mtime, digest]}}. Not complete means: do not compare."""
    root = os.path.abspath(root)
    out = {"root": root.replace("\\", "/"), "complete": False, "files": {}}
    if root in (os.path.expanduser("~"), os.path.dirname(root)):
        return out              # the home folder or a whole drive
    began, hashed, seen = time.monotonic(), 0, 0
    try:
        for name in _names(root):
            seen += 1
            if seen > MOST_FILES or time.monotonic() - began > SECONDS:
                return out
            path = os.path.join(root, name)
            try:
                s = os.stat(path)
            except OSError:
                continue        # listed by git but deleted
            digest = ""
            if s.st_size <= HASH_UP_TO and hashed + s.st_size <= HASH_TOTAL:
                digest, hashed = _digest(path), hashed + s.st_size
            out["files"][name] = [s.st_size, s.st_mtime_ns, digest]
    except (OSError, subprocess.TimeoutExpired):
        return out
    out["complete"] = True
    return out


def compare(before):
    """{root, complete, new, changed, removed, known} between `before` and now."""
    now = take(before["root"])
    out = {"root": before["root"], "complete": bool(before["complete"] and now["complete"]),
           "new": [], "changed": [], "removed": [], "known": []}
    if not out["complete"]:
        return out
    old, new = before["files"], now["files"]
    for name in sorted(set(old) | set(new)):
        path = os.path.join(before["root"], name)
        was, is_ = old.get(name), new.get(name)
        if was and not is_:
            if not os.path.exists(path):        # it may only have become ignored
                out["removed"].append(name)
        elif not was:
            out["new"].append(name)
        elif was[0] != is_[0] or was[1] != is_[1] and not (was[2] and was[2] == is_[2]):
            out["changed"].append(name)
    out["known"] = sorted(set(old) | set(new))
    return out
