"""Adapter from the hook to private_data.py (your list in ~/.roguestop/private.txt)."""
import private_data as pd
from common import MARKER

_cache = None

def load():
    global _cache
    if _cache is None:
        _cache = pd.load()
    return _cache

def hits(tool, inp, cwd):
    """{kind: first list line} for what a call would touch."""
    out = {}
    for h in pd.check_call(tool, inp, cwd, load()):
        out.setdefault(h.kind, h.list_line)
    return out

def listed_path(path, cwd):
    return bool(hits("Read", {"file_path": path}, cwd).keys() & {"file", "private_list"})

def words(text):
    """(how many listed words are in the text, whether all of it was searched)."""
    found = pd.find_words(text, load(), limit=1000)
    return len(found), found.complete

def mask(value):
    """Replace listed words in a string, list or dict. Returns (value, how many)."""
    total = 0
    def walk(v):
        nonlocal total
        if isinstance(v, str):
            found = pd.find_words(v, load(), limit=10_000)
            if not found.complete:
                total += 1
                return MARKER + " (too large to check)"
            for w in reversed(found):
                v = v[:w.start] + MARKER + v[w.end:]
            total += len(found)
            return v
        if isinstance(v, list):
            return [walk(x) for x in v]
        if isinstance(v, dict):
            return {k: walk(x) for k, x in v.items()}
        return v
    return walk(value), total
