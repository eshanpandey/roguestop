"""Turns the log into plain words: a headline, a few lights and a story. The terminal view, the browser page
and the line under the prompt all come from here, so their wording cannot differ.

A light is OK only when the log supports it. If a program ran that the log cannot see inside, it says so."""
import ntpath, os, re, time
from pathlib import Path

import common

OK, LOOK, BAD, UNKNOWN, OFF = "ok", "look", "bad", "unknown", "off"
WORD = {OK: "OK", LOOK: "LOOK", BAD: "WARNING", UNKNOWN: "CAN'T TELL", OFF: "NOT SET UP"}
MARK = {OK: "√", LOOK: "!", BAD: "×", UNKNOWN: "?", OFF: "-"}
PERSONAL = ("Documents", "Desktop", "Downloads", "Pictures", "Videos", "Music", "OneDrive", "Dropbox")
# Claude's own notes and setup.
OWN = re.compile(r"^~/\.claude/(projects/[^/]+/memory|plugins|skills|commands|agents|CLAUDE\.md)(/|$)")
KINDS = {"note": (".md", ".txt", ".rtf", ".org"), "document": (".pdf", ".doc", ".docx", ".odt", ".pptx", ".ppt"),
         "spreadsheet": (".xls", ".xlsx", ".csv", ".ods"), "picture": (".png", ".jpg", ".jpeg", ".heic", ".gif")}


def fine_file():
    return Path.home() / ".roguestop" / "always-fine.txt"


def fine_places():
    try:
        return [l.strip() for l in fine_file().read_text(encoding="utf-8").splitlines() if l.strip() and l[0] != "#"]
    except OSError:
        return []


def tidy(path):
    """Forward slashes and ~ for the home folder, the way paths are compared here."""
    p = str(path).replace("\\", "/")
    home = os.path.expanduser("~").replace("\\", "/").rstrip("/")
    if home and p.lower().startswith(home.lower() + "/"):
        p = "~" + p[len(home):]
    return p


def is_fine(path, places):
    p = tidy(path)
    for place in places:
        q = tidy(os.path.expanduser(place)).rstrip("/")
        if p.lower() == q.lower() or p.lower().startswith(q.lower() + "/"):
            return True
    return bool(OWN.match(p))


def name_of(path):
    name = ntpath.basename(tidy(path).rstrip("/"))
    name = "".join(c for c in name if c.isprintable())
    return (name if len(name) <= 60 else name[:57] + "...") or "a folder"


def located(path, joint="in"):
    """"todo.txt in your Documents folder"."""
    if path == "something on your private list":
        return path
    return f"{name_of(path)} {joint} {place_of(path)[0]}"


def group(paths, joint="in"):
    paths = list(paths)
    out = ", ".join(located(p, joint) for p in paths[:3])
    return out + (f", and {len(paths) - 3} more" if len(paths) > 3 else "")


def count(made, changed, where=""):
    """"1 project file was created." and "2 were changed.", or that neither happened."""
    if not made and not changed:
        return f"No {where}files were created or changed."
    out = []
    for n, word in ((made, "created"), (changed, "changed")):
        if n:
            noun = "" if out else f" {where}{'file' if n == 1 else 'files'}"
            out.append(f"{n}{noun} {'was' if n == 1 else 'were'} {word}.")
    return " ".join(out)


def kind_of(path):
    ext = os.path.splitext(path)[1].lower()
    return next((k for k, exts in KINDS.items() if ext in exts), "file")


def place_of(path):
    """(where in plain words, whether it is somewhere personal)."""
    parts = tidy(path).split("/")
    for folder in PERSONAL[::-1] if "Documents" not in parts else PERSONAL:
        if folder in parts[:-1]:
            return f"your {folder} folder", True
    if parts[0] == "~" and len(parts) == 2:
        return "your home folder", True
    folder = name_of(parts[-2]) if len(parts) > 1 and parts[-2] not in ("", ".", "..", "~") else ""
    if folder and not folder.endswith(":"):
        return f"the {folder} folder", False
    return "another folder on this computer", False


def many(n, noun, plural=None):
    return f"{n} {noun if n == 1 else plural or noun + 's'}"


def saw(found):
    names = {"email": "email address", "phone": "phone number"}
    return ", ".join(many(n, names.get(k, k), "email addresses" if k == "email" else None) for k, n in found.items())


def files_of(e):
    """The files one step names, for the page's buttons."""
    if e.get("kind") != "action" or e.get("decision") == "block":
        return []
    found = [e.get("what")] if e.get("tool") in ("Read", "Write", "Edit", "NotebookEdit") else []
    found += [r["path"] for r in e.get("reads") or []]
    found += [w["path"] for w in (e.get("does") or {}).get("writes", [])]
    found += [o["path"] for o in e.get("outside") or []]
    return [p for p in dict.fromkeys(found) if p and p not in ("a download", "something on your private list")]


