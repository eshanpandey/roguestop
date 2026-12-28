"""Live view in a second terminal. Reads the local log and Claude Code's local transcript. Sends nothing.

    python view.py              three lights and a plain story, updating (latest session, of this folder if any)
    python view.py --details    the same, with the exact commands
    python view.py --page       the same in your browser
    python view.py --statusline on     one line under Claude Code's prompt (off to remove)
    python view.py --fine FOLDER       reading here is fine, don't warn (--fine to list)
    python view.py --technical  the detailed view
    python view.py --receipt    print the receipt for that session
    python view.py --list       create your private list if needed and show where it is
    python view.py --mask on    also hide listed words in tool output (off by default)
    python view.py --explain on ask Claude to say what it is doing before each step (off by default)
    python view.py --pause      stop recording in every project (--resume to start again)
    python view.py --only       record only in this folder (repeat in others; --everywhere to undo)
    python view.py --delete     delete every stored log

Pausing and limiting stop the log only. Your private list is still checked.
"""
import json, os, re, shutil, subprocess, sys, textwrap, time
from datetime import datetime

import common, private
import claims, page, private_data, receipt, story, why
from record import label
from scan import scan

B, R, Y, G, D, X = "\033[1m", "\033[91m", "\033[93m", "\033[92m", "", "\033[0m"    # D: nothing is dimmed
C = "\033[96m"                                            # "can't tell"

