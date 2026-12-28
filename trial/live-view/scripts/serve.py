"""The live view as a page on this computer only, with buttons for the things that otherwise need a command.

Protection: it listens on 127.0.0.1 alone; the address it opens carries a code that works once and becomes a
cookie; a change also needs a token from the page and has to come from the page itself. Nothing secret is written
to disk. It runs as you, so a program that can control your browser or screen could still press the buttons."""
import contextlib, hmac, io, json, os, secrets, sys, threading, time, webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

import common, page, private, private_data, story, view

IDLE = 30 * 60      # seconds without a request before the server stops
SERVER = os.path.join(common.DIR, "server.json")


def read_lines(path):
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError:
        return []
    return data.decode("utf-16" if data[:2] in (b"\xff\xfe", b"\xfe\xff") else "utf-8-sig", errors="replace").splitlines()


def write_lines(path, lines):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path + ".new", "w", encoding="utf-8") as f:
        f.write("".join(l + "\n" for l in lines))
    os.replace(path + ".new", path)


def usable(path):
    """A single full path that can go on a list as one line."""
    return bool(path) and len(path) < 1000 and not any(c in path for c in "\r\n\0") and os.path.isabs(os.path.expanduser(path))


def candidates(folder):
    """Files a new entry might be about: in the project and the usual personal folders, a few levels down."""
    home, seen = os.path.expanduser("~"), 0
    roots = [folder] if folder and os.path.isdir(folder) else []
    roots += [os.path.join(home, d) for d in ("Documents", "Desktop", "Downloads", "OneDrive")]
    for root in roots:
        for here, dirs, files in os.walk(root):
            dirs[:] = [] if here[len(root):].count(os.sep) >= 3 else \
                [d for d in dirs if not d.startswith(".") and d != "node_modules"]
            for name in files:
                yield os.path.join(here, name)
            seen += len(files) + 1
            if seen > 3000:
                break
    try:
        yield from (e.path for e in os.scandir(home) if e.is_file())
    except OSError:
        return


def describe(line, folder):
    """What a new private-list entry protects, found by asking the same check the hook uses."""
    alone = private_data.PrivateList()
    alone.add(1, line)
    if alone.problems:
        return f"\u201c{line}\u201d protects nothing: {alone.problems[0][1]}."
    is_path = bool(alone.paths)
    refused, asked = [], []
    full = os.path.expanduser(line)
    if os.path.isabs(full) and os.path.isdir(full):
        return f"Added. Claude is now refused everything in the folder {story.name_of(full)}."
    found = [full] if os.path.isabs(full) and os.path.isfile(full) else list(dict.fromkeys(candidates(folder)))
    for f in found:
        kinds = {h.kind for h in private_data.check_call("Read", {"file_path": f}, folder or os.path.expanduser("~"), alone)}
        if "file" in kinds:
            refused.append(story.located(story.tidy(f)))
        elif "word" in kinds:
            asked.append(story.located(story.tidy(f)))
    some = lambda names: ", ".join(names[:3]) + (f", and {len(names) - 3} more" if len(names) > 3 else "")
    if refused:
        return f"Added. Claude is now refused: {some(refused)}."
    if is_path:
        return (f"Added, but \u201c{line}\u201d matches no file or folder I found, so it protects nothing right now. "
                "Check the spelling.")
    said = (f"Added \u201c{line}\u201d as a word. Any message from you that contains it will now be blocked, not sent "
            "to Claude. To undo that, press Remove next to it under \u201cKept private from Claude\u201d. ")
    if asked:
        return said + (f"Claude has to ask you before opening {some(asked)}. To refuse that outright, "
                       "add the file\u2019s full name.")
    return said + "I found no file with it in the name, so no file is protected by it."


