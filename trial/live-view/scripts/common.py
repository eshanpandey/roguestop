"""Where things live, and how long the log is kept."""
import glob, json, os, time

DIR = os.environ.get("SHARING_VIEW_DIR") or os.path.join(os.path.expanduser("~"), ".claude", "sharing-view")
ERRORS = os.path.join(DIR, "errors.log")
MASK_FLAG = os.path.join(DIR, "mask-on")
EXPLAIN_FLAG = os.path.join(DIR, "explain-on")
EXPLAIN = ("Before each tool call, first tell the user in one short plain sentence, for someone who is not technical, "
           "what you are about to do and why.")
PAUSE_FLAG = os.path.join(DIR, "paused")
ONLY = os.path.join(DIR, "only-folders.txt")
BEFORE = os.path.join(DIR, "statusline-before.json")
OFF_FLAG = os.path.join(DIR, "off")          # "Turn everything off": nothing is recorded or kept back
OFF_TIMES = os.path.join(DIR, "off-times.json")
MARKER = "[HIDDEN-BY-" + "LIVE-VIEW]"   # split so that editing this file is not refused

def days():
    try:
        return max(0, int(os.environ.get("SHARING_VIEW_DAYS", "7")))
    except ValueError:
        return 7

def logs():
    return sorted(glob.glob(os.path.join(DIR, "*.jsonl")), key=os.path.getmtime)

def prune():
    """Delete session logs not written to for `days()` days."""
    old = time.time() - days() * 86400
    for p in logs() + [ERRORS, os.path.join(DIR, "page.html")] + glob.glob(os.path.join(DIR, "*.warned")) \
            + glob.glob(os.path.join(DIR, "*.files.json")):
        try:
            if os.path.getmtime(p) < old:
                os.remove(p)
        except OSError:
            pass

def off_times():
    """[[from, to]] that everything was off; `to` is None while it still is."""
    try:
        with open(OFF_TIMES, encoding="utf-8") as f:
            return [[float(a), None if b is None else float(b)] for a, b in json.load(f)]
    except (OSError, ValueError, TypeError):
        return []

def was_off(t):
    return any(a - 1 <= t and (b is None or t <= b + 1) for a, b in off_times())

def only_folders():
    try:
        with open(ONLY, encoding="utf-8") as f:
            return [l.strip() for l in f if l.strip()]
    except OSError:
        return []

def recording(cwd):
    """False when paused, or when you have limited recording to other folders."""
    if os.path.exists(PAUSE_FLAG) or os.path.exists(OFF_FLAG):
        return False
    norm = lambda p: os.path.normcase(os.path.realpath(p))
    folders = only_folders()
    return not folders or any(norm(cwd) == norm(f) or norm(cwd).startswith(norm(f).rstrip(os.sep) + os.sep)
                              for f in folders)

def statusline_before():
    """The status line command you had before ours, or ""."""
    try:
        with open(BEFORE, encoding="utf-8") as f:
            return str(json.load(f).get("command") or "")
    except (OSError, ValueError, AttributeError):
        return ""