def lines(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            for l in f:
                try:
                    v = json.loads(l)
                    if isinstance(v, dict):
                        yield v
                except ValueError:
                    pass
    except (OSError, TypeError):
        return

def pick():
    """The latest session of this folder, else the latest of any."""
    logs = common.logs()[::-1]
    here = os.path.normcase(os.path.realpath(os.getcwd()))
    for p in logs:
        cwd = next((e.get("cwd") for e in lines(p) if e.get("kind") == "start"), None)
        if cwd and os.path.normcase(os.path.realpath(cwd)) == here:
            return p
    return logs[0] if logs else None

def transcript_of(events):
    return next((e["transcript"] for e in reversed(events) if e.get("transcript")), None)

def when(entry):
    try:
        return datetime.fromisoformat(entry["timestamp"].replace("Z", "+00:00")).timestamp()
    except (KeyError, ValueError, AttributeError):
        return 0.0

def from_transcript(path, session):
    """What only the transcript shows: @ attachments, ! commands, what Claude said, calls asked for, and
    which of them succeeded."""
    extra, said, calls, succeeded, hidden, bang = [], [], [], set(), 0, ""
    def sent(what, text, t):
        extra.append({"kind": "sent", "source": "tool", "what": what, "chars": len(text), "session": session, "t": t,
                      "id": None, "found": scan(text[:1_000_000])[0], "private": private.words(text)[0]})
    for m in lines(path) if path else []:
        try:
            a = m.get("attachment") or {}
            if m.get("type") == "attachment" and a.get("type") == "file":
                name = private.mask(a.get("displayPath") or os.path.basename(a.get("filename", "")))[0]
                sent(f"@{name} (attached, no tool hook)", json.dumps(a.get("content"), ensure_ascii=False), when(m))
            content = (m.get("message") or {}).get("content")
            if m.get("type") == "user" and isinstance(content, str) and content.startswith("<bash-input>"):
                bang = scan(private.mask(content[12:].split("</bash-input>")[0])[0])[1][:80]
            elif m.get("type") == "user" and isinstance(content, str) and content.startswith("<bash-stdout>"):
                sent(f"! {bang} (typed with !, no hook ran)", content, when(m))
            elif m.get("type") == "user" and isinstance(content, list):
                succeeded |= {c.get("tool_use_id") for c in content if c.get("type") == "tool_result" and not c.get("is_error")}
            if m.get("type") != "assistant" or m.get("isSidechain") or claims.filler(m):
                continue
            for c in content:
                text = c.get("text") if c["type"] == "text" else c.get("thinking") if c["type"] == "thinking" else None
                if c["type"] == "thinking" and not text:
                    hidden += 1
                elif text:
                    text = private.mask(scan(text[:4000])[1])[0].replace(common.MARKER, "[private]")
                    said.append({"says": text, "who": "note" if c["type"] == "thinking" else "reply", "t": when(m)})
                elif c["type"] == "tool_use":
                    calls.append(dict(c, t=when(m)))
        except (AttributeError, KeyError, TypeError):
            continue        # the transcript format is not documented and can change
    return extra, said, calls, succeeded, hidden

def problems(events, calls, succeeded, session):
    """Reasons to believe recording has stopped."""
    out = []
    errors = [e for e in lines(common.ERRORS) if e.get("session") == session]
    if errors:
        out.append(f"{len(errors)} step(s) not recorded or checked (last: {errors[-1].get('error')})")
    seen = {e.get("id") for e in events if e.get("kind") in ("action", "kept", "skipped")}
    missed = [c for c in calls if c.get("id") in succeeded and c.get("id") not in seen
              and not common.was_off(c.get("t", 0))]
    if missed and not os.path.exists(common.PAUSE_FLAG):
        out.append(f"{len(missed)} call(s) ran that are not in the log")
    return out

def marks(found):
    return ", ".join(f"{n} {k}" for k, n in found.items())

def size(n):
    return f"{n}c" if n < 1000 else f"{n/1000:.1f}k"

def timeline(events, extra, said, calls, cwd):
    """One row per thing that happened, oldest first. A call and what it sent to the model share a row."""
    by_call = {}
    for e in events:
        if e["kind"] == "sent" and e.get("id"):
            by_call[e["id"]] = e
    rows, used = [], set()
    for e in events + extra:
        kind, use = e["kind"], e.get("id")
        if kind == "action":
            blocked = e.get("decision") == "block"
            got = by_call.get(use)
            used.add(use)
            what = f"{e['tool']} {e['what']}" if e.get("verb") != "ran" and not blocked else e["what"]
            what = what.replace(e["tool"] + " " + e["tool"], e["tool"])
            state = "stopped" if blocked else "failed" if not e["ok"] else e.get("verb", "other")
            rows.append({"t": e["t"], "state": state, "what": what, "sent": got, "kept": blocked,
                         "outside": bool(e.get("outside"))})
        elif kind == "kept" and e["how"] == "prompt stopped":
            rows.append({"t": e["t"], "state": "stopped", "what": e["what"], "kept": True})
        elif kind == "sent" and not use:
            who = {"prompt": "you", "instructions": "start", "git": "start"}.get(e.get("source"), "sent")
            rows.append({"t": e["t"], "state": who, "what": e["what"], "sent": e})
    hidden_words = {e.get("id"): e.get("count") for e in events if e["kind"] == "kept" and e["how"] == "masked"}
    asked = {e.get("id") for e in events if e["kind"] == "kept" and e["how"] == "asked"}
    logged = used
    for e in events:
        if e["kind"] == "action" and e.get("id") in hidden_words:
            for r in rows:
                if r["t"] == e["t"]:
                    r["note"] = f"{hidden_words[e['id']]} listed word(s) hidden"
                    r["kept"] = True
    for c in calls:
        if c.get("id") not in logged:
            text = label(c["name"], c.get("input") or {})
            text = private.mask(scan(text)[1])[0].replace(common.MARKER, "[private]")
            rows.append({"t": c["t"], "state": "asked" if c.get("id") in asked else "not run", "what": text})
    rows += [{"t": s["t"], "state": s["who"], "says": s["says"]} for s in said]
    return sorted(rows, key=lambda r: r["t"])

def outside_files(events):
    """What was touched outside the project: {path: (what happened, whether output went to the model)}."""
    out = {}
    sent = {e["id"] for e in events if e["kind"] == "sent" and e.get("id")}
    for e in events:
        if e["kind"] != "action" or e.get("ran") is False:
            continue
        read = {r["path"] for r in e.get("reads") or []}
        for o in e.get("outside") or []:
            path = o["path"]
            if e.get("verb") == "read":
                how = "read"
            elif e.get("verb") == "changed":
                how = "changed"
            else:
                how = "read (guess)" if path in read else "named (guess)"
            went = e.get("id") in sent and e.get("verb") != "changed"
            old = out.get(path)
            if not old or (went and not old[1]) or how.startswith(("read", "changed")):
                out[path] = (how, went or bool(old and old[1]))
    return out

def files_read(events):
    """(files read, how many of those are guesses from command text)."""
    exact = {e["what"] for e in events if e["kind"] == "action" and e.get("verb") == "read" and e.get("tool") == "Read" and e.get("ok")}
    guessed = {r["path"] for e in events if e["kind"] == "action" for r in e.get("reads") or []} - exact
    return len(exact | guessed), len(guessed)

def render(events, session, w, h):
    extra, said, calls, succeeded, hidden = from_transcript(transcript_of(events), session)
    cwd = next((e["cwd"] for e in events if e["kind"] == "start"), "")
    clip = lambda s, n: s if len(s) <= n else s[: max(n - 1, 1)] + "…"
    tail = lambda s, n: s if len(s) <= n else "…" + s[-max(n - 1, 1):]
    bar = lambda t: f"{B}{t}{X} {D}{'─' * max(0, w - len(t) - 1)}{X}"
    bad = problems(events, calls, succeeded, session)
    listed = private.load()
    rows = timeline(events, extra, said, calls, cwd)
    sent = [r["sent"] for r in rows if r.get("sent")]
    out = [clip(f"{os.path.basename(cwd) or cwd}  ·  last step {time.strftime('%H:%M:%S', time.localtime(events[-1]['t']))}", w)]
    if not common.recording(os.getcwd() if not cwd else cwd):
        out.append(f"{Y}{B}{clip('■ PAUSED: new steps are not being recorded (private list still checked)', w)}{X}")
    out += [f"{R}{B}■ RECORDING PROBLEM: {clip(p, w - 22)}{X}" for p in bad] or [f"{G}● no recording problems{X}"]
    masking = "hidden in tool output" if os.path.exists(common.MASK_FLAG) else "not hidden in output"
    if not listed.exists:
        out.append(f"{Y}{clip('No private list yet: run this command with --list', w)}{X}")
    else:
        out.append(f"{D}{clip(f'private list: {len(listed.paths)} files or folders, {len(listed.words)} words ({masking})', w)}{X}")
    out += [f"{R}{clip(f'private list line {n} ignored: {why}', w)}{X}" for n, why in listed.problems[:3]]
    n_read, n_guess = files_read(events)
    changed = len({e["what"] for e in events if e["kind"] == "action" and e.get("verb") == "changed" and e.get("ok")})
    ran = sum(e["kind"] == "action" and e.get("verb") == "ran" and e.get("ran") is not False for e in events)
    totals = (f"files read {n_read}" + (f" ({n_guess} guessed)" if n_guess else "") + f" · changed {changed} · commands {ran}"
              f" · sent to the model {len(sent)} ({size(sum(e['chars'] for e in sent))}) · kept back {sum(bool(r.get('kept')) for r in rows)}")
    out += [f"{B}{l}{X}" for l in textwrap.wrap(totals, w)] + [""]

    far = sorted(outside_files(events).items(), key=lambda kv: (not kv[1][1], kv[1][0].startswith("named")))
    out.append(bar(f"OUTSIDE YOUR PROJECT ({len(far)})"))
    for path, (how, went) in far[:6]:
        colour = f"{Y}{B}" if went else Y
        end = "  → SENT TO MODEL" if went else ""
        out.append(f"{colour}▲ {how:<13} {tail(path, w - 16 - len(end))}{end}{X}")
    if len(far) > 6:
        out.append(f"{Y}  and {len(far) - 6} more (--receipt lists them){X}")
    out += [] if far else [f"{D}nothing seen{X}"]

    out += ["", bar("WHAT HAPPENED, oldest first")]
    body = []      # (lines, whether something was sent)
    for r in rows:
        if "says" in r:
            wrapped = textwrap.wrap(" ".join(r["says"].split()), max(w - 9, 10))[:2] or [""]
            block = [f"{G}{r['state']:<8}{X}{wrapped[0]}"] + [f"        {l}" for l in wrapped[1:]]
        else:
            got = r.get("sent")
            flagged = got and (got["found"] or got.get("private"))
            notable = flagged or r.get("outside") or r.get("kept") or r["state"] in ("failed", "changed", "you", "sent", "asked")
            colour = G if r.get("kept") else Y if r.get("outside") else "" if notable else D
            dot = f"{R}●{X}" if flagged else " "
            amount = size(got["chars"]) if got else ""
            text = r["what"].replace(cwd + os.sep, "")
            block = [f"{colour}{r['state']:<8}{clip(text, w - 17):<{max(w - 17, 1)}}{X} {dot}{D}{amount:>6}{X}"]
            if got and got.get("private"):
                block.append(f"        {R}{B}{clip(str(got['private']) + ' listed word(s) went to the model', w - 8)}{X}")
            if flagged and got["found"]:
                block.append(f"        {R}{clip(marks(got['found']), w - 8)}{X}")
            if got and got.get("partial"):
                block.append(f"        {Y}too large to check fully{X}")
            if r.get("note"):
                block.append(f"        {G}{r['note']}{X}")
        body.append((block, bool(r.get("sent"))))
    foot = [f"{D}{'─' * w}{X}",
            f"{D}{clip('A size means that much went to the model. ● = pattern match.', w)}{X}",
            f"{D}{clip(f'Claude\'s reasoning is not shown. Logs deleted after {common.days()} days.', w)}{X}"]
    room = h - len(out) - len(foot) - 1
    shown = []
    while body and len(body[-1][0]) <= room:
        block, _ = body.pop()
        room -= len(block)
        shown = block + shown
    if body:
        earlier = sum(s for _, s in body)
        shown.insert(0, f"{D}… {len(body)} earlier line(s) not shown, {earlier} of them sent to the model{X}")
    out += shown
    return "\n".join(out + [""] * max(0, h - len(out) - len(foot)) + foot)

def model_of(path, events):
    """The plain-words model of one session."""
    session = events[-1].get("session", "")
    extra, _, calls, succeeded, _ = from_transcript(transcript_of(events), session)
    cwd = next((e["cwd"] for e in events if e["kind"] == "start"), "")
    listed = private.load()
    bad = problems(events, calls, succeeded, session)
    bad += [f"Line {n} of your private list is ignored: {why}." for n, why in listed.problems[:3]]
    began = min(e["t"] for e in events)
    off = [(a, b) for a, b in common.off_times() if b is None or b >= began]
    model = story.build(events, extra, bad, not common.recording(cwd or os.getcwd()),
                        True if listed.exists and (listed.paths or listed.words) else None, off=off)
    hide = lambda s: private.mask(scan(s)[1])[0].replace(common.MARKER, "[private]")
    refused = {e.get("id") for e in events if e.get("reason") == "private list"}
    model["requests"] = why.arrange(model["raw"], why.turns(lines(transcript_of(events)), when, hide, refused))
    return model, os.path.basename(cwd) or cwd

def colours():
    if os.environ.get("NO_COLOR"):
        return {k: "" for k in ("b", "d", "x", story.OK, story.LOOK, story.BAD, story.UNKNOWN, story.OFF)}
    return {"b": B, "d": D, "x": X, story.OK: G, story.LOOK: Y, story.BAD: R, story.UNKNOWN: C, story.OFF: ""}

def plain(model, project, w, h, details=False):
    """The three lights and the story, as terminal text."""
    c = colours()
    def wrap(text, indent, first=None):
        return textwrap.wrap(text, max(w, 24), initial_indent=" " * indent if first is None else first,
                             subsequent_indent=" " * indent) or [""]
    out = [f"{c['b']}{l}{c['x']}" for l in wrap(model["headline"], 0)]
    out += [f"{c['d']}{l}{c['x']}" for l in wrap(project, 0)] if project else []
    out += [f"{c[story.BAD]}{l}{c['x']}" for p in model["problems"] for l in wrap(p, 2, "× ")]
    out.append("")
    narrow = w < 56
    for l in model["lights"]:
        tag = f" {story.MARK[l['state']]}  {story.WORD[l['state']]:<11}"
        indent = 4 if narrow else len(tag)
        if narrow:
            out.append(f"{c[l['state']]}{c['b']}{tag.rstrip()}{c['x']}")
            out += [f"{c['b']}{x}{c['x']}" for x in wrap(l["title"], indent)]
        else:
            title = wrap(l["title"], indent)
            title[0] = title[0].lstrip()
            out.append(f"{c[l['state']]}{c['b']}{tag}{c['x']}{c['b']}{title[0]}{c['x']}")
            out += [f"{' ' * indent}{c['b']}{x.strip()}{c['x']}" for x in title[1:]]
        out += wrap(l["text"], indent)
        out.append("")
    title = "What you asked and what happened, latest request first" if model.get("requests") else \
        "What happened, newest first"
    out += [f"{c['b']}{x}{c['x']}" for x in wrap(title, 0)]

    def step_lines(s, indent):
        times = f" ({s['n']} times)" if s["n"] > 1 else ""
        block = wrap(s["text"] + times, indent + 7, " " * indent + story.clock(s["t"]).ljust(5) + "  ")
        if s.get("unsaid"):
            block += [f"{c[story.LOOK]}{x}{c['x']}" for x in wrap(s["unsaid"], indent + 7)]
        if details:
            for d in s["detail"]:
                block += [f"{c['d']}{x}{c['x']}" for x in wrap(d, indent + 9)]
        return block

    body = []
    for r in model.get("requests") or []:
        block = [""] if body else []
        asked = f"You asked: \u201c{r['asked']}\u201d" if r["asked"] else "Before your first request"
        block += [f"{c['b']}{x}{c['x']}" for x in wrap(asked, 2, "")]
        for step in r["steps"]:
            said = why.said_line(step["said"])
            if said:
                block += wrap(said, 4, "  ")
            for s in step["did"]:
                block += step_lines(s, 4)
        if r["after"]:
            block += wrap("Then Claude said: \u201c" + r["after"] + "\u201d", 4, "  ")
        body.append(block)
    if not model.get("requests"):
        body = [step_lines(s, 0) for s in model["story"]]
    foot = [] if details else [f"{c['d']}{x}{c['x']}" for x in wrap("Exact commands: add --details.", 0)]
    room = h - len(out) - len(foot) if h else 10 ** 9
    for i, block in enumerate(body):
        if len(block) > room - 1:
            if i == 0 and model.get("requests") and room > 4:     # keep the question and the newest steps
                out += block[:1] + [f"{c['d']}\u2026 earlier steps{c['x']}"] + block[-(room - 2):]
            else:
                out.append(f"{c['d']}\u2026 {len(body) - i} older{c['x']}")
            break
        out += block
        room -= len(block)
    if not body:
        out.append("Nothing yet.")
    return "\n".join(out + foot)

def write_page():
    path = pick()
    events = log_events(path) if path else []
    if events:
        model, project = model_of(path, events)
    else:
        model, project = {"headline": "Waiting for Claude Code", "problems": [], "lights": [], "story": []}, ""
    target = os.path.join(common.DIR, "page.html")
    with open(target + ".new", "w", encoding="utf-8") as f:
        f.write(page.render(model, project))
    for _ in range(5):      # Windows refuses while the browser is reading the old one
        try:
            os.replace(target + ".new", target)
            break
        except OSError:
            time.sleep(0.2)
    return target

def tint(line):
    """Colours each mark, and the words too when they need reading. The words carry the meaning without colour."""
    if os.environ.get("NO_COLOR"):
        return line
    c = colours()
    by = {story.MARK[k]: c[k] for k in (story.OK, story.LOOK, story.BAD, story.UNKNOWN)}
    by["■"] = c[story.OK]
    plain_text = "\033[22m\033[97m"      # Claude Code draws this line grey unless told otherwise
    out = []
    for part in line.split("  "):
        colour = by.get(part[:1]) if part[1:2] == " " else None
        if colour and part[0] in "√■":
            out.append(f"{colour}{part[0]}{X}{plain_text}{part[1:]}{X}")
        else:
            out.append(f"\033[22m{colour or plain_text}{part}{X}")
    return "  ".join(out)

def status_line(raw):
    """Claude Code runs this and shows what it prints under the prompt."""
    try:
        d = json.loads(raw or "{}")
    except ValueError:
        d = {}
    if os.path.exists(common.OFF_FLAG):
        return
    before = common.statusline_before()
    if before:
        try:
            shell = shutil.which("bash") if os.name == "nt" else None
            args = [shell, "-c", before] if shell else before
            r = subprocess.run(args, shell=not shell, input=raw, capture_output=True, encoding="utf-8",
                               errors="replace", timeout=3)
            if r.stdout.strip():
                print(r.stdout.rstrip("\n"))
        except (OSError, subprocess.SubprocessError):
            pass
    path = os.path.join(common.DIR, re.sub(r"[^\w\-]", "_", str(d.get("session_id", ""))) + ".jsonl")
    events = log_events(path)
    if not events:
        here = d.get("cwd") or os.getcwd()
        return print("live view: " + ("no steps yet" if common.recording(here) else "not recording"))
    model, _ = model_of(path, events)
    width = int(os.environ.get("COLUMNS") or 80) - 4
    print(tint(story.status(model, width)))

def setup_statusline(on):
    """Adds or removes our line in your Claude Code settings, keeping any status line you already had."""
    path = os.path.join(os.path.expanduser("~"), ".claude", "settings.json")
    try:
        with open(path, encoding="utf-8-sig") as f:
            settings = json.load(f)
        if not isinstance(settings, dict):
            raise ValueError
    except FileNotFoundError:
        settings = {}
    except ValueError:
        return print(f"Not changed: {path} is not valid JSON.")
    now = settings.get("statusLine") or {}
    had = str(now.get("command", ""))
    ours = "--statusline" in had and (common.DIR.replace("\\", "/") + "/view.py" in had or "sharing-view/view.py" in had)
    if on and not ours:
        with open(common.BEFORE, "w", encoding="utf-8") as f:
            json.dump(now, f)
        quoted = lambda p: '"' + p.replace("\\", "/") + '"'
        command = f"{quoted(sys.executable)} {quoted(os.path.join(common.DIR, 'view.py'))} --statusline"
        settings["statusLine"] = dict(now, type="command", command=command)
    elif not on and ours:
        try:
            with open(common.BEFORE, encoding="utf-8") as f:
                old = json.load(f)
        except (OSError, ValueError):
            old = {}
        if old:
            settings["statusLine"] = old
        else:
            settings.pop("statusLine", None)
        if os.path.exists(common.BEFORE):
            os.remove(common.BEFORE)
    else:
        return print("Nothing to change.")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path + ".new", "w", encoding="utf-8") as f:
        json.dump(settings, f, indent=2)
    os.replace(path + ".new", path)
    print("Status line added. Any status line you had still shows above it." if on else "Status line removed.")

