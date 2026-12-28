"""Live view in a second terminal. Reads the local log and Claude Code's local transcript. Sends nothing.

    python view.py              follow the latest session (of the folder you are in, if there is one)
    python view.py --receipt    print the receipt for that session
    python view.py --list       create your private list if needed and show where it is
    python view.py --mask on    also hide listed words in tool output (off by default)
    python view.py --delete     delete every stored log
"""
import json, os, shutil, sys, textwrap, time

import common, private
import private_data, receipt
from record import label
from scan import scan

B, R, Y, G, D, X = "\033[1m", "\033[31m", "\033[33m", "\033[32m", "\033[2m", "\033[0m"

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

def from_transcript(path, session):
    """What only the transcript shows: @ attachments, ! commands, what Claude said, and calls that succeeded."""
    extra, turns, succeeded, hidden, bang = [], [], set(), 0, ""
    def sent(what, text):
        extra.append({"kind": "sent", "source": "tool", "what": what, "chars": len(text), "session": session,
                      "found": scan(text[:1_000_000])[0], "private": private.words(text)[0]})
    for m in lines(path) if path else []:
        try:
            a = m.get("attachment") or {}
            if m.get("type") == "attachment" and a.get("type") == "file":
                name = private.mask(a.get("displayPath") or os.path.basename(a.get("filename", "")))[0]
                sent(f"@{name} (attached, no tool hook)", json.dumps(a.get("content"), ensure_ascii=False))
            content = (m.get("message") or {}).get("content")
            if m.get("type") == "user" and isinstance(content, str) and content.startswith("<bash-input>"):
                bang = scan(private.mask(content[12:].split("</bash-input>")[0])[0])[1][:80]
            elif m.get("type") == "user" and isinstance(content, str) and content.startswith("<bash-stdout>"):
                sent(f"! {bang} (typed with !, no hook ran)", content)
            elif m.get("type") == "user" and isinstance(content, list):
                succeeded |= {c.get("tool_use_id") for c in content if c.get("type") == "tool_result" and not c.get("is_error")}
            if m.get("type") != "assistant" or m.get("isSidechain"):
                continue
            for c in content:
                said = c.get("text") if c["type"] == "text" else c.get("thinking") if c["type"] == "thinking" else None
                if c["type"] == "thinking" and not said:
                    hidden += 1
                elif said:
                    said = private.mask(scan(said[:4000])[1])[0].replace(common.MARKER, "[private]")
                    turns.append({"says": said, "kind": "note" if c["type"] == "thinking" else "reply", "did": []})
                elif c["type"] == "tool_use":
                    if not turns:
                        turns.append({"says": None, "did": []})
                    turns[-1]["did"].append(c)
        except (AttributeError, KeyError, TypeError):
            continue        # the transcript format is not documented and can change
    return extra, turns, succeeded, hidden

def problems(events, turns, succeeded, session):
    """Reasons to believe recording has stopped."""
    out = []
    errors = [e for e in lines(common.ERRORS) if e.get("session") == session]
    if errors:
        out.append(f"{len(errors)} step(s) not recorded or checked (last: {errors[-1].get('error')})")
    seen = {e.get("id") for e in events if e.get("kind") in ("action", "kept")}
    missed = [c for t in turns for c in t["did"] if c.get("id") in succeeded and c.get("id") not in seen]
    if missed:
        out.append(f"{len(missed)} call(s) ran that are not in the log")
    return out

def marks(found):
    return ", ".join(f"{n} {k}" for k, n in found.items())

def size(n):
    return f"{n}c" if n < 1000 else f"{n/1000:.1f}k"