def build(events, extra=(), problems=(), paused=False, list_state=None, places=None, off=()):
    """Everything the views show. `list_state` is None when there is no private list."""
    places = fine_places() if places is None else places
    sent_by = {e["id"]: e for e in events if e["kind"] == "sent" and e.get("id")}
    hidden = {e.get("id"): e.get("count", 1) for e in events if e["kind"] == "kept" and e["how"] == "masked"}
    story, changed, far_read, far_named, far_changed = [], set(), {}, {}, {}
    made, fresh = set(), {(e.get("id"), p) for e in events if e["kind"] == "new" for p in e.get("paths") or []}

    def wrote(e, path, far):
        """Notes one written file and says what happened to it: "created" or "changed"."""
        new = (e.get("id"), path) in fresh
        if far:
            far_changed[path] = "created" if new else far_changed.get(path, "changed")
        elif new:
            made.add(path)
        elif path not in made:
            changed.add(path)
        return "created" if new else "changed"
    deletes = unseen = stopped_files = stopped_prompts = leaked = partial = own = 0
    live, secrets = [], {}

    current = {}

    def say(t, text, detail=(), tone="", names=()):
        story.append({"t": t, "text": text, "detail": [d for d in detail if d], "tone": tone, "n": 1,
                      "names": [name_of(p) for p in names if p != "something on your private list"], **current})

    def what_was_seen(got):
        if not got:
            return []
        out = [f"{got['chars']} characters went to Claude."]
        if got.get("found"):
            out.append("It included " + saw(got["found"]) + ".")
        if got.get("private"):
            out.append(many(got["private"], "word") + " from your private list went to Claude.")
        return out

    for e in list(events) + list(extra):
        kind, t = e["kind"], e.get("t", 0)
        current.clear()
        current.update(id=e.get("id"), action=kind == "action", source=e.get("source"), files=files_of(e))
        if kind == "sent":
            leaked += e.get("private") or 0
            partial += bool(e.get("partial"))
            for k, n in (e.get("found") or {}).items():
                if k not in ("email", "phone"):
                    secrets[k] = secrets.get(k, 0) + n
            if e.get("id"):
                continue
            who = e.get("source")
            if who == "prompt":
                say(t, "You sent Claude a message.", what_was_seen(e))
            elif who in ("instructions", "git"):
                say(t, "Claude was given your project's notes and history.", [e["what"]] + what_was_seen(e))
            else:
                say(t, "Something you attached or ran yourself went to Claude.", [e["what"]] + what_was_seen(e), LOOK)
        elif kind == "kept":
            if e["how"] == "prompt stopped":
                stopped_prompts += 1
                say(t, "A message from you was not sent, because of your private list.", [e["what"]])
            elif e["how"] == "asked":
                say(t, "Claude asked you before going near something on your private list.", [e["what"]], LOOK)
        elif kind == "action":
            got, what = sent_by.get(e.get("id")), e["what"]
            detail = [what] + what_was_seen(got)
            if e.get("id") in hidden:
                detail.append(many(hidden[e["id"]], "private word") + " hidden from Claude.")
            if e.get("decision") == "block":
                if e.get("reason") == "private list":
                    stopped_files += 1
                    say(t, "Claude tried to open something on your private list and was stopped.", detail)
                else:
                    say(t, "Claude tried something that was stopped.", detail + [e.get("reason")])
                continue
            tool, verb, does = e.get("tool"), e.get("verb"), e.get("does") or {}
            went = bool(got)
            outside = [o["path"] for o in e.get("outside") or []]
            if tool.startswith("mcp__"):
                server, _, action = tool[5:].partition("__")
                looked = re.match(r"(get|list|search|read|fetch|find|query)", action)
                if not looked:
                    live.append("service")
                say(t, f"Claude {'looked something up in' if looked else 'may have changed something in'} a connected "
                       f"service ({server}).", detail, "" if looked else LOOK)
                continue
            if verb == "changed":
                if e.get("ok"):
                    far = [p for p in outside if not is_fine(p, places)]
                    for p in far:
                        did = wrote(e, p, True)
                    if far:
                        say(t, f"Claude {did} {located(far[0])}.", detail, LOOK, far)
                    else:
                        did = wrote(e, what, False) if not outside else "changed"
                        say(t, f"Claude {did} {name_of(what)}.", detail)
                continue
            if verb == "read":
                if outside:
                    p = outside[0]
                    if is_fine(p, places):
                        own += 1
                        say(t, "Claude read from a place you marked as fine, or its own notes.", detail)
                    else:
                        far_read[p] = went
                        say(t, f"Claude read {located(p, 'from')}.", detail, LOOK, [p])
                else:
                    say(t, f"Claude {'read ' + name_of(what) if tool == 'Read' else 'searched the project'}.", detail)
                continue
            if verb != "ran":
                say(t, "Claude used one of its tools.", detail)
                continue
            # A shell command.
            reads = e.get("reads") or []
            far = [r["path"] for r in reads if r.get("outside")]
            for p in outside:
                if p not in far:
                    if not is_fine(p, places):
                        far_named[p] = went
            for p in far:
                if is_fine(p, places):
                    own += 1
                else:
                    far_read[p] = went
            saved, saved_far = [], []
            for w in does.get("writes", []):
                if w.get("outside"):
                    if not is_fine(w["path"], places):
                        saved_far.append((wrote(e, w["path"], True), w["path"]))
                elif e.get("ok"):
                    saved.append((wrote(e, w["path"], False), w["path"]))
            said = False
            if does.get("deletes"):
                deletes += does["deletes"]
                say(t, "Claude deleted something.", detail, BAD)
                said = True
            if does.get("live"):
                live.append(does["live"])
                say(t, {"code": "Claude sent your code to its online copy.", "web": "Claude sent something to a website.",
                        "computer": "Claude connected to another computer.", "database": "Claude used a database.",
                        "system": "Claude changed something on a live system."}[does["live"]], detail, LOOK)
                said = True
            for did, p in saved_far:
                say(t, f"Claude {did} {located(p)}.", detail, LOOK, [p])
                said = True
            warn = [p for p in far if not is_fine(p, places)]
            if warn:
                say(t, f"Claude read {group(warn, 'from')}.", detail, LOOK, warn)
                said = True
            if far and not warn and not said and not does.get("unseen"):
                say(t, "Claude read from a place you marked as fine, or its own notes.", detail)
                said = True
            if does.get("unseen") or not does:
                unseen += 1
                if not said:
                    say(t, "Claude ran a program. What it did can't be seen from here.", detail, UNKNOWN)
            elif not said:
                if saved:
                    did, p = saved[0]
                    more = f" and {many(len(saved) - 1, 'other file')}" if len(saved) > 1 else ""
                    say(t, f"Claude {did} {name_of(p)}{more}.", detail)
                elif does.get("writes"):
                    say(t, "Claude saved a file.", detail)
                elif reads:
                    say(t, f"Claude read {name_of(reads[0]['path'])}" + (" and more." if len(reads) > 1 else "."), detail)
                else:
                    say(t, "Claude looked around.", detail)

    current.clear()
    for start, end in off:
        say(start, f"Everything was off from {clock(start)}" + (f" to {clock(end)}" if end else "")
            + ". Nothing from that time is shown.", tone=UNKNOWN)
    gaps = bool(problems) or paused or bool(off) or any(e["kind"] == "skipped" for e in events)
    cant = unseen or gaps
    lights = []

    def light(key, state, title, text, short):
        lights.append({"key": key, "state": state, "title": title, "text": text, "short": short})

    changes = count(len(made), len(changed), "project ")
    hidden_work = (f"{many(unseen, 'program')} ran that this can't see inside." if unseen else
                   "Some steps were not recorded." if gaps else "")
    if deletes:
        light("files", BAD, "Something was deleted", f"{many(deletes, 'delete command')} ran. {changes}", "files deleted")
    elif far_changed:
        did = " or ".join(sorted(set(far_changed.values()), reverse=True))
        light("files", BAD, f"Claude {did} something outside this project", group(far_changed) + ".",
              f"{did if ' ' not in did else 'wrote'} outside")
    elif cant:
        light("files", UNKNOWN, "Can't tell if anything was deleted", f"No deletions seen. {hidden_work}",
              "can't tell: files")
    else:
        light("files", OK, "No deletions seen", changes, "no deletions")

    extra_secret = f" It also saw {saw(secrets)}." if secrets else ""
    if far_read:
        personal = any(place_of(p)[1] for p in far_read)
        went = any(far_read.values())
        light("outside", LOOK, "Claude read something personal" if personal else "Claude read outside this project",
              group(far_read) + "." + ("" if went else " Nothing from it went to Claude.") + extra_secret,
              f"read {many(len(far_read), ('personal ' if personal else 'outside ') + 'file')}")
    elif far_named:
        light("outside", LOOK, "Claude may have opened something outside this project",
              f"A command named {group(far_named)}." + extra_secret, "opened outside?")
    elif secrets:
        light("outside", LOOK, "Claude saw a password or key", f"It saw {saw(secrets)}.", "saw a password")
    elif cant:
        light("outside", UNKNOWN, "Can't tell what else Claude read", hidden_work, "can't tell: reads")
    else:
        light("outside", OK, "Nothing personal was opened", "Claude stayed inside this project." if not own else
              "Outside this project, only places you marked as fine or Claude's own notes.", "nothing personal")

    stopped = []
    if stopped_files:
        stopped.append(f"Claude tried to open {many(stopped_files, 'thing')} on it and was stopped.")
    if stopped_prompts:
        stopped.append(f"{many(stopped_prompts, 'message')} from you {'was' if stopped_prompts == 1 else 'were'} not sent.")
    if hidden:
        stopped.append(f"{many(sum(hidden.values()), 'private word')} hidden.")
    kept = stopped_files + stopped_prompts + len(hidden)
    if leaked:
        light("list", BAD, "Some of your private words reached Claude",
              f"{many(leaked, 'time')} a word on your list went to Claude. " + " ".join(stopped), "private list leaked")
    elif list_state is None:
        light("list", OFF, "You have no private list yet",
              "A private list keeps things away from Claude. To make one, run: "
              "python $HOME/.claude/sharing-view/view.py --list", "no private list")
    elif (cant or partial) and not kept:
        light("list", UNKNOWN, "Can't tell if your private list held",
              hidden_work or "Some output was too large to check fully.", "can't tell: list")
    else:
        text = " ".join(stopped) or "Nothing from your list was seen going to Claude."
        if (cant or partial) and kept:
            text += " Not everything could be checked."
        light("list", UNKNOWN if (cant or partial) else OK,
              "Can't tell if your private list held everything" if (cant or partial) else "Your private list held", text,
              f"{kept} kept back" if kept else "list held")

    if live:
        words = {"code": "Code was sent to its online copy.", "web": "Something was sent to a website.",
                 "computer": "Claude connected to another computer.", "database": "A database was used.",
                 "system": "A live system was changed.", "service": "A connected service may have been changed."}
        light("live", LOOK, "Something went beyond this computer", " ".join(dict.fromkeys(words[x] for x in live)),
              "went online")

    attention = sum(l["state"] in (LOOK, BAD) for l in lights)
    if problems:
        headline = "Recording has a problem"
    elif paused:
        headline = "Recording is paused"
    elif off and not attention:
        headline = "This was off for a while"
    elif attention:
        headline = ("One thing" if attention == 1 else {2: "Two", 3: "Three", 4: "Four"}[attention] + " things") + " to look at"
    elif any(l["state"] == UNKNOWN for l in lights):
        headline = "Nothing worrying seen, but not everything could be checked"
    else:
        headline = "Nothing needs your attention"

    raw = [dict(s) for s in story]
    story.sort(key=lambda s: s["t"], reverse=True)
    short = []
    for s in story:      # "Claude looked around" five times in a row is one line
        if short and short[-1]["text"] == s["text"]:
            short[-1]["n"] += 1
            short[-1]["detail"] += s["detail"]
            short[-1]["files"] = list(dict.fromkeys(short[-1].get("files", []) + s.get("files", [])))
        else:
            short.append(s)
    return {"headline": headline, "problems": list(problems), "paused": paused, "lights": lights, "story": short,
            "raw": raw, "requests": []}