def act(action, path, folder=""):
    """Does what a button says, and returns what to tell the person. Anything unknown does nothing."""
    lists = {"keep": str(private_data.list_path()), "unkeep": str(private_data.list_path()),
             "fine": str(story.fine_file()), "unfine": str(story.fine_file())}
    flag = lambda name: os.path.join(common.DIR, name)
    note = ""
    if action in ("keep", "fine"):
        entry = path.strip().strip("\"'")
        if not entry or len(entry) >= 500 or any(c in entry for c in "\r\n\0"):
            return "Nothing was added. Type one file name, word or path."
        full = usable(entry)
        if action == "fine" and not full:
            return f"\u201c{entry}\u201d was not added. Type the full path of a folder or file."
        if full:
            entry = os.path.abspath(os.path.expanduser(entry))
        note = describe(entry, folder) if action == "keep" else f"Claude can read {story.located(entry)} without a warning."
        lines = read_lines(lists[action])
        if "protects nothing:" not in note and entry not in lines:
            write_lines(lists[action], lines + [entry])
    elif action in ("unkeep", "unfine") and path:
        lines = read_lines(lists[action])
        if path in lines:
            lines.remove(path)
            write_lines(lists[action], lines)
    elif action in ("line_on", "line_off"):
        with contextlib.redirect_stdout(io.StringIO()):
            view.setup_statusline(action == "line_on")
    elif action in ("seen", "no_line"):
        open(flag(action), "w").close()
    elif action == "off" and not os.path.exists(common.OFF_FLAG):
        had_line = line_is_on()
        with open(common.OFF_FLAG, "w", encoding="utf-8") as f:
            f.write("line" if had_line else "")
        set_off_times(common.off_times() + [[time.time(), None]])
        with contextlib.redirect_stdout(io.StringIO()):
            view.setup_statusline(False)
    elif action == "on" and os.path.exists(common.OFF_FLAG):
        had_line = "line" in read_lines(common.OFF_FLAG)
        os.remove(common.OFF_FLAG)
        set_off_times([[a, b if b is not None else time.time()] for a, b in common.off_times()])
        if had_line:
            with contextlib.redirect_stdout(io.StringIO()):
                view.setup_statusline(True)
        note = "Back on. Nothing was recorded while it was off."
    private._cache = None
    return note


def set_off_times(times):
    with open(common.OFF_TIMES, "w", encoding="utf-8") as f:
        json.dump(times[-50:], f)


def line_is_on():
    try:
        with open(os.path.join(os.path.expanduser("~"), ".claude", "settings.json"), encoding="utf-8-sig") as f:
            return "--statusline" in str((json.load(f).get("statusLine") or {}).get("command"))
    except (OSError, ValueError, AttributeError):
        return False


def controls(token):
    """What the page needs to draw its buttons."""
    lines = read_lines(str(private_data.list_path()))
    entries = [l for l in lines if l.strip() and not l.strip().startswith("#")]   # words too: each needs a Remove
    line_on = line_is_on()
    return {"token": token, "private": entries, "fine": story.fine_places(),
            "line": line_on, "ask_line": not line_on and not os.path.exists(os.path.join(common.DIR, "no_line")),
            "intro": not os.path.exists(os.path.join(common.DIR, "seen")),
            "off": os.path.exists(common.OFF_FLAG)}


def current():
    """(model, project name, project folder) of the latest session."""
    path = view.pick()
    events = view.log_events(path) if path else []
    if not events:
        return {"headline": "Waiting for Claude Code", "problems": [], "lights": [], "story": []}, "", ""
    model, project = view.model_of(path, events)
    return model, project, next((e["cwd"] for e in events if e["kind"] == "start"), "")


def buttons_for(model, folder):
    """Gives each step the files its buttons act on, as full paths."""
    steps = [s for r in model.get("requests") or [] for step in r["steps"] for s in step["did"]] + model["story"]
    for s in steps:
        out = []
        for p in s.get("files") or []:
            full = os.path.expanduser(p)
            if not os.path.isabs(full):
                if not os.path.isabs(os.path.expanduser(folder)):
                    continue
                full = os.path.join(os.path.expanduser(folder), full)
            full = os.path.normpath(full)
            if "[private]" not in full and usable(full):
                out.append({"name": story.name_of(full), "path": full, "private": private.listed_path(full, folder or "."),
                            "fine": story.is_fine(full, story.fine_places())})
        s["buttons"] = out[:3]


def version():
    """Changes when the page would."""
    path = view.pick()
    watched = [path, str(private_data.list_path()), str(story.fine_file()), common.OFF_FLAG, common.PAUSE_FLAG,
               common.ERRORS]
    events = view.log_events(path) if path else []
    watched.append(view.transcript_of(events))
    out = []
    for p in watched:
        try:
            s = os.stat(p)
            out.append(f"{s.st_mtime_ns}.{s.st_size}")
        except (OSError, TypeError):
            out.append("-")
    return "/".join(out)


