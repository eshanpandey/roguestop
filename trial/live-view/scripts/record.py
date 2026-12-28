"""Hook: keeps your listed things back and notes what happened. It does both in one place so that the log
says what was really sent. Stores labels, sizes and counts, never contents or listed words. No network.
If anything goes wrong or takes too long, the call goes ahead and you are told."""
import json, os, re, subprocess, sys, threading, time

LIMIT = float(os.environ.get("SHARING_VIEW_LIMIT", "8"))    # seconds; hooks.json allows 15
SCAN_MAX = 1_000_000

import cmdparse
from cmdparse import COMMAND_TOOLS

def fail(event, session, why):
    """Say that this step was not recorded or checked, and let it go ahead."""
    try:
        from common import DIR, ERRORS
        os.makedirs(DIR, mode=0o700, exist_ok=True)
        with open(ERRORS, "a", encoding="utf-8") as f:
            f.write(json.dumps({"t": time.time(), "session": session, "event": event, "error": why}) + "\n")
    except Exception:
        pass
    print(json.dumps({"systemMessage": f"Live view: this step was not recorded and your private list was not checked ({why})."}), flush=True)

def strings(v):
    if isinstance(v, str):
        yield v
    elif isinstance(v, dict):
        for k, x in v.items():
            if k not in ("originalFile", "base64", "signature"):
                yield from strings(x)
    elif isinstance(v, list):
        for x in v:
            yield from strings(x)

def sent_text(tool, resp):
    """The part of a tool result that the model reads back."""
    if not isinstance(resp, dict):
        return "\n".join(strings(resp))
    if tool == "Read":
        f = resp.get("file")
        return "\n".join(strings(f.get("content", f) if isinstance(f, dict) else resp))
    if tool in COMMAND_TOOLS:
        return "\n".join(s for s in (resp.get("stdout"), resp.get("stderr")) if isinstance(s, str) and s)
    if tool in ("Write", "Edit", "NotebookEdit"):
        return ""   # the content went from the model to disk, not to the model
    return "\n".join(strings(resp))

def is_outside(p, cwd):
    norm = lambda x: os.path.normcase(os.path.realpath(x))
    root, p = norm(cwd), norm(cmdparse.resolve(p, cwd))
    return p != root and not p.startswith(root.rstrip(os.sep) + os.sep)

def outside(tool, inp, cwd):
    """Paths outside the project. Exact for file tools, a guess for shell commands."""
    hits = [(inp[k], False) for k in ("file_path", "path", "notebook_path")
            if isinstance(inp.get(k), str) and is_outside(inp[k], cwd)]
    command = inp.get("command")
    if tool in COMMAND_TOOLS and isinstance(command, str):
        named = cmdparse.named_paths(tool, command, cwd) + cmdparse.reads(tool, command, cwd)
        hits += [(p, True) for p in dict.fromkeys(named) if is_outside(p, cwd)]
    return hits[:20]

def page_address(text):
    """Whether the text points at the page's server on this computer."""
    from common import DIR
    try:
        with open(os.path.join(DIR, "server.json"), encoding="utf-8") as f:
            port = int(json.load(f)["port"])
    except (OSError, ValueError, KeyError, TypeError):
        return False
    return bool(re.search(rf"(?i)(?:127\.\d+\.\d+\.\d+|localhost|\[::1\]|0\.0\.0\.0|127\.1):{port}\b", text))

def open_page():
    """Starts the page's server on its own, so that it outlives this hook. It opens the browser itself."""
    from common import DIR, OFF_FLAG
    here = os.path.dirname(os.path.abspath(__file__))
    launcher(DIR, here)
    args = dict(stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, close_fds=True)
    command = [sys.executable, os.path.join(here, "serve.py")]
    if os.name != "nt":
        subprocess.Popen(command, start_new_session=True, **args)
        return
    flags = 0x00000008 | 0x00000200          # no console, own process group
    try:
        subprocess.Popen(command, creationflags=flags | 0x01000000, **args)     # and outside the caller's job
    except OSError:
        subprocess.Popen(command, creationflags=flags, **args)