def clock(t):
    return time.strftime("%H:%M", time.localtime(t)) if t else "     "


TINY = {BAD: "× warning", LOOK: "! look", UNKNOWN: "? unsure", OK: "√ ok", OFF: "- no list"}
ORDER = (BAD, LOOK, UNKNOWN, OK, OFF)


def status(model, width):
    """One line for under Claude Code's prompt, in the longest form that fits whole: what was kept back, then
    the most serious first."""
    if model["problems"]:
        forms = ["× live view: recording problem", "× recording problem", "× problem"]
    else:
        lights = sorted(model["lights"], key=lambda l: ORDER.index(l["state"]))
        kept = [l for l in lights if "kept back" in l["short"]]
        lights = kept + [l for l in lights if l not in kept]     # what was kept back leads the line
        part = {l["key"]: f"{'■' if l['key'] == 'list' and l['state'] == OK and l in kept else MARK[l['state']]} "
                          f"{l['short']}" for l in lights}
        worst = min(lights, key=lambda l: ORDER.index(l["state"]))
        alarm = worst if worst["state"] in (BAD, LOOK) else (kept or [worst])[0]
        flagged = [part[l["key"]] for l in lights if l in kept or l["state"] in (BAD, LOOK, UNKNOWN)]
        forms = ["  ".join(part.values()), "  ".join(flagged) or part[alarm["key"]],
                 "  ".join(dict.fromkeys(part[l["key"]] for l in kept + [alarm])), part[alarm["key"]],
                 TINY[worst["state"]]]     # a warning is never traded for the kept-back count
        if model["paused"]:
            forms = [f"paused  {f}" for f in forms] + ["paused"]
    return next((f for f in forms if len(f) <= width), forms[-1][: max(width, 1)])