def make_server():
    """(server, one-time address). The code in the address works once."""
    codes = {secrets.token_urlsafe(32)}
    cookie, token = secrets.token_urlsafe(32), secrets.token_urlsafe(32)
    same = lambda a, b: hmac.compare_digest(str(a).encode(), str(b).encode())

    class Handler(BaseHTTPRequestHandler):
        timeout = 10

        def log_message(self, *a):
            pass

        def reply(self, status, body="", kind="text/plain", **headers):
            data = body.encode("utf-8", errors="replace")
            self.send_response(status)
            for k, v in dict({"Content-Type": kind + "; charset=utf-8", "Content-Length": str(len(data)),
                              "Cache-Control": "no-store", "X-Frame-Options": "DENY", "Referrer_Policy": "same-origin",
                              "Content-Security-Policy": "frame-ancestors 'none'"}, **headers).items():
                self.send_header(k.replace("_", "-"), v)
            self.end_headers()
            self.wfile.write(data)

        def here(self):
            """Addressed to us by number, so a web name pointed at this computer is refused."""
            return self.headers.get("Host") == f"127.0.0.1:{self.server.server_port}"

        def signed_in(self):
            name = f"lv{self.server.server_port}"
            sent = dict(p.strip().partition("=")[::2] for p in (self.headers.get("Cookie") or "").split(";"))
            return same(sent.get(name, ""), cookie)

        def do_GET(self):
            url = urlsplit(self.path)
            if not self.here():
                return self.reply(403, "Refused.")
            code = parse_qs(url.query).get("k", [""])[0]
            if url.path == "/" and code and any(same(code, c) for c in codes):
                codes.clear()
                return self.reply(303, Location="/", Set_Cookie=
                                  f"lv{self.server.server_port}={cookie}; HttpOnly; SameSite=Strict; Path=/")
            if not self.signed_in():
                return self.reply(403, "Open this page from Claude Code with /roguestop-live-view:open")
            self.server.used = time.time()
            if url.path == "/v":
                return self.reply(200, version())
            if url.path != "/":
                return self.reply(404, "Not found.")
            private._cache = None
            seen = version()
            model, project, folder = current()
            buttons_for(model, folder)
            shown = controls(token)
            shown.update(notice=self.server.notice, confirm_off=self.server.confirm)
            self.server.notice, self.server.confirm = "", False      # said once
            self.reply(200, page.render(model, project, shown, seen), "text/html")

        def do_POST(self):
            origin = f"http://127.0.0.1:{self.server.server_port}"
            try:
                length = int(self.headers.get("Content-Length") or 0)
            except ValueError:
                length = -1
            if not (self.here() and self.headers.get("Origin") == origin and self.signed_in() and 0 < length < 8000):
                return self.reply(403, "Refused.")
            form = parse_qs(self.rfile.read(length).decode("utf-8", errors="replace"))
            field = lambda k: form.get(k, [""])[0]
            if urlsplit(self.path).path != "/do" or not same(field("token"), token):
                return self.reply(403, "Refused.")
            self.server.used = time.time()
            action = field("action")
            self.server.confirm = action == "ask_off"
            self.server.notice = act(action, field("path"), os.path.expanduser(current()[2])) or ""
            self.reply(303, Location="/")

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    server.used = time.time()
    server.notice, server.confirm = "", False
    return server, f"http://127.0.0.1:{server.server_port}/?k={next(iter(codes))}"


def watch(server):
    """Stops the server when nobody has looked for a while, or a newer one has taken over."""
    while True:
        time.sleep(5)
        try:
            with open(SERVER, encoding="utf-8") as f:
                newer = json.load(f).get("pid") != os.getpid()
        except (OSError, ValueError, AttributeError):
            newer = True
        if newer or time.time() - server.used > IDLE:
            server.shutdown()
            return


def main():
    os.makedirs(common.DIR, mode=0o700, exist_ok=True)
    server, address = make_server()
    with open(SERVER, "w", encoding="utf-8") as f:
        json.dump({"pid": os.getpid(), "port": server.server_port}, f)
    threading.Thread(target=watch, args=(server,), daemon=True).start()
    if os.environ.get("SHARING_VIEW_NO_BROWSER") or not webbrowser.open(address):
        if sys.stdout:
            print(f"Open this once in your browser: {address}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