def log_events(path):
    return [e for e in lines(path) if e.get("kind") and isinstance(e.get("t"), (int, float))]

def print_receipt():
    path = pick()
    if not path:
        return print("Nothing recorded yet.")
    events = log_events(path)
    session = events[-1].get("session", "")
    extra, _, calls, succeeded, _ = from_transcript(transcript_of(events), session)
    for p in problems(events, calls, succeeded, session):
        print("RECORDING PROBLEM:", p)
    skipped = sum(e.get("kind") == "skipped" for e in events)
    if skipped:
        print(f"RECORDING WAS PAUSED for {skipped} call(s): this receipt does not cover them.")
    reads = dict.fromkeys(r["path"] for e in events for r in e.get("reads") or [])
    print(receipt.render(events + extra), end="")
    if reads:
        print("Files read by commands (guessed from their text):")
        for p in list(reads)[:20]:
            print("  " + p)

def main(argv):
    if os.name == "nt":
        os.system("")       # turns on colour and cursor codes in the Windows console
    for s in (sys.stdout, sys.stderr):
        s.reconfigure(encoding="utf-8", errors="replace")
    os.makedirs(common.DIR, mode=0o700, exist_ok=True)
    if argv == ["--statusline"]:
        return status_line(sys.stdin.buffer.read().decode("utf-8", errors="replace"))
    common.prune()
    if "--statusline" in argv:
        return setup_statusline(argv[argv.index("--statusline") + 1:][:1] != ["off"])
    if "--fine" in argv:
        more = argv[argv.index("--fine") + 1:]
        if more:
            place = os.path.abspath(os.path.expanduser(more[0]))
            story.fine_file().parent.mkdir(parents=True, exist_ok=True)
            with open(story.fine_file(), "a", encoding="utf-8") as f:
                f.write(place + "\n")
        return print("\n".join(["Fine to read without a warning:", "  Claude's own notes and setup"]
                               + ["  " + p for p in story.fine_places()] + [f"Edit the list: {story.fine_file()}"]))
    if "--page" in argv:
        if "--once" in argv:
            return print(f"Your page: {write_page()}")
        import serve
        print("Opening your live view. Keep this running; Ctrl+C to stop.")
        return serve.main()
    if "--delete" in argv:
        for p in common.logs() + [common.ERRORS, os.path.join(common.DIR, "page.html")]:
            if os.path.exists(p):
                os.remove(p)
        return print("Deleted every stored log.")
    if "--pause" in argv or "--resume" in argv:
        if "--pause" in argv:
            open(common.PAUSE_FLAG, "w").close()
            return print("Paused: nothing is recorded in any project. Your private list is still checked.")
        if os.path.exists(common.PAUSE_FLAG):
            os.remove(common.PAUSE_FLAG)
        return print("Recording again.")
    if "--only" in argv or "--everywhere" in argv:
        if "--everywhere" in argv:
            if os.path.exists(common.ONLY):
                os.remove(common.ONLY)
            return print("Recording in every project.")
        folders = list(dict.fromkeys(common.only_folders() + [os.getcwd()]))
        with open(common.ONLY, "w", encoding="utf-8") as f:
            f.write("\n".join(folders) + "\n")
        return print("Recording only in:\n" + "\n".join("  " + p for p in folders))
    if "--list" in argv:
        path = private_data.list_path()
        if not path.exists():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(private_data.STARTER, encoding="utf-8")
        return print(f"Your private list: {path}\nAdd one folder, file, word or phrase per line.")
    if "--mask" in argv:
        on = argv[argv.index("--mask") + 1:][:1] == ["on"]
        if on:
            open(common.MASK_FLAG, "w").close()
        elif os.path.exists(common.MASK_FLAG):
            os.remove(common.MASK_FLAG)
        return print("Listed words are now " + ("hidden in tool output (not in failed commands)." if on else "not hidden in tool output."))
    if "--explain" in argv:
        on = argv[argv.index("--explain") + 1:][:1] == ["on"]
        if on:
            open(common.EXPLAIN_FLAG, "w").close()
        elif os.path.exists(common.EXPLAIN_FLAG):
            os.remove(common.EXPLAIN_FLAG)
        return print("From your next Claude Code session, Claude is " +
                     ("asked to say one plain sentence before each step. It may not always do it." if on else
                      "no longer asked to explain each step."))
    if "--receipt" in argv:
        return print_receipt()
    last = None
    while True:
        path = pick()
        size_ = shutil.get_terminal_size((80, 45))
        events = log_events(path) if path else []
        stamp = []
        for p in (path, transcript_of(events), common.ERRORS, str(private_data.list_path()), common.MASK_FLAG,
                  common.PAUSE_FLAG, common.ONLY, str(story.fine_file())):
            try:
                stamp.append((p, os.stat(p).st_mtime_ns, os.stat(p).st_size))
            except (OSError, TypeError):
                stamp.append(p)
        if (stamp, size_) != last:
            last = (stamp, size_)
            private._cache = None
            if not events:
                body = "Waiting. Start Claude Code with the plugin installed, in another terminal."
            elif "--technical" in argv:
                body = render(events, events[-1].get("session", ""), size_[0], size_[1] - 1)
            else:
                model, project = model_of(path, events)
                body = plain(model, project, size_[0], 0 if "--once" in argv else size_[1] - 1, "--details" in argv)
            sys.stdout.write("\033[H\033[2J\033[3J" + body)
            sys.stdout.flush()
        if "--once" in argv:
            return print()
        time.sleep(0.7)

if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except KeyboardInterrupt:
        pass