def render(events, session, w, h):
    acts = [e for e in events if e["kind"] == "action" and e.get("ran") is not False]
    kept = [dict(e, how="blocked") if e["kind"] == "action" else e
            for e in events if e["kind"] == "kept" or e.get("decision") == "block"]
    extra, turns, succeeded, hidden = from_transcript(transcript_of(events), session)
    sent = [e for e in events if e["kind"] == "sent"] + extra
    cwd = next((e["cwd"] for e in events if e["kind"] == "start"), "")
    clip = lambda s, n: s if len(s) <= n else s[: max(n - 1, 1)] + "…"
    bar = lambda t: f"{B}{t}{X} {D}{'─' * max(0, w - len(t) - 1)}{X}"
    count = lambda v: sum(e["verb"] == v for e in acts)
    bad = problems(events, turns, succeeded, session)
    listed = private.load()
    masking = "hidden in tool output" if os.path.exists(common.MASK_FLAG) else "not hidden in output"
    out = [clip(f"{os.path.basename(cwd) or cwd}  ·  last step {time.strftime('%H:%M:%S', time.localtime(events[-1]['t']))}", w)]
    out += [f"{R}{B}■ RECORDING PROBLEM: {clip(p, w - 22)}{X}" for p in bad] or [f"{G}● recording{X}"]
    if not listed.exists:
        out.append(f"{Y}{clip('No private list yet: run this command with --list', w)}{X}")
    else:
        out.append(f"{D}{clip(f'private list: {len(listed.paths)} files or folders, {len(listed.words)} words ({masking})', w)}{X}")
    out += [f"{R}{clip(f'private list line {n} ignored: {why}', w)}{X}" for n, why in listed.problems[:3]]
    totals = (f"read {count('read')} · changed {count('changed')} · ran {count('ran')} · sent {len(sent)} items, "
              f"{size(sum(e['chars'] for e in sent))} · kept back {sum(e['how'] != 'asked' for e in kept)}")
    out += [f"{B}{clip(totals, w)}{X}", ""]
    out.append(bar("KEPT BACK OR ASKED (your private list)"))
    for e in kept[-4:]:
        how = {"blocked": "stopped", "masked": f"{e.get('count')} hidden", "prompt stopped": "stopped", "asked": "asked"}.get(e["how"], e["how"])
        out.append(f"{G}■ {how:<9}{X}{clip(e['what'], w - 12)}")
    out += [] if kept else [f"{D}nothing yet{X}"]
    out += ["", bar("SENT TO THE MODEL")]
    for e in sent[-max(3, (h - 26) // 3):]:
        flag = f"{R}●{X}" if e["found"] or e.get("private") else f"{D}·{X}"
        out.append(f"{flag} {clip(e['what'], w - 10):<{w - 10}} {size(e['chars']):>6}")
        if e.get("private"):
            out.append(f"    {R}{B}{clip(str(e['private']) + ' listed word(s) went to the model', w - 4)}{X}")
        if e["found"]:
            out.append(f"    {R}{clip(marks(e['found']), w - 4)}{X}")
        if e.get("partial"):
            out.append(f"    {Y}too large to check fully{X}")
    out += ["", bar("WHAT CLAUDE SAID → WHAT IT DID")]
    said = []
    for t in turns[-6:]:
        if t["says"]:
            wrapped = textwrap.wrap(" ".join(t["says"].split()), max(w - 8, 10))[:2] or [""]
            said.append(f"{G}{t['kind']:<6}{X}{wrapped[0]}")
            said += [f"      {l}" for l in wrapped[1:]]
        for c in t["did"]:
            ran = next((e for e in acts if e.get("id") == c["id"]), None)
            stopped = any(e["how"] == "blocked" and e.get("id") == c["id"] for e in kept)
            state = "stopped" if stopped else "asked" if not ran else "failed" if not ran["ok"] else ran["verb"]
            if stopped:
                text = c["name"]
            else:
                text = private.mask(scan(label(c["name"], c.get("input") or {}))[1])[0].replace(common.MARKER, "[private]")
            said.append(f"  {D}{state:<8}{X}{clip(text.replace(cwd + os.sep, ''), w - 10)}")
            for o in (ran or {}).get("outside", []):
                said.append(f"          {Y}▲ outside the project{' (guess)' if o['guess'] else ''}{X}")
    if not turns:   # no transcript to read, so list the calls from the log
        said = [f"  {D}{e['verb']:<8}{X}{clip(e['what'], w - 10)}" for e in acts[-10:]]
    foot = [f"{D}{'─' * w}{X}",
            clip(f"Reasoning: not shown ({hidden} thinking blocks had no text).", w),
            f"{D}{clip('A “note” is written for you. It is not the reasoning.', w)}{X}",
            f"{D}{clip('● = pattern match. Unlisted names and addresses are missed.', w)}{X}",
            f"{D}{clip(f'Local only. Logs deleted after {common.days()} days.', w)}{X}"]
    room = h - len(out) - len(foot)
    out += said[-room:] if room > 0 else []
    return "\n".join(out + [""] * max(0, h - len(out) - len(foot)) + foot)

def log_events(path):
    return [e for e in lines(path) if e.get("kind") and isinstance(e.get("t"), (int, float))]

def print_receipt():
    path = pick()
    if not path:
        return print("Nothing recorded yet.")
    events = log_events(path)
    session = events[-1].get("session", "")
    extra, turns, succeeded, _ = from_transcript(transcript_of(events), session)
    for p in problems(events, turns, succeeded, session):
        print("RECORDING PROBLEM:", p)
    print(receipt.render(events + extra), end="")

def main(argv):
    if os.name == "nt":
        os.system("")       # turns on colour and cursor codes in the Windows console
    for s in (sys.stdout, sys.stderr):
        s.reconfigure(encoding="utf-8", errors="replace")
    os.makedirs(common.DIR, mode=0o700, exist_ok=True)
    common.prune()
    if "--delete" in argv:
        for p in common.logs() + [common.ERRORS]:
            if os.path.exists(p):
                os.remove(p)
        return print("Deleted every stored log.")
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
    if "--receipt" in argv:
        return print_receipt()
    last = None
    while True:
        path = pick()
        size_ = shutil.get_terminal_size((80, 45))
        events = log_events(path) if path else []
        stamp = []
        for p in (path, transcript_of(events), common.ERRORS, str(private_data.list_path()), common.MASK_FLAG):
            try:
                stamp.append((p, os.stat(p).st_mtime_ns, os.stat(p).st_size))
            except (OSError, TypeError):
                stamp.append(p)
        if (stamp, size_) != last:
            last = (stamp, size_)
            private._cache = None
            body = render(events, events[-1].get("session", ""), size_[0], size_[1] - 1) if events else \
                "Waiting. Start Claude Code with the plugin installed, in another terminal."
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
