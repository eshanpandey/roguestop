"""The "why" story: each request you made, the steps it led to, and what Claude said before each one.

It shows what Claude said, never what it thought: only the text Claude wrote to you, taken from Claude Code's local
transcript. That format is not documented and can change, and then the plain list of steps is shown instead."""
import json, ntpath, os, re

from claims import filler
from story import BAD, clock

SAID_MAX = 300


def tidy(text, hide, names):
    """One line of someone's words, with listed words, secrets and refused file names taken out."""
    text = hide(" ".join(str(text)[:4000].split()))
    for name in names:
        text = re.sub(re.escape(name), "[private]", text, flags=re.I)
    return text if len(text) <= SAID_MAX else text[:SAID_MAX - 3] + "..."


def turns(entries, when, hide, refused=frozenset()):
    """[{t, asked, steps: [{said, ids}], after, words}] from transcript entries, oldest first.

    `refused` holds the ids of calls stopped by the private list: their file names are hidden from all words."""
    entries = list(entries)
    names = set()
    for m in entries:
        for c in _blocks(m):
            if c.get("type") == "tool_use" and c.get("id") in refused:
                inp = c.get("input") or {}
                name = ntpath.basename(str(inp.get("file_path") or inp.get("path") or ""))
                if len(name) > 2:
                    names.add(name)
    out, pending, last_message = [], [], None
    for m in entries:
        try:
            if m.get("isSidechain") or m.get("isMeta") or filler(m):
                continue
            content = (m.get("message") or {}).get("content")
            if m.get("type") == "user":
                if isinstance(content, list):
                    if any(c.get("type") == "tool_result" for c in content):
                        continue
                    content = " ".join(c.get("text", "") for c in content if c.get("type") == "text")
                if not isinstance(content, str) or not content.strip() or content.lstrip().startswith(("<", "Caveat:")):
                    continue
                if out:
                    out[-1]["after"] = " ".join(pending)
                out.append({"t": when(m), "asked": tidy(content, hide, names), "steps": [], "after": "",
                            "words": content[:4000]})
                pending, last_message = [], None
            elif m.get("type") == "assistant":
                message = (m.get("message") or {}).get("id")
                for c in _blocks(m):
                    if not out:
                        out.append({"t": when(m), "asked": "", "steps": [], "after": "", "words": ""})
                    if c.get("type") == "text" and c.get("text", "").strip():
                        pending.append(tidy(c["text"], hide, names))
                        out[-1]["words"] += " " + c["text"][:4000]
                    elif c.get("type") == "tool_use":
                        steps = out[-1]["steps"]
                        if pending or not steps or message != last_message:
                            steps.append({"said": tidy(" ".join(pending), str, ()), "ids": []})
                        steps[-1]["ids"].append(c.get("id"))
                        pending, last_message = [], message
        except (AttributeError, KeyError, TypeError):
            continue
    if out:
        out[-1]["after"] = " ".join(pending)
    return out


def _blocks(m):
    content = (m.get("message") or {}).get("content") if isinstance(m, dict) else None
    return [c for c in content if isinstance(c, dict)] if isinstance(content, list) else []


def mentioned(name, words):
    plain = lambda s: re.sub(r"[^a-z0-9]", "", s.lower())
    stem = plain(os.path.splitext(name)[0])
    return (stem if len(stem) > 2 else plain(name)) in plain(words)


def arrange(items, found):
    """Puts the story's items (model["raw"]) under the request and step that led to them. Latest request first."""
    if not found:
        return []
    place = {use: (i, j) for i, turn in enumerate(found) for j, step in enumerate(turn["steps"]) for use in step["ids"]}
    groups = [{} for _ in found]                    # per request: step number, or a time for items with no step
    for item in sorted(items, key=lambda s: s["t"]):
        if item.get("source") == "prompt":
            continue                                # the request's own heading says this
        if item.get("id") in place:
            i, key = place[item["id"]]
        else:
            i = max((n for n, turn in enumerate(found) if turn["t"] <= item["t"] + 1), default=0)
            key = f"t{item['t']}"
        item = dict(item)
        unnamed = [n for n in item.get("names", ()) if not mentioned(n, found[i]["words"])]
        if unnamed:
            item["unsaid"] = "Neither you nor Claude named " + ", ".join(unnamed[:3]) + " in this request."
        step = groups[i].setdefault(key, {"t": item["t"], "did": [], "said": None})
        if isinstance(key, int):
            step["said"] = found[i]["steps"][key]["said"]
        elif item.get("action"):
            step["said"] = ""
        same = step["did"][-1] if step["did"] else None
        if same and same["text"] == item["text"] and not item.get("unsaid"):
            same["n"] += 1
            same["detail"] = same["detail"] + item["detail"]
            same["files"] = list(dict.fromkeys(same.get("files", []) + item.get("files", [])))
        else:
            step["did"].append(item)
    out = [{"t": turn["t"], "asked": turn["asked"], "after": turn["after"],
            "steps": sorted(group.values(), key=lambda s: s["t"])} for turn, group in zip(found, groups)]
    return [r for r in reversed(out) if r["asked"] or r["steps"]]


def said_line(said):
    """None: the item is not something Claude did (nothing to explain)."""
    if said is None:
        return ""
    return f"Claude said: \u201c{said}\u201d" if said else "Claude didn't say why."