def launcher(folder, here):
    """view.py in a fixed place, wherever the plugin is installed."""
    with open(os.path.join(folder, "view.py"), "w", encoding="utf-8") as f:
        f.write("# Opens the live view from wherever the plugin is installed.\nimport runpy, sys\n"
                f"sys.path.insert(0, {here!r})\nrunpy.run_path({os.path.join(here, 'view.py')!r}, run_name='__main__')\n")

def alarm(e):
    """Why this step is worth interrupting for, or ""."""
    from story import fine_places, is_fine
    does, places = e.get("does") or {}, fine_places()
    if does.get("deletes"):
        return "something was deleted"
    far = [w["path"] for w in does.get("writes", []) if w.get("outside")]
    if e.get("verb") == "changed" and e.get("ok"):
        far += [o["path"] for o in e.get("outside") or []]
    did = "created" if e.get("created") else "changed"
    return f"a file outside this project was {did}" if any(not is_fine(p, places) for p in far) else ""

def touches_our_settings(tool, inp, cwd):
    """The agent must not mark places as fine, pause recording or rewrite the log."""
    from common import DIR
    from private_data import without_elsewhere
    command = inp.get("command")
    if tool in COMMAND_TOOLS and isinstance(command, str):
        if re.search(r"view\.py[^\n;|&]*--(fine|pause|only|delete|mask|statusline|explain|page)", command):
            return True
        # The page has the buttons: the agent may not start it, reach it, or type the command that opens it.
        if re.search(r"\bserve\.py\b|\bimport\s+serve\b|-m\s+serve\b|roguestop-live-view:open", command):
            return True
        if page_address(command):
            return True
        return bool(re.search(r"(always-fine\.txt|[\\/]sharing-view[\\/]|\.roguestop)", without_elsewhere(command))
                    and verb_changes(tool, command))
    if page_address(str(inp.get("url") or "")):
        return True
    if verb_of(tool) != "changed":
        return False
    p = str(inp.get("file_path") or inp.get("notebook_path") or "")
    if not p:
        return False
    norm = lambda x: os.path.normcase(os.path.realpath(x))
    p = norm(cmdparse.resolve(p, cwd))
    fine = norm(os.path.join(os.path.expanduser("~"), ".roguestop", "always-fine.txt"))
    return p == fine or p.startswith(norm(DIR) + os.sep)

def new_files(tool, inp, cwd):
    """The files this call would write that do not exist yet, so that they can be called created, not changed."""
    paths = []
    if verb_of(tool) == "changed":
        paths = [target(tool, inp)]
    elif tool in COMMAND_TOOLS and isinstance(inp.get("command"), str):
        paths = [p for p in cmdparse.classify(tool, inp["command"])["writes"] if p != "a download"]
    return [p for p in paths if p and not os.path.lexists(cmdparse.resolve(p, cwd))]

def verb_changes(tool, command):
    does = cmdparse.classify(tool, command)
    return bool(does["deletes"] or does["writes"])

def label(tool, inp):
    if isinstance(inp.get("command"), str):
        return "$ " + " ".join(cmdparse.short(inp["command"][:4000]).split())
    p = inp.get("file_path") or inp.get("path") or inp.get("url") or inp.get("query") or inp.get("description") or ""
    return f"{tool} {p}".strip()

def verb_of(tool):
    if tool in COMMAND_TOOLS:
        return "ran"
    return {"Read": "read", "Grep": "read", "Glob": "read", "Write": "changed", "Edit": "changed",
            "NotebookEdit": "changed"}.get(tool, "other")

def target(tool, inp):
    p = inp.get("file_path") or inp.get("path") or inp.get("notebook_path")
    return p if verb_of(tool) in ("read", "changed") and p else label(tool, inp)

def reply(event, **k):
    print(json.dumps({"hookSpecificOutput": dict(hookEventName=event, **k)}), flush=True)

