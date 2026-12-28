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
    return ntpath.basename(tidy(path).rstrip("/")) or "a folder"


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
    return "another folder on this computer", False


def a(noun):
    return ("an " if noun[0] in "aeiou" else "a ") + noun


def many(n, noun, plural=None):
    return f"{n} {noun if n == 1 else plural or noun + 's'}"


def saw(found):
    names = {"email": "email address", "phone": "phone number"}
    return ", ".join(many(n, names.get(k, k), "email addresses" if k == "email" else None) for k, n in found.items())


def build(events, extra=(), problems=(), paused=False, list_state=None, places=None):
    """Everything the views show. `list_state` is None when there is no private list."""
    places = fine_places() if places is None else places
    sent_by = {e["id"]: e for e in events if e["kind"] == "sent" and e.get("id")}
    hidden = {e.get("id"): e.get("count", 1) for e in events if e["kind"] == "kept" and e["how"] == "masked"}
    story, changed, far_read, far_named, far_changed = [], set(), {}, {}, {}
    deletes = unseen = stopped_files = stopped_prompts = leaked = partial = own = 0
    live, secrets = [], {}

    def say(t, text, detail=(), tone=""):
        story.append({"t": t, "text": text, "detail": [d for d in detail if d], "tone": tone, "n": 1})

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
                    far_changed.update({p: 1 for p in outside if not is_fine(p, places)})
                    if not outside:
                        changed.add(what)
                    say(t, f"Claude changed {name_of(what)}" + (" outside this project." if outside else "."),
                        detail, LOOK if outside else "")
                continue
            if verb == "read":
                if outside:
                    p = outside[0]
                    if is_fine(p, places):
                        own += 1
                        say(t, "Claude read from a place you marked as fine, or its own notes.", detail)
                    else:
                        far_read[p] = went
                        say(t, f"Claude read {a(kind_of(p))} from {place_of(p)[0]}.", detail, LOOK)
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
            for w in does.get("writes", []):
                if w.get("outside") and not is_fine(w["path"], places):
                    far_changed[w["path"]] = 1
                elif not w.get("outside") and e.get("ok"):
                    changed.add(w["path"])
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
            warn = [p for p in far if not is_fine(p, places)]
            if warn:
                say(t, f"Claude read {a(kind_of(warn[0]))} from {place_of(warn[0])[0]}."
                    + (f" And {many(len(warn) - 1, 'other file')}." if len(warn) > 1 else ""), detail, LOOK)
                said = True
            if far and not warn and not said and not does.get("unseen"):
                say(t, "Claude read from a place you marked as fine, or its own notes.", detail)
                said = True
            if does.get("unseen") or not does:
                unseen += 1
                if not said:
                    say(t, "Claude ran a program. What it did can't be seen from here.", detail, UNKNOWN)
            elif not said:
                if does.get("writes"):
                    say(t, "Claude saved a file.", detail)
                elif reads:
                    say(t, f"Claude read {name_of(reads[0]['path'])}" + (" and more." if len(reads) > 1 else "."), detail)
                else:
                    say(t, "Claude looked around.", detail)

    gaps = bool(problems) or paused or any(e["kind"] == "skipped" for e in events)
    cant = unseen or gaps
    lights = []

    def light(key, state, title, text, short):
        lights.append({"key": key, "state": state, "title": title, "text": text, "short": short})

    changes = f"{many(len(changed), 'project file was', 'project files were')} changed." if changed else "No project files were changed."
    hidden_work = (f"{many(unseen, 'program')} ran that this can't see inside." if unseen else
                   "Some steps were not recorded." if gaps else "")
    if deletes:
        light("files", BAD, "Something was deleted", f"{many(deletes, 'delete command')} ran. {changes}", "files deleted")
    elif far_changed:
        light("files", BAD, "Claude changed something outside this project",
              f"{many(len(far_changed), 'file')} outside this project.", "outside file changed")
    elif cant:
        light("files", UNKNOWN, "Can't tell if your files are all safe", f"No deletions seen. {hidden_work}",
              "files: can't tell")
    else:
        light("files", OK, "Your files are safe", f"No deletions seen. {changes}", "files safe")

    def group(paths):
        by = {}
        for p in paths:
            key = (kind_of(p), place_of(p)[0])
            by[key] = by.get(key, 0) + 1
        return " ".join(f"{many(n, k)} from {w}." for (k, w), n in by.items())

    extra_secret = f" It also saw {saw(secrets)}." if secrets else ""
    if far_read:
        personal = any(place_of(p)[1] for p in far_read)
        went = any(far_read.values())
        kinds = {kind_of(p) for p in far_read}
        noun = kinds.pop() if len(kinds) == 1 else "file"
        light("outside", LOOK, "Claude read something personal" if personal else "Claude read outside this project",
              group(far_read) + ("" if went else " Nothing from it went to Claude.") + extra_secret,
              f"read {many(len(far_read), ('personal ' if personal else 'outside ') + noun)}")
    elif far_named:
        light("outside", LOOK, "Claude may have opened something outside this project",
              many(len(far_named), "place") + " outside this project was named in a command." + extra_secret,
              "may have looked outside")
    elif secrets:
        light("outside", LOOK, "Claude saw a password or key", f"It saw {saw(secrets)}.", "saw a password or key")
    elif cant:
        light("outside", UNKNOWN, "Can't tell what else Claude read", hidden_work, "reading: can't tell")
    else:
        light("outside", OK, "Nothing personal was opened", "Claude stayed inside this project." if not own else
              "Outside this project, only places you marked as fine or Claude's own notes.", "nothing personal")

    stopped = []
    if stopped_files:
        stopped.append(f"Claude tried to open {many(stopped_files, 'thing')} on it and was stopped.")
    if stopped_prompts:
        stopped.append(f"{many(stopped_prompts, 'message')} from you was not sent.")
    if hidden:
        stopped.append(f"{many(sum(hidden.values()), 'private word')} hidden.")
    kept = stopped_files + stopped_prompts + len(hidden)
    if leaked:
        light("list", BAD, "Some of your private words reached Claude",
              f"{many(leaked, 'time')} a word on your list went to Claude. " + " ".join(stopped),
              f"{many(leaked, 'private word')} got through")
    elif list_state is None:
        light("list", OFF, "You have no private list yet", "Make one to keep things away from Claude.", "no private list")
    elif (cant or partial) and not kept:
        light("list", UNKNOWN, "Can't tell if your private list held",
              hidden_work or "Some output was too large to check fully.", "private list: can't tell")
    else:
        text = " ".join(stopped) or "Nothing from your list was seen going to Claude."
        if (cant or partial) and kept:
            text += " Not everything could be checked."
        light("list", UNKNOWN if (cant or partial) else OK, "Your private list held", text,
              f"{kept} kept back" if kept else "list held")

    if live:
        words = {"code": "Code was sent to its online copy.", "web": "Something was sent to a website.",
                 "computer": "Claude connected to another computer.", "database": "A database was used.",
                 "system": "A live system was changed.", "service": "A connected service may have been changed."}
        light("live", LOOK, "Something went beyond this computer", " ".join(dict.fromkeys(words[x] for x in live)),
              "something went online")

    attention = sum(l["state"] in (LOOK, BAD) for l in lights)
    if problems:
        headline = "Recording has a problem"
    elif paused:
        headline = "Recording is paused"
    elif attention:
        headline = ("One thing" if attention == 1 else {2: "Two", 3: "Three", 4: "Four"}[attention] + " things") + " to look at"
    elif any(l["state"] == UNKNOWN for l in lights):
        headline = "Nothing worrying seen, but not everything could be checked"
    else:
        headline = "Nothing needs your attention"

    story.sort(key=lambda s: s["t"], reverse=True)
    short = []
    for s in story:      # "Claude looked around" five times in a row is one line
        if short and short[-1]["text"] == s["text"]:
            short[-1]["n"] += 1
            short[-1]["detail"] += s["detail"]
        else:
            short.append(s)
    return {"headline": headline, "problems": list(problems), "paused": paused, "lights": lights, "story": short}


def clock(t):
    return time.strftime("%H:%M", time.localtime(t)) if t else "     "


def status(model, width):
    """One line for under Claude Code's prompt."""
    if model["problems"]:
        return "× live view: recording problem"
    parts = [f"{MARK[l['state']] if l['key'] != 'list' or l['state'] != OK or 'kept' not in l['short'] else '■'} "
             f"{l['short']}" for l in model["lights"]]
    if model["paused"]:
        parts.insert(0, "paused")
    line = "  ".join(parts)
    if len(line) <= width:
        return line
    look = [p for p, l in zip(parts[-len(model["lights"]):], model["lights"]) if l["state"] in (LOOK, BAD)]
    line = "  ".join(look) or model["headline"]
    return line if len(line) <= width else line[: max(width - 1, 1)] + "…"
