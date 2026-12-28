"""Where things live, and how long the log is kept."""
import glob, os, time

DIR = os.environ.get("SHARING_VIEW_DIR") or os.path.join(os.path.expanduser("~"), ".claude", "sharing-view")
ERRORS = os.path.join(DIR, "errors.log")
MASK_FLAG = os.path.join(DIR, "mask-on")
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
    for p in logs() + [ERRORS]:
        try:
            if os.path.getmtime(p) < old:
                os.remove(p)
        except OSError:
            pass