def handle(d):
    from common import DIR, EXPLAIN, EXPLAIN_FLAG, MARKER, MASK_FLAG, OFF_FLAG, prune, recording
    from scan import scan
    import private

    ev, cwd, session = d["hook_event_name"], d.get("cwd") or ".", d["session_id"]
    os.makedirs(DIR, mode=0o700, exist_ok=True)
    if ev == "UserPromptSubmit" and re.fullmatch(r"\s*/(?:roguestop-live-view:)?open\s*", d.get("prompt", "")):
        open_page()      # done here, so no model call is made and Claude is not involved
        print(json.dumps({"continue": False, "stopReason": "Opening your live view in your browser. If nothing "
                          "opens, run: python $HOME/.claude/sharing-view/view.py --page"}), flush=True)
        return 0
    if os.path.exists(OFF_FLAG):
        return 0
    log = os.path.join(DIR, re.sub(r"[^\w\-]", "_", session) + ".jsonl")

    on = recording(cwd)

    def write(e):
        e.update(session=session, t=time.time(), agent=bool(d.get("agent_id")))
        fd = os.open(log, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)
        try:
            os.write(fd, (json.dumps(e) + "\n").encode("utf-8"))
        finally:
            os.close(fd)

    def add(**e):
        if on:
            write(e)

    def clean(s):
        """A label safe to store: listed words and secrets replaced, at most 200 characters."""
        s = str(s)[:4000]
        s = private.mask(s)[0].replace(MARKER, "[private]")
        s = scan(s)[1]
        for root in (os.path.realpath(cwd), cwd):
            s = s.replace(root + os.sep, "").replace(root.replace(os.sep, "/") + "/", "")
        home = os.path.expanduser("~")
        git_bash = re.sub(r"^([A-Za-z]):", lambda m: "/" + m[1].lower(), home.replace("\\", "/"))
        for root in (os.path.realpath(home), home, home.replace("\\", "/"), git_bash):
            if len(root) > 1:
                s = s.replace(root + os.sep, "~" + os.sep).replace(root + "/", "~/")
        return s if len(s) <= 200 else s[:197] + "..."

    def sent(source, what, text, **e):
        n, whole = private.words(text)
        if len(text) > SCAN_MAX or not whole:
            e["partial"] = True
        add(kind="sent", source=source, what=what, chars=len(text), found=scan(text[:SCAN_MAX])[0], private=n, **e)

    # The transcript path holds the project's name, so leave it out if that name is private.
    transcript = d.get("transcript_path")
    if private.words(cwd)[0]:
        transcript = None

    before_file = log[:-len(".jsonl")] + ".files.json"

    def kept_since(t):
        """(times something was held back, times Claude was refused) by the private list since t."""
        try:
            with open(log, encoding="utf-8") as f:
                lines = [e for e in map(json.loads, f) if e.get("t", 0) >= t - 2]
        except (OSError, ValueError):
            return 0, 0
        return (sum(1 for e in lines if e.get("kind") == "kept"),
                sum(1 for e in lines if e.get("decision") == "block" and e.get("reason") == "private list"))

    if ev == "Stop":
        import claims
        path = d.get("transcript_path")
        observed = None
        try:
            with open(before_file, encoding="utf-8") as f:
                import snapshot
                observed = snapshot.compare(json.load(f))
        except (OSError, ValueError, KeyError):
            pass
        results, seen = claims.report(path, d.get("last_assistant_message"), kept_since, observed) if path else ([], [])
        if results or seen:
            hide = lambda s: private.mask(scan(s)[1])[0].replace(MARKER, "[private]")
            add(kind="check", marks=[r["mark"] for r in results])
            print(json.dumps({"systemMessage": "\n" + claims.summary(results, hide, seen)}), flush=True)    # under "Stop says:"
        return 0

    if ev == "SessionStart":
        prune()
        here = os.path.dirname(os.path.abspath(__file__))
        launcher(DIR, here)
        add(kind="start", cwd=clean_cwd(cwd, private, MARKER), transcript=transcript)
        out, told = {}, os.path.join(DIR, "welcomed")
        if not on:
            out["systemMessage"] = "Live view is NOT recording this session (paused, or this folder is not on your list)."
        elif not os.path.exists(told):     # once; after that it stays quiet unless something is wrong
            open(told, "w").close()
            out["systemMessage"] = "Live view is on. To see it, type /roguestop-live-view:open"
        if on and os.path.exists(EXPLAIN_FLAG):
            out["hookSpecificOutput"] = {"hookEventName": ev, "additionalContext": EXPLAIN}
        if out:
            print(json.dumps(out), flush=True)
        for p in (os.path.join(cwd, "CLAUDE.md"), os.path.join(os.path.expanduser("~"), ".claude", "CLAUDE.md")):
            if os.path.isfile(p):
                with open(p, encoding="utf-8", errors="replace") as f:
                    sent("instructions", "instructions " + clean(p), f.read(SCAN_MAX), id=None)
        try:
            g = subprocess.run(["git", "-C", cwd, "log", "-5", "--format=%an %s"], capture_output=True,
                               encoding="utf-8", errors="replace", timeout=3, stdin=subprocess.DEVNULL)
            if g.returncode == 0:
                sent("git", "git snapshot: user name, changed files, recent commits (size approximate)", g.stdout, id=None)
        except (OSError, subprocess.TimeoutExpired):
            pass
        return 0

    if ev == "UserPromptSubmit":
        text = d.get("prompt", "")
        names = [a or b.rstrip(".,:;!?)") for a, b in re.findall(r'(?:^|\s)@(?:"([^"]{1,400})"|(\S{1,400}))', text)]
        why = "a listed word" if private.words(text)[0] else \
              "an @ mention of a listed file" if any(private.listed_path(n, cwd) for n in names) else None
        if why:
            add(kind="kept", how="prompt stopped", what=f"your prompt had {why}", id=None, transcript=transcript)
            has = "has a word" if why == "a listed word" else "mentions a file"
            # "block" takes the message out of the conversation. Stopping with "continue" would send it next time.
            print(json.dumps({"decision": "block", "reason":
                  f"Not sent: your message {has} on your private list. To change that, type /roguestop-live-view:open "
                  "and press Remove next to it."}), flush=True)
            return 0
        sent("prompt", "what you typed or pasted", text, id=None, transcript=transcript)
        if on:      # how the files look now, to compare when Claude finishes
            import snapshot
            with open(before_file, "w", encoding="utf-8") as f:
                json.dump(snapshot.take(os.environ.get("CLAUDE_PROJECT_DIR") or cwd), f)
        return 0

    tool, inp, use = d["tool_name"], d.get("tool_input") or {}, d.get("tool_use_id")

    if ev == "PreToolUse":
        def refused(reason, what):
            add(kind="action", verb=verb_of(tool), tool=tool, what=what, ok=False, ran=False, decision="block",
                reason=reason, id=use, outside=[])
        if (verb_of(tool) in ("changed", "ran")) and MARKER in json.dumps(inp):
            refused("would write a placeholder into a file", clean(target(tool, inp)))
            reply(ev, permissionDecision="deny", permissionDecisionReason=
                  "This contains a placeholder that stands for hidden text. Writing it would damage the file. Leave that text as it is.")
            return 0
        if touches_our_settings(tool, inp, cwd):
            refused("changes the live view's own settings", clean(target(tool, inp)))
            reply(ev, permissionDecision="deny", permissionDecisionReason=
                  "Only the user changes the live view's lists and log.")
            return 0
        found = private.hits(tool, inp, cwd)
        fresh = [] if found.keys() & {"file", "private_list"} else new_files(tool, inp, cwd)
        if fresh:
            add(kind="new", id=use, paths=[clean(p) for p in fresh])
        for kind in ("file", "private_list"):
            if kind in found:
                refused("private list", f"{tool}: something on your private list" + (f" (line {found[kind]})" if found[kind] else ""))
                reply(ev, permissionDecision="deny", permissionDecisionReason="This is on the user's private list.")
                return 0
        for kind, why in (("folder_search", "This would search or copy a folder that holds something on your private list."),
                          ("word", "This carries a word from your private list."),
                          ("unchecked", "This is too large to check against your private list.")):
            if kind in found:
                add(kind="kept", how="asked", what=clean(target(tool, inp)), id=use)
                reply(ev, permissionDecision="ask", permissionDecisionReason=why)
                return 0
        return 0

    if not on and os.path.exists(log):
        write({"kind": "skipped", "id": use})     # so that the view can tell a pause from a failure
    failed = ev == "PostToolUseFailure"
    resp = d.get("error", "") if failed else d.get("tool_response")
    what = clean(label(tool, inp))
    output = {}
    if not failed and os.path.exists(MASK_FLAG):   # a failed command's output cannot be replaced
        resp, n = private.mask(resp)
        if n:
            add(kind="kept", how="masked", what=what, count=n, id=use)
            output["hookSpecificOutput"] = {"hookEventName": ev, "updatedToolOutput": resp}
    text = str(resp) if failed else sent_text(tool, resp)
    hidden = private.listed_path
    out = [{"path": "something on your private list" if hidden(p, cwd) else clean(p), "guess": g}
           for p, g in outside(tool, inp, cwd)]
    name = clean(target(tool, inp))
    read = []
    if tool in COMMAND_TOOLS and isinstance(inp.get("command"), str) and not failed:
        for p in cmdparse.reads(tool, inp["command"], cwd):
            read.append({"path": "something on your private list" if hidden(p, cwd) else clean(p),
                         "outside": is_outside(p, cwd)})
    does = {}
    if tool in COMMAND_TOOLS and isinstance(inp.get("command"), str):
        does = cmdparse.classify(tool, inp["command"])
        does["writes"] = [{"path": clean(p), "outside": p != "a download" and is_outside(p, cwd)} for p in does["writes"]]
    step = dict(kind="action", verb=verb_of(tool), tool=tool, what=name, ok=not failed, id=use, outside=out,
                reads=read, does=does)
    add(**step)
    if text:
        sent("tool", what, text, id=use)
    # Quiet unless something turns to a warning, and then once for each kind.
    made = isinstance(d.get("tool_response"), dict) and d["tool_response"].get("type") == "create"
    why = alarm(dict(step, created=made)) or ("a word from your private list reached Claude" if text and private.words(text)[0] else "")
    if on and why:
        told = log[:-6] + ".warned"
        try:
            with open(told, encoding="utf-8") as f:
                before = f.read().splitlines()
        except OSError:
            before = []
        if why not in before:
            with open(told, "a", encoding="utf-8") as f:
                f.write(why + "\n")
            output["systemMessage"] = f"Live view warning: {why}. Type /roguestop-live-view:open to see."
    if output:
        print(json.dumps(output), flush=True)
    return 0

def clean_cwd(cwd, private, marker):
    return private.mask(cwd)[0].replace(marker, "[private]")

def main():
    try:
        d = json.loads(sys.stdin.buffer.read().decode("utf-8", errors="replace"))
        event, session = d.get("hook_event_name", "?"), d.get("session_id", "?")
    except Exception as e:
        return fail("?", "?", type(e).__name__) or 0

    def too_slow():
        fail(event, session, "took too long")
        os._exit(0)
    timer = threading.Timer(LIMIT, too_slow)
    timer.daemon = True
    timer.start()
    try:
        if os.environ.get("SHARING_VIEW_TEST_FAULT") == "slow":
            time.sleep(LIMIT + 5)
        if os.environ.get("SHARING_VIEW_TEST_FAULT") == "crash":
            raise RuntimeError("test fault")
        return handle(d)
    except Exception as e:     # only the type: a message could quote content
        fail(event, session, type(e).__name__)
        return 0
    finally:
        timer.cancel()

if __name__ == "__main__":
    sys.exit(main())
